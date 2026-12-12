//! Exercise automatic SDK cache startup through the real Core login/restore path.

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use koushi_core::runtime::{CoreConnection, CoreRuntime};
use koushi_core_testkit::{HANG_BACKSTOP, PROGRESS_WINDOW, StateWaitWatchdog};
use koushi_protocol::command::{AccountCommand, CoreCommand, RoomCommand};
use koushi_protocol::event::{
    CoreEvent, SyncEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId,
    TimelineMessageActions,
};
use koushi_protocol::ids::{AccountKey, TimelineBatchId, TimelineGeneration, TimelineKey};
use koushi_state::{AppState, AuthSecret, LoginRequest, SessionState, SyncState};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use wiremock::{
    Mock, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

const USER: &str = "@cache-lifecycle:localhost";
const ROOM: &str = "!cache-lifecycle:localhost";
const FIRST_EVENT: &str = "$cache-first:localhost";
const RESTORED_EVENT: &str = "$cache-restored:localhost";
const SYNC_PATH: &str = "/_matrix/client/unstable/org.matrix.simplified_msc3575/sync";

/// What the persisted cache store holds for this contract's event (#1721).
///
/// `Linked` is what a restore reads. `Unlinked` is the state a restore cannot
/// use: the store keeps the event row for deduplication, but no chunk links it,
/// so the room's restored timeline is empty. Reporting the row alone made this
/// contract's failure read as "the cache was there", which is why the loss
/// looked like the product ignoring a persisted event.
#[derive(Debug, Eq, PartialEq)]
enum PersistedCacheEvent {
    Linked,
    Unlinked,
    Missing,
}

/// The event-cache store schema this reader queries. It follows the vendor's
/// `event_cache_store` migrations, latest of which adds columns this contract
/// does not read.
const EVENT_CACHE_SCHEMA_VERSION: u8 = 21;

// Read the persisted store directly instead of opening the SDK's store: the
// opener checkpoints and migrates, and the contract must observe what shutdown
// left on disk.
fn persisted_event(
    data: &std::path::Path,
    credentials: &std::path::Path,
) -> Result<PersistedCacheEvent, &'static str> {
    let backend = koushi_store::CredentialStoreBackend::FileDir(
        koushi_store::FileCredentialStore::new(credentials),
    );
    let session = backend
        .load_last_session()
        .map_err(|_| "session lookup failed")?
        .ok_or("session missing")?;
    let store_id = backend
        .load_local_store_id(&session)
        .map_err(|_| "store id lookup failed")?;
    let secret = backend
        .load(&session)
        .map_err(|_| "store key lookup failed")?;
    let key = secret.derive_sdk_store_key();
    let path = data
        .join("accounts/v2")
        .join(store_id.as_str())
        .join("cache/matrix-sdk-event-cache.sqlite3");
    read_cached_event(&path, key.as_bytes())
}

fn read_cached_event(
    path: &std::path::Path,
    key: &[u8],
) -> Result<PersistedCacheEvent, &'static str> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| "read-only open failed")?;
    let version: Vec<u8> = db
        .query_row("SELECT value FROM kv WHERE key = 'version'", [], |row| {
            row.get(0)
        })
        .map_err(|_| "schema version unavailable")?;
    // Pin the store layout this reader is written against. A vendor bump must
    // update this constant with the reader instead of silently reading a layout
    // whose columns it does not know.
    if version != [EVENT_CACHE_SCHEMA_VERSION] {
        return Err("unsupported cache schema");
    }
    let encrypted_cipher: Vec<u8> = db
        .query_row("SELECT value FROM kv WHERE key = 'cipher'", [], |row| {
            row.get(0)
        })
        .map_err(|_| "cache cipher unavailable")?;
    let cipher = matrix_sdk_store_encryption::StoreCipher::import_with_key(key, &encrypted_cipher)
        .map_err(|_| "cache cipher import failed")?;
    let room = cipher.hash_key("events", ROOM.as_bytes());
    let event = cipher.hash_key("events", FIRST_EVENT.as_bytes());
    let row: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE event_id = ?1 AND room_id = ?2)",
            rusqlite::params![event.as_slice(), room.as_slice()],
            |row| row.get(0),
        )
        .map_err(|_| "cache lookup failed")?;
    if !row {
        return Ok(PersistedCacheEvent::Missing);
    }
    // This contract has one room, one event, and no thread or pinned-event
    // cache, so any link for this event is the room chunk's link.
    let linked: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM event_chunks WHERE event_id = ?1)",
            rusqlite::params![event.as_slice()],
            |row| row.get(0),
        )
        .map_err(|_| "cache link lookup failed")?;
    Ok(if linked {
        PersistedCacheEvent::Linked
    } else {
        PersistedCacheEvent::Unlinked
    })
}

#[test]
fn cache_failure_diagnostic_reads_hashed_event_without_writing() {
    let dir = tempfile::tempdir().expect("isolated database");
    let path = dir.path().join("cache.sqlite3");
    let key = [7_u8; 32];
    let cipher = matrix_sdk_store_encryption::StoreCipher::new().expect("cipher");
    let db = rusqlite::Connection::open(&path).expect("database");
    db.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY, value BLOB); CREATE TABLE events (room_id BLOB, event_id BLOB); CREATE TABLE event_chunks (event_id BLOB);").expect("schema");
    db.execute(
        "INSERT INTO kv VALUES ('version', ?1)",
        [&[EVENT_CACHE_SCHEMA_VERSION][..]],
    )
    .expect("version");
    db.execute(
        "INSERT INTO kv VALUES ('cipher', ?1)",
        [cipher.export_with_key(&key).expect("export")],
    )
    .expect("cipher");
    assert_eq!(
        read_cached_event(&path, &key),
        Ok(PersistedCacheEvent::Missing)
    );
    db.execute(
        "INSERT INTO events VALUES (?1, ?2)",
        rusqlite::params![
            cipher.hash_key("events", ROOM.as_bytes()).as_slice(),
            cipher.hash_key("events", FIRST_EVENT.as_bytes()).as_slice()
        ],
    )
    .expect("event");
    // The row alone is not restorable: a restore reads the chunk's links.
    assert_eq!(
        read_cached_event(&path, &key),
        Ok(PersistedCacheEvent::Unlinked)
    );
    db.execute(
        "INSERT INTO event_chunks VALUES (?1)",
        rusqlite::params![cipher.hash_key("events", FIRST_EVENT.as_bytes()).as_slice()],
    )
    .expect("chunk link");
    assert_eq!(
        read_cached_event(&path, &key),
        Ok(PersistedCacheEvent::Linked)
    );
    db.execute(
        "UPDATE kv SET value = ?1 WHERE key = 'version'",
        [&[EVENT_CACHE_SCHEMA_VERSION + 1][..]],
    )
    .expect("version");
    assert_eq!(
        read_cached_event(&path, &key),
        Err("unsupported cache schema")
    );
    assert_eq!(
        read_cached_event(&dir.path().join("missing"), &key),
        Err("read-only open failed")
    );
}

struct LoginResponse;

impl Respond for LoginResponse {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).expect("login JSON");
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "synthetic-cache-token",
            "device_id": body["device_id"],
            "user_id": USER,
        }))
    }
}

struct CacheSyncResponse {
    phase: Arc<AtomicUsize>,
    sequence: AtomicUsize,
}

impl Respond for CacheSyncResponse {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).expect("sync JSON");
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        let mut response =
            json!({"pos": format!("cache-pos-{sequence}"), "txn_id": body["txn_id"]});
        if body["conn_id"] == "room-list" {
            let phase = self.phase.load(Ordering::Acquire);
            let events = if phase == 1 {
                // Restore must find the first message on disk, not in this response.
                vec![]
            } else {
                vec![json!({
                    "type": "m.room.message",
                    "event_id": if phase == 0 { FIRST_EVENT } else { RESTORED_EVENT },
                    "sender": USER,
                    "origin_server_ts": 1_700_000_000_000_u64 + phase as u64,
                    "content": {"msgtype": "m.text", "body": "synthetic cache message"},
                })]
            };
            response["lists"] = json!({"all_rooms": {"count": 1, "ops": [{
                "op": "SYNC", "range": [0, 0], "room_ids": [ROOM],
            }]}});
            response["rooms"] = json!({ROOM: {
                "initial": true,
                "required_state": [
                    {"type": "m.room.create", "state_key": "", "sender": USER,
                     "event_id": "$cache-create:localhost", "origin_server_ts": 1,
                     "content": {"creator": USER, "room_version": "10"}},
                    {"type": "m.room.member", "state_key": USER, "sender": USER,
                     "event_id": "$cache-member:localhost", "origin_server_ts": 2,
                     "content": {"membership": "join"}},
                    {"type": "m.room.name", "state_key": "", "sender": USER,
                     "event_id": "$cache-name:localhost", "origin_server_ts": 3,
                     "content": {"name": "Synthetic cache room"}},
                ],
                "timeline": events,
            }});
        }
        ResponseTemplate::new(200).set_body_json(response)
    }
}

async fn verified_runtime(data: &std::path::Path, credentials: &std::path::Path) -> CoreRuntime {
    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data.to_owned(),
        credentials.to_owned(),
    );
    assert!(
        runtime
            .configure_trust_observation_for_testing(koushi_sdk::CurrentDeviceTrustObservation {
                current: koushi_state::CurrentDeviceTrustState::Verified,
                updates: Box::pin(futures_util::stream::pending()),
            },)
            .await
    );
    runtime
}

/// Convergence wait on the shared event fence (#1721, #1759).
///
/// Four of this contract's five convergence points wait here, so the shared
/// fence's diagnostic — cause, silence, observed events, last observed state — is
/// labelled with the stage it was waiting at. The budget is the shared silence window, not a per-stage
/// number of this file's own.
async fn wait_for_stage(
    stage: &'static str,
    connection: &mut CoreConnection,
    predicate: impl Fn(&AppState) -> bool,
) -> AppState {
    support::wait_for_state_event_at(
        Some(stage),
        connection,
        StateWaitWatchdog::start(),
        predicate,
    )
    .await
}

/// Explicit negative signal for a stalled cached delivery.
///
/// A repeat selection travels the same room lane and settles on actor
/// admission, so it measures "the lane still answers" instead of leaving that as
/// a guess about the event the loop never saw. Re-selecting the room that is
/// already active is a no-op even in a healthy Core, so this reports liveness
/// only; the missing `InitialItems` is measured by the delivery loop itself.
async fn lane_probe(connection: &mut CoreConnection) -> String {
    let request_id = connection.next_request_id();
    // Borrowed from the fence only on the failure path; lowering that window
    // re-tightens this probe, which is why it is not a number of its own.
    let window = PROGRESS_WINDOW;
    let admitted = tokio::time::timeout(
        window,
        connection.command_with_admission(CoreCommand::Room(RoomCommand::SelectRoom {
            request_id,
            room_id: ROOM.to_owned(),
        })),
    )
    .await;
    match admitted {
        Ok(Ok(admission)) => format!(
            "lane_alive admitted(generation={})",
            admission.admitted_generation
        ),
        Ok(Err(error)) => format!("lane_rejected({error})"),
        Err(_) => format!("lane_wedged no admission within {window:?}"),
    }
}

/// Progress for the `cached_delivery` stage: the selected room's own timeline
/// published a row.
///
/// The wait shares the runtime's event stream with the sync loop, so counting
/// every published event as progress hid a stalled delivery behind sync
/// chatter. The #1721 CI failure ended on the fence's backstop, not its silence
/// window — `backstop for 991.621µs after 39247 published events in
/// 180.003167393s` — while the stage's own condition had not moved once. Only
/// that condition re-arms the window.
///
/// This narrows the budget this one stage tolerates: it gives up after the
/// shared window of silence **on its own lane**, not after the fence's backstop
/// of the whole runtime. The accepted delivery is still the initial window
/// carrying the row; a row that only arrives in a later batch re-arms the
/// window and the payload's `delivered_in_updates` says so.
fn cached_delivery_progress(event: &CoreEvent, room_id: &str) -> bool {
    match event {
        CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. }) => {
            key.room_id() == room_id && !items.is_empty()
        }
        CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. }) => {
            key.room_id() == room_id && diffs.iter().any(|diff| !published_rows(diff).is_empty())
        }
        _ => false,
    }
}

/// The rows one diff publishes: the single row a push, insert, or replacement
/// places, or a reset's whole projection. Empty when the diff publishes no row,
/// which is what tells a revision apart from delivery.
fn published_rows(diff: &TimelineDiff) -> &[TimelineItem] {
    match diff {
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => std::slice::from_ref(item),
        TimelineDiff::Reset { items } => items,
        _ => &[],
    }
}

/// Whether one timeline row is the persisted event this contract restores.
fn is_first_event(item: &TimelineItem) -> bool {
    matches!(&item.id, TimelineItemId::Event { event_id } if event_id == FIRST_EVENT)
}

fn room_timeline_key(room_id: &str) -> TimelineKey {
    TimelineKey::room(AccountKey(USER.to_owned()), room_id)
}

fn initial_items(room_id: &str, items: Vec<TimelineItem>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: None,
        cause_request_id: None,
        key: room_timeline_key(room_id),
        actor_generation: 1,
        generation: TimelineGeneration(1),
        items,
    })
}

fn items_updated(room_id: &str, diffs: Vec<TimelineDiff>) -> CoreEvent {
    CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: room_timeline_key(room_id),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(1),
        diffs,
    })
}

fn restored_row() -> TimelineItem {
    TimelineItem {
        id: TimelineItemId::Event {
            event_id: FIRST_EVENT.to_owned(),
        },
        sender: Some(USER.to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("synthetic cache message".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(1_700_000_000_000),
        in_reply_to_event_id: None,
        formatted: None,
        reply_quote: None,
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: false,
        is_redacted: false,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        unable_to_decrypt: None,
        request_state: None,
        actions: TimelineMessageActions::default(),
        send_state: None,
        display_metadata: None,
    }
}

#[test]
fn cached_delivery_progress_counts_only_the_room_timeline_gaining_rows() {
    assert!(cached_delivery_progress(
        &initial_items(ROOM, vec![restored_row()]),
        ROOM
    ));
    assert!(cached_delivery_progress(
        &items_updated(
            ROOM,
            vec![TimelineDiff::Reset {
                items: vec![restored_row()]
            }]
        ),
        ROOM
    ));

    // An empty projection is not delivery progress, and neither is another
    // room's timeline.
    assert!(!cached_delivery_progress(
        &initial_items(ROOM, Vec::new()),
        ROOM
    ));
    assert!(!cached_delivery_progress(
        &items_updated(ROOM, vec![TimelineDiff::Reset { items: Vec::new() }]),
        ROOM
    ));
    assert!(!cached_delivery_progress(
        &initial_items("!other:localhost", vec![restored_row()]),
        ROOM
    ));

    // The sync loop republished this room's list hundreds of times per second
    // in the failing run; none of that is this stage's condition.
    assert!(!cached_delivery_progress(
        &CoreEvent::Sync(SyncEvent::Running),
        ROOM
    ));
}

#[test]
fn sync_chatter_cannot_mask_a_stalled_cached_delivery() {
    // Aged past both budgets without sleeping, so the fence's report names the
    // deadline that ended the wait. This mirrors the #1721 CI failure, where the
    // stage reported the backstop after 39 247 unrelated events while its own
    // condition had not moved once.
    let mut masked = StateWaitWatchdog::start_at(
        std::time::Instant::now() - HANG_BACKSTOP - Duration::from_secs(1),
        PROGRESS_WINDOW,
        HANG_BACKSTOP,
    );
    // The failing run published 39 247 such events; none of them is this
    // stage's condition, so the count does not matter — one is enough to show
    // that chatter cannot re-arm the window.
    let chatter = CoreEvent::Sync(SyncEvent::Running);
    for _ in 0..39_247 {
        if cached_delivery_progress(&chatter, ROOM) {
            masked.progress();
        }
    }
    let report = masked.report("room timeline rows");
    assert!(
        report.starts_with("silence for"),
        "unrelated runtime events must not relabel this stage's stall as the backstop: {report}"
    );
    assert!(report.contains("after 0 room timeline rows"), "{report}");

    // The stage's own condition still re-arms the window (aged past the window
    // but not the backstop, which no later progress can restore).
    let mut delivered = StateWaitWatchdog::start_at(
        std::time::Instant::now() - PROGRESS_WINDOW - Duration::from_secs(1),
        PROGRESS_WINDOW,
        HANG_BACKSTOP,
    );
    delivered.progress();
    assert!(
        delivered.remaining().is_some(),
        "a delivered room row re-arms the window: {}",
        delivered.report("room timeline rows")
    );
}

fn has_latest(state: &AppState, event_id: &str) -> bool {
    matches!(state.session, SessionState::Ready(_))
        && state.sync == SyncState::Running
        && state.rooms.iter().any(|room| {
            room.room_id == ROOM
                && room
                    .latest_event
                    .as_ref()
                    .is_some_and(|event| event.event_id == event_id)
        })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_cache_is_rejected_before_diagnostics_without_killing_the_account_actor() {
    // The assertions below are the returned admission results, not latency, so
    // this bound only stops a hung process from parking the suite forever.
    tokio::time::timeout(HANG_BACKSTOP, async {
        let server = MatrixMockServer::new().await;
        let session = |client: matrix_sdk::Client| {
            let info = koushi_state::SessionInfo {
                homeserver: server.uri(),
                user_id: client.user_id().expect("authenticated fixture").to_string(),
                device_id: client.device_id().expect("fixture device").to_string(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            };
            Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
                client, info,
            ))
        };
        let (runtime, _stores) = CoreRuntime::start_isolated();
        assert!(
            runtime
                .install_account_session_for_testing(session(server.client_builder().build().await))
                .await
        );
        let owners = runtime.inspect_sync_owners_for_testing().await;
        let unavailable = server
            .client_builder()
            .on_builder(|builder| builder.with_event_cache(false))
            .build()
            .await;
        assert!(
            !runtime
                .install_account_session_for_testing(session(unavailable))
                .await
        );
        assert_eq!(runtime.inspect_sync_owners_for_testing().await, owners);
        assert!(
            runtime
                .install_account_session_for_testing(session(server.client_builder().build().await))
                .await,
            "a rejected cache must not panic or disable later account admission"
        );
        runtime.shutdown().await;
    })
    .await
    .expect("disabled-cache admission hang backstop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_cache_delivers_first_sync_persisted_restore_and_new_updates() {
    let started = tokio::time::Instant::now();
    let mut phases = vec![("start", started)];
    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(LoginResponse)
        .expect(1)
        .mount(server.server())
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/logout"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server.server())
        .await;
    let phase = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path(SYNC_PATH))
        .respond_with(CacheSyncResponse {
            phase: phase.clone(),
            sequence: AtomicUsize::new(0),
        })
        .mount(server.server())
        .await;
    let data = tempfile::tempdir().expect("isolated runtime data");
    let credentials = tempfile::tempdir().expect("isolated runtime credentials");
    let runtime = verified_runtime(data.path(), credentials.path()).await;
    phases.push(("login_start", tokio::time::Instant::now()));
    let mut connection = runtime.attach();
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::LoginPassword {
            request_id,
            request: LoginRequest {
                homeserver: server.uri(),
                username: "cache-lifecycle".to_owned(),
                password: AuthSecret::new("synthetic-password"),
                device_display_name: None,
            },
            platform: koushi_state::DisplayPlatform::Linux,
        }))
        .await
        .expect("submit login");
    phases.push(("first_sync_wait_start", tokio::time::Instant::now()));
    let initial = wait_for_stage("first_sync", &mut connection, |state| {
        has_latest(state, FIRST_EVENT)
    })
    .await;
    phases.push(("first_sync_done", tokio::time::Instant::now()));
    drop(connection);
    // Shutdown publishes no progress signal, so this is only a hang backstop.
    tokio::time::timeout(HANG_BACKSTOP, runtime.shutdown())
        .await
        .expect("first runtime settles");
    phases.push(("ordered_shutdown_done", tokio::time::Instant::now()));
    // The shutdown fix in #2011 was product-side (the vendored SDK committed a
    // deduplicated event's removal apart from its replacement). Probe the link
    // here, where that write finishes, instead of letting a lost link surface as
    // this contract's 30 s cached-delivery timeout: the store is the owner's
    // observable, and a regression fails immediately and says why (#1721).
    assert_eq!(
        persisted_event(data.path(), credentials.path()),
        Ok(PersistedCacheEvent::Linked),
        "the ordered shutdown must leave the first event linked in the persisted cache",
    );

    phase.store(1, Ordering::Release);
    let restored = verified_runtime(data.path(), credentials.path()).await;
    let mut connection = restored.attach();
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::RestoreLastSession {
            request_id,
        }))
        .await
        .expect("submit restore");
    let restored_state = wait_for_stage("restore", &mut connection, |state| {
        has_latest(state, FIRST_EVENT)
    })
    .await;
    phases.push(("restore_done", tokio::time::Instant::now()));
    assert_eq!(
        restored_state.session, initial.session,
        "restore keeps the same device"
    );
    // RoomInfo also persists previews; require the actual cached timeline, not only its summary.
    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Room(RoomCommand::SelectRoom {
            request_id,
            room_id: ROOM.to_owned(),
        }))
        .await
        .expect("select restored room");
    phases.push(("cached_delivery_wait_start", tokio::time::Instant::now()));
    let mut initial_counts = Vec::new();
    let mut delivered_in_updates = false;
    let mut events_without_progress = 0_u64;
    let mut room_timeline_events = 0_u64;
    let mut room_update_batches = 0_u64;
    let mut watchdog = StateWaitWatchdog::start();
    let stalled = |watchdog: &StateWaitWatchdog, events_without_progress: u64| {
        format!(
            "cached_delivery stalled: {}; events_without_progress={events_without_progress}",
            watchdog.report("room timeline rows")
        )
    };
    let failure = loop {
        // Poll the stream once even with an expired budget: a matching event that
        // was already queued when the window closed is progress, not silence.
        let remaining = watchdog.remaining().unwrap_or(Duration::ZERO);
        let event = match tokio::time::timeout(remaining, connection.recv_event()).await {
            Ok(Ok(event)) => event,
            Ok(Err(lag)) => {
                break Some(format!(
                    "event stream closed or lagged (skipped={})",
                    lag.skipped
                ));
            }
            Err(_) => break Some(stalled(&watchdog, events_without_progress)),
        };
        // Only this stage's own condition counts as progress: sync chatter
        // re-armed the window in the failing run and hid the stall behind the
        // backstop.
        if matches!(&event, CoreEvent::Timeline(TimelineEvent::InitialItems { key, .. } | TimelineEvent::ItemsUpdated { key, .. }) if key.room_id() == ROOM)
        {
            room_timeline_events += 1;
            if matches!(
                &event,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { .. })
            ) {
                room_update_batches += 1;
            }
        }
        if cached_delivery_progress(&event, ROOM) {
            watchdog.progress();
        } else {
            events_without_progress += 1;
        }
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. })
                if key.room_id() == ROOM =>
            {
                let found = items.iter().any(is_first_event);
                initial_counts.push((items.len(), found));
                if found {
                    break None;
                }
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. })
                if key.room_id() == ROOM =>
            {
                delivered_in_updates |= diffs.iter().flat_map(published_rows).any(is_first_event);
            }
            _ => {}
        }
    };
    if let Some(failure) = failure {
        let failed_at = tokio::time::Instant::now();
        phases.push(("cached_delivery_failed", failed_at));
        let timing: Vec<_> = phases
            .windows(2)
            .map(|pair| (pair[1].0, pair[1].1.duration_since(pair[0].1)))
            .collect();
        let observation_started = tokio::time::Instant::now();
        // Read the store first: the lane probe mutates state and can hold the store
        // busy, which would weaken the evidence that the event was on disk.
        let cache = persisted_event(data.path(), credentials.path());
        let lane = lane_probe(&mut connection).await;
        let observation = observation_started.elapsed();
        panic!(
            "restored timeline reads persisted cache without server replay: {failure}; phases=(phase, elapsed) {timing:?}; logout=not reached; initial_items=(count, contains_event) {initial_counts:?}; delivered_in_updates={delivered_in_updates}; lane_probe={lane}; persisted_event_at_failure={cache:?}; observation_duration={observation:?}; room_timeline_events={room_timeline_events}; room_update_batches={room_update_batches}; store may have changed since the failure",
        );
    }
    phase.store(2, Ordering::Release);
    wait_for_stage("new_update", &mut connection, |state| {
        has_latest(state, RESTORED_EVENT)
    })
    .await;

    let request_id = connection.next_request_id();
    connection
        .command(CoreCommand::Account(AccountCommand::Logout { request_id }))
        .await
        .expect("submit logout");
    wait_for_stage("logout", &mut connection, |state| {
        matches!(state.session, SessionState::SignedOut) && state.rooms.is_empty()
    })
    .await;
    drop(connection);
    // Shutdown publishes no progress signal, so this is only a hang backstop.
    tokio::time::timeout(HANG_BACKSTOP, restored.shutdown())
        .await
        .expect("restored runtime settles");
}
