//! #2376: an encrypted thread reply whose room key arrives after the reply was
//! first stored as a UTD must refresh in the thread view, exactly like the
//! room-level latest-reply preview does.

use std::time::Duration;

use matrix_sdk::{
    Client,
    encryption::EncryptionSettings,
    ruma::{
        EventId, OwnedEventId, RoomId, RoomVersionId, UserId, device_id, event_id,
        events::{
            AnySyncTimelineEvent,
            relation::Thread,
            room::message::{
                AddMentions, ReplyMetadata, ReplyWithinThread, RoomMessageEventContent,
            },
        },
        room_id,
        serde::Raw,
        user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::{
    ThreadingSupport, crypto::types::events::room::encrypted::EncryptedToDeviceEvent,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::{Timeline, TimelineFocus};

/// Runs a step that drops a scoped mock without tokio's cooperative budget.
///
/// wiremock drops such a mock by blocking the thread on the mock server's lock.
/// Once the test's task has used up its budget, tokio refuses that lock until
/// the task yields, which a blocked thread never does: it spins forever.
async fn with_scoped_mocks<T>(step: impl Future<Output = T>) -> T {
    tokio::task::unconstrained(step).await
}

struct EncryptedThreadFixture {
    server: MatrixMockServer,
    alice: Client,
    bob: Client,
    room_id: &'static RoomId,
    root_id: OwnedEventId,
    reply_id: OwnedEventId,
    reply_event: Raw<AnySyncTimelineEvent>,
    reply_key: Raw<EncryptedToDeviceEvent>,
}

async fn send_encrypted(
    server: &MatrixMockServer,
    client: &Client,
    room_id: &RoomId,
    event_id: &EventId,
    content: RoomMessageEventContent,
) -> (Raw<AnySyncTimelineEvent>, Raw<EncryptedToDeviceEvent>) {
    let user_id = client.user_id().unwrap();
    let (event_receiver, mock) = server.mock_room_send().ok_with_capture(event_id, user_id);
    let _send_guard = mock.mock_once().mount_as_scoped().await;
    let (_to_device_guard, room_key) = server.mock_capture_put_to_device(user_id).await;
    client
        .get_room(room_id)
        .unwrap()
        .send(content)
        .await
        .unwrap();
    let event = event_receiver.await.unwrap();
    let room_key = tokio::time::timeout(Duration::from_secs(5), room_key)
        .await
        .expect("the send shares a fresh room key");
    (event, room_key)
}

fn thread_reply_content(root_id: &EventId, sender: &UserId) -> RoomMessageEventContent {
    RoomMessageEventContent::text_plain("secret reply").make_for_thread(
        ReplyMetadata::new(
            root_id,
            sender,
            Some(&Thread::plain(root_id.to_owned(), root_id.to_owned())),
        ),
        ReplyWithinThread::No,
        AddMentions::No,
    )
}

/// Alice and Bob share an encrypted room. Bob holds the key for the thread
/// root; the thread reply uses a fresh Megolm session whose key Bob does not
/// have yet, and the reply has not been synced to Bob yet.
async fn encrypted_thread_fixture() -> EncryptedThreadFixture {
    with_scoped_mocks(build_encrypted_thread_fixture()).await
}

async fn build_encrypted_thread_fixture() -> EncryptedThreadFixture {
    let room_id = room_id!("!thread-utd:localhost");
    let alice_id = user_id!("@alice:localhost");
    let bob_id = user_id!("@bob:localhost");
    let server = MatrixMockServer::new().await;
    server.mock_crypto_endpoints_preset().await;
    let settings = || EncryptionSettings {
        auto_enable_cross_signing: true,
        ..Default::default()
    };
    let alice = server
        .client_builder_for_crypto_end_to_end(alice_id, device_id!("ALICEDEVICE"))
        .on_builder(move |builder| builder.with_encryption_settings(settings()))
        .build()
        .await;
    let bob = server
        .client_builder_for_crypto_end_to_end(bob_id, device_id!("BOBDEVICE"))
        .on_builder(move |builder| {
            builder
                .with_encryption_settings(settings())
                .with_threading_support(ThreadingSupport::Enabled {
                    with_subscriptions: true,
                })
        })
        .build()
        .await;
    server.exchange_e2ee_identities(&alice, &bob).await;

    let factory = EventFactory::new().room(room_id).sender(alice_id);
    let room = JoinedRoomBuilder::new(room_id)
        .add_state_event(factory.create(alice_id, RoomVersionId::V1))
        .add_state_event(factory.room_encryption());
    server
        .mock_sync()
        .ok_and_run(&alice, |builder| {
            builder.add_joined_room(room.clone());
        })
        .await;
    server
        .mock_sync()
        .ok_and_run(&bob, |builder| {
            builder.add_joined_room(room);
        })
        .await;
    server
        .mock_get_members()
        .ok(vec![
            factory.member(alice_id).into_raw(),
            factory.member(bob_id).into_raw(),
        ])
        .mount()
        .await;

    let root_id = event_id!("$root:localhost");
    let reply_id = event_id!("$reply:localhost");
    let (root_event, root_key) = send_encrypted(
        &server,
        &alice,
        room_id,
        root_id,
        RoomMessageEventContent::text_plain("thread root"),
    )
    .await;
    alice
        .get_room(room_id)
        .unwrap()
        .discard_room_key()
        .await
        .unwrap();
    let (reply_event, reply_key) = send_encrypted(
        &server,
        &alice,
        room_id,
        reply_id,
        thread_reply_content(root_id, alice_id),
    )
    .await;

    // Bob receives the root key and the root itself.
    server
        .mock_sync()
        .ok_and_run(&bob, |builder| {
            builder.add_to_device_event(root_key.deserialize_as().unwrap());
        })
        .await;
    server
        .mock_sync()
        .ok_and_run(&bob, |builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(room_id).add_timeline_event(root_event));
        })
        .await;

    EncryptedThreadFixture {
        server,
        alice,
        bob,
        room_id,
        root_id: root_id.to_owned(),
        reply_id: reply_id.to_owned(),
        reply_event,
        reply_key,
    }
}

impl EncryptedThreadFixture {
    async fn sync_reply(&self) {
        let event = self.reply_event.clone();
        with_scoped_mocks(self.server.mock_sync().ok_and_run(&self.bob, |builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(self.room_id).add_timeline_event(event));
        }))
        .await;
    }

    async fn sync_reply_key(&self) {
        let key = self.reply_key.clone();
        with_scoped_mocks(self.server.mock_sync().ok_and_run(&self.bob, |builder| {
            builder.add_to_device_event(key.deserialize_as().unwrap());
        }))
        .await;
    }

    async fn thread_timeline(&self) -> Timeline {
        let room = self.bob.get_room(self.room_id).unwrap();
        let timeline = super::koushi_timeline_builder(
            &room,
            TimelineFocus::Thread {
                thread_id: self.root_id.clone(),
            },
        )
        .build()
        .await
        .unwrap();
        let hydrated =
            super::hydrate_initial_thread(&timeline, &self.bob, self.room_id, &self.root_id).await;
        if !matches!(hydrated, Ok(true)) {
            let paths: Vec<String> = self
                .server
                .server()
                .received_requests()
                .await
                .unwrap_or_default()
                .iter()
                .map(|r| format!("{} {}", r.method, r.url))
                .collect();
            panic!("thread hydration: {hydrated:?}; requests: {paths:#?}");
        }
        timeline
    }
}

/// The desktop-model mirror of one Core timeline actor: the rows a renderer
/// holds after applying every published `InitialItems` / `ItemsUpdated` for
/// `key`.
struct ActorRows {
    key: koushi_protocol::ids::TimelineKey,
    events: tokio::sync::broadcast::Receiver<koushi_protocol::event::CoreEvent>,
    rows: Vec<koushi_protocol::event::TimelineItem>,
    _actor: super::super::actor::TimelineActorHandle,
    _manager: super::TimelineManagerActor,
    _action_drain: crate::executor::JoinHandle<()>,
}

/// What a renderer shows for the reply row.
#[derive(Debug, PartialEq, Eq)]
enum ReplyRow {
    Missing,
    Redacted,
    /// Undecryptable; `true` when the row offers the key-request action.
    Undecryptable {
        can_request_keys: bool,
    },
    Decrypted {
        body: Option<String>,
    },
}

impl ActorRows {
    async fn spawn(fixture: &EncryptedThreadFixture, timeline: Timeline) -> Self {
        use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
        use koushi_state::SessionInfo;
        let key = TimelineKey {
            account_key: AccountKey(fixture.bob.user_id().unwrap().to_string()),
            kind: TimelineKind::Thread {
                room_id: fixture.room_id.to_string(),
                root_event_id: fixture.root_id.to_string(),
            },
        };
        let session =
            std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
                fixture.bob.clone(),
                SessionInfo {
                    homeserver: fixture.server.server().uri(),
                    user_id: fixture.bob.user_id().unwrap().to_string(),
                    device_id: fixture.bob.device_id().unwrap().to_string(),
                    authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
                },
            ));
        let mut manager = super::super::test_support::live_tail_test_manager(Default::default());
        let (action_tx, mut action_rx) = tokio::sync::mpsc::channel(256);
        manager.action_tx = action_tx;
        let action_drain =
            crate::executor::spawn(async move { while action_rx.recv().await.is_some() {} });
        manager.event_tx = tokio::sync::broadcast::channel(4096).0;
        let events = manager.event_tx.subscribe();
        let actor_generation = manager
            .timeline_actor_generations
            .activate_after_quiescence(&key)
            .await
            .generation;
        let actor = super::super::actor::TimelineActor::spawn_unclaimed(
            key.clone(),
            std::sync::Arc::new(timeline),
            session,
            super::super::test_support::fake_rid(1),
            false,
            manager.action_tx.clone(),
            manager.event_tx.clone(),
            None,
            Default::default(),
            None,
            crate::link_preview::LinkPreviewContext::default(),
            manager.account_work.clone(),
            manager.thread_root_projection_service.clone(),
            false,
            true,
            manager.timeline_actor_generations.clone(),
            actor_generation,
            None,
            Default::default(),
            manager.terminal_ingress.clone(),
            manager.msg_tx.clone(),
            None,
            Default::default(),
        )
        .await;
        Self {
            key,
            events,
            rows: Vec::new(),
            _actor: actor,
            _manager: manager,
            _action_drain: action_drain,
        }
    }

    fn reply_row(&self, reply_id: &EventId) -> ReplyRow {
        reply_row_in(&self.rows, reply_id)
    }

    fn apply(&mut self, event: koushi_protocol::event::CoreEvent) {
        use koushi_protocol::event::{CoreEvent, TimelineEvent};
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. })
                if key == self.key =>
            {
                self.rows = items;
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. })
                if key == self.key =>
            {
                super::super::display_projection::apply_timeline_diffs_to_display_items(
                    &mut self.rows,
                    &diffs,
                );
            }
            _ => {}
        }
    }

    /// Apply published events until the reply row satisfies `accept`, or the
    /// deadline passes; returns the last observed row.
    async fn wait_reply(
        &mut self,
        reply_id: &EventId,
        accept: impl Fn(&ReplyRow) -> bool,
    ) -> ReplyRow {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let row = self.reply_row(reply_id);
            if accept(&row) {
                return row;
            }
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Ok(event)) => self.apply(event),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) | Err(_) => return row,
            }
        }
    }
}

fn reply_row_in(rows: &[koushi_protocol::event::TimelineItem], reply_id: &EventId) -> ReplyRow {
    use koushi_protocol::event::TimelineItemId;
    let Some(row) = rows.iter().find(|row| {
        matches!(&row.id, TimelineItemId::Event { event_id } if event_id == reply_id.as_str())
    }) else {
        return ReplyRow::Missing;
    };
    if row.is_redacted {
        return ReplyRow::Redacted;
    }
    match &row.unable_to_decrypt {
        Some(utd) => ReplyRow::Undecryptable {
            can_request_keys: utd.can_request_keys,
        },
        None => ReplyRow::Decrypted {
            body: row.body.clone(),
        },
    }
}

fn decrypted(row: &ReplyRow) -> bool {
    matches!(row, ReplyRow::Decrypted { body: Some(body) } if body.contains("secret reply"))
}

/// #2376 (key arrives while the thread is open): the Core thread actor must
/// replace the undecryptable reply row in place and drop its key-request
/// action, without reopening the pane.
#[tokio::test(flavor = "multi_thread")]
async fn open_thread_row_refreshes_when_reply_key_arrives() {
    let fixture = encrypted_thread_fixture().await;
    fixture.sync_reply().await;
    let timeline = fixture.thread_timeline().await;
    let mut rows = ActorRows::spawn(&fixture, timeline).await;
    let before = rows
        .wait_reply(&fixture.reply_id, |row| {
            matches!(row, ReplyRow::Undecryptable { .. })
        })
        .await;
    assert!(
        matches!(before, ReplyRow::Undecryptable { .. }),
        "the reply first renders undecryptable: {before:?}"
    );
    fixture.sync_reply_key().await;
    let after = rows.wait_reply(&fixture.reply_id, decrypted).await;
    assert!(
        decrypted(&after),
        "the open thread row must refresh to the decrypted reply: {after:?}"
    );
}

/// #2376 (key arrives before the thread opens, after the room preview has
/// resolved): a newly opened Core thread actor shows the decrypted reply.
#[tokio::test(flavor = "multi_thread")]
async fn newly_opened_thread_row_shows_reply_decrypted_before_open() {
    let fixture = encrypted_thread_fixture().await;
    fixture.sync_reply().await;
    fixture.sync_reply_key().await;
    let timeline = fixture.thread_timeline().await;
    let mut rows = ActorRows::spawn(&fixture, timeline).await;
    let row = rows.wait_reply(&fixture.reply_id, decrypted).await;
    assert!(
        decrypted(&row),
        "a newly opened thread must show the decrypted reply: {row:?}"
    );
}

fn with_room_id(
    event: &Raw<AnySyncTimelineEvent>,
    room_id: &RoomId,
) -> Raw<matrix_sdk::ruma::events::AnyTimelineEvent> {
    let mut json: serde_json::Value = serde_json::from_str(event.json().get()).unwrap();
    json["room_id"] = serde_json::Value::String(room_id.to_string());
    Raw::from_json(serde_json::value::to_raw_value(&json).unwrap())
}

/// #2376 (opened from history while sync resumes): the reply reaches the
/// thread only through `/relations` hydration, not through the room sync,
/// and its key arrives while the thread is already open.
#[tokio::test(flavor = "multi_thread")]
async fn hydrated_thread_row_refreshes_when_reply_key_arrives() {
    use matrix_sdk::test_utils::mocks::RoomRelationsResponseTemplate;
    let fixture = encrypted_thread_fixture().await;
    fixture
        .server
        .mock_room_relations()
        .expect_any_access_token()
        .ok(RoomRelationsResponseTemplate {
            chunk: vec![with_room_id(&fixture.reply_event, fixture.room_id)],
            ..Default::default()
        })
        .mount()
        .await;
    let timeline = fixture.thread_timeline().await;
    let mut rows = ActorRows::spawn(&fixture, timeline).await;
    let before = rows
        .wait_reply(&fixture.reply_id, |row| {
            matches!(row, ReplyRow::Undecryptable { .. })
        })
        .await;
    assert!(
        matches!(before, ReplyRow::Undecryptable { .. }),
        "the hydrated reply first renders undecryptable: {before:?}"
    );
    fixture.sync_reply_key().await;
    let after = rows.wait_reply(&fixture.reply_id, decrypted).await;
    assert!(
        decrypted(&after),
        "the hydrated thread row must refresh to the decrypted reply: {after:?}"
    );
}

/// #2376 (opened from cached history): the thread's UTD reply exists only in
/// the persisted thread linked chunk (a previous run stored it); nothing was
/// synced for it in this run. The key then arrives while the thread is open.
#[tokio::test(flavor = "multi_thread")]
async fn cached_thread_row_refreshes_when_reply_key_arrives() {
    use matrix_sdk_base::{
        deserialized_responses::{TimelineEvent, UnableToDecryptInfo, UnableToDecryptReason},
        linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    };
    let fixture = encrypted_thread_fixture().await;
    let json: serde_json::Value = serde_json::from_str(fixture.reply_event.json().get()).unwrap();
    let session_id = json["content"]["session_id"]
        .as_str()
        .map(ToOwned::to_owned);
    let utd = TimelineEvent::from_utd(
        fixture.reply_event.clone(),
        UnableToDecryptInfo {
            session_id,
            reason: UnableToDecryptReason::MissingMegolmSession {
                withheld_code: None,
            },
        },
    );
    let chunk = ChunkIdentifier::new(0);
    fixture
        .bob
        .event_cache_store()
        .lock()
        .await
        .unwrap()
        .as_clean()
        .unwrap()
        .handle_linked_chunk_updates(
            LinkedChunkId::Thread(fixture.room_id, &fixture.root_id),
            vec![
                Update::NewItemsChunk {
                    previous: None,
                    new: chunk,
                    next: None,
                },
                Update::PushItems {
                    at: Position::new(chunk, 0),
                    items: vec![utd],
                },
            ],
        )
        .await
        .unwrap();
    let timeline = fixture.thread_timeline().await;
    let mut rows = ActorRows::spawn(&fixture, timeline).await;
    let before = rows
        .wait_reply(&fixture.reply_id, |row| {
            matches!(row, ReplyRow::Undecryptable { .. })
        })
        .await;
    assert!(
        matches!(before, ReplyRow::Undecryptable { .. }),
        "the cached reply first renders undecryptable: {before:?}"
    );
    fixture.sync_reply_key().await;
    let after = rows.wait_reply(&fixture.reply_id, decrypted).await;
    assert!(
        decrypted(&after),
        "the cached thread row must refresh to the decrypted reply: {after:?}"
    );
}

impl EncryptedThreadFixture {
    /// Store the reply's room key in Bob's crypto store *below* the store
    /// wrapper, so no room-key notification reaches the event cache's
    /// redecryptor or any open timeline. This is the state a pre-handoff
    /// thread is left in when the key landed while its timeline was not
    /// listening (e.g. stored by another client on the same store): the key
    /// is available, but only a timeline built from current SDK state retries
    /// decryption with it.
    async fn store_reply_key_without_notification(&self) {
        use matrix_sdk_base::crypto::{olm::InboundGroupSession, store::DynCryptoStore};
        let json: serde_json::Value = serde_json::from_str(self.reply_event.json().get()).unwrap();
        let session_id = json["content"]["session_id"].as_str().unwrap().to_owned();
        let exported = {
            let machine = self.alice.olm_machine_for_testing().await;
            machine
                .as_ref()
                .unwrap()
                .store()
                .export_room_keys(|session| session.session_id() == session_id)
                .await
                .unwrap()
        };
        assert_eq!(exported.len(), 1, "Alice exports exactly the reply key");
        let sessions = exported
            .iter()
            .map(|key| InboundGroupSession::from_export(key).unwrap())
            .collect();
        let machine = self.bob.olm_machine_for_testing().await;
        let store: &DynCryptoStore = &**machine.as_ref().unwrap().store();
        store
            .save_inbound_group_sessions(sessions, None)
            .await
            .unwrap();
    }

    async fn sync_reply_redaction(&self) {
        let redaction = EventFactory::new()
            .room(self.room_id)
            .sender(self.alice.user_id().unwrap())
            .redaction(self.reply_id.clone())
            .event_id(event_id!("$reply-redaction:localhost"))
            .into_raw();
        with_scoped_mocks(self.server.mock_sync().ok_and_run(&self.bob, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(self.room_id).add_timeline_event(redaction),
            );
        }))
        .await;
    }
}

/// The real `TimelineManagerActor` with the room and its thread opened from
/// cached state before the live `RoomListService` handoff, plus the rows a
/// renderer holds for the thread key.
struct PreHandoffThread {
    manager: super::TimelineManagerActor,
    events: tokio::sync::broadcast::Receiver<koushi_protocol::event::CoreEvent>,
    room_key: koushi_protocol::ids::TimelineKey,
    thread_key: koushi_protocol::ids::TimelineKey,
    opened_generations: Vec<(koushi_protocol::ids::TimelineKey, u64)>,
    thread_rows: Vec<koushi_protocol::event::TimelineItem>,
    /// The projection generation of the thread rows; a renderer drops diffs
    /// from any other generation (e.g. the replaced actor's last batches).
    thread_generation: Option<koushi_protocol::ids::TimelineGeneration>,
    room_rebuilt: bool,
    thread_rebuilt: bool,
    _action_drain: crate::executor::JoinHandle<()>,
}

impl PreHandoffThread {
    /// Open the thread (and, with `with_room`, its room timeline first).
    async fn open(fixture: &EncryptedThreadFixture, with_room: bool) -> Self {
        use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
        use koushi_state::SessionInfo;
        let account_key = AccountKey(fixture.bob.user_id().unwrap().to_string());
        let room_key = TimelineKey::room(account_key.clone(), fixture.room_id.to_string());
        let thread_key = TimelineKey {
            account_key,
            kind: TimelineKind::Thread {
                room_id: fixture.room_id.to_string(),
                root_event_id: fixture.root_id.to_string(),
            },
        };
        let session =
            std::sync::Arc::new(koushi_sdk::MatrixClientSession::from_client_for_testing(
                fixture.bob.clone(),
                SessionInfo {
                    homeserver: fixture.server.server().uri(),
                    user_id: fixture.bob.user_id().unwrap().to_string(),
                    device_id: fixture.bob.device_id().unwrap().to_string(),
                    authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
                },
            ));
        let mut manager = super::super::test_support::live_tail_test_manager(Default::default());
        manager.session = Some(session);
        let (action_tx, mut action_rx) = tokio::sync::mpsc::channel(1024);
        manager.action_tx = action_tx;
        // The harness drives the manager directly, so nothing runs its loop:
        // drain the actors' manager mailbox (an undrained bounded mailbox
        // would park an actor on `send` and freeze its rows).
        let (msg_tx, mut msg_rx) = tokio::sync::mpsc::channel(1024);
        manager.msg_tx = msg_tx;
        let action_drain = crate::executor::spawn(async move {
            loop {
                tokio::select! {
                    Some(_) = action_rx.recv() => {}
                    Some(_) = msg_rx.recv() => {}
                    else => break,
                }
            }
        });
        manager.event_tx = tokio::sync::broadcast::channel(4096).0;
        let events = manager.event_tx.subscribe();

        let mut opened_generations = Vec::new();
        let room = with_room.then(|| {
            (
                room_key.clone(),
                koushi_protocol::command::InitialBackfillPolicy::Disabled,
            )
        });
        let thread = (
            thread_key.clone(),
            koushi_protocol::command::InitialBackfillPolicy::RequiredForExistingThread,
        );
        for (key, backfill) in room.into_iter().chain([thread]) {
            let generation = manager
                .timeline_actor_generations
                .activate_after_quiescence(&key)
                .await
                .generation;
            let handle = manager
                .build_timeline_actor_handle(
                    super::super::test_support::fake_rid(1),
                    &key,
                    generation,
                    None,
                    backfill,
                    None,
                )
                .await
                .unwrap_or_else(|_| panic!("open {key:?} before sync starts"));
            manager.timelines.insert(key.clone(), handle);
            opened_generations.push((key.clone(), generation));
        }
        let mut this = Self {
            manager,
            events,
            room_key,
            thread_key,
            opened_generations,
            thread_rows: Vec::new(),
            thread_generation: None,
            room_rebuilt: false,
            thread_rebuilt: false,
            _action_drain: action_drain,
        };
        this.settle().await;
        this
    }

    fn apply(&mut self, event: koushi_protocol::event::CoreEvent) {
        use koushi_protocol::event::{CoreEvent, TimelineEvent};
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                key,
                items,
                actor_generation,
                generation,
                ..
            }) => {
                let rebuilt = self
                    .opened_generations
                    .iter()
                    .any(|(opened, generation)| *opened == key && actor_generation > *generation);
                if key == self.room_key {
                    self.room_rebuilt |= rebuilt;
                } else if key == self.thread_key {
                    self.thread_rebuilt |= rebuilt;
                    self.thread_rows = items;
                    self.thread_generation = Some(generation);
                }
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                key,
                generation,
                diffs,
                ..
            }) if key == self.thread_key && self.thread_generation == Some(generation) => {
                super::super::display_projection::apply_timeline_diffs_to_display_items(
                    &mut self.thread_rows,
                    &diffs,
                );
            }
            _ => {}
        }
    }

    /// Apply published events until none arrives for 300 ms.
    async fn settle(&mut self) {
        loop {
            match tokio::time::timeout(Duration::from_millis(300), self.events.recv()).await {
                Ok(Ok(event)) => self.apply(event),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) | Err(_) => return,
            }
        }
    }

    /// Apply published events until the thread's reply row satisfies
    /// `accept`, or 5 s pass; returns the last observed row.
    async fn wait_reply(
        &mut self,
        reply_id: &EventId,
        accept: impl Fn(&ReplyRow) -> bool,
    ) -> ReplyRow {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let row = reply_row_in(&self.thread_rows, reply_id);
            if accept(&row) {
                return row;
            }
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Ok(event)) => self.apply(event),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(_)) | Err(_) => return row,
            }
        }
    }

    /// The live `RoomListService` handoff.
    async fn sync_started(&mut self, fixture: &EncryptedThreadFixture) {
        let room_list = std::sync::Arc::new(
            matrix_sdk_ui::room_list_service::RoomListService::new(fixture.bob.clone())
                .await
                .unwrap(),
        );
        self.manager.handle_sync_started(room_list, 1).await;
        if let Some(task) = self.manager.room_subscription_checkpoint_task.take() {
            task.abort();
        }
    }

    async fn stop(mut self) {
        for (_, handle) in self.manager.timelines.drain() {
            handle.stop().await;
        }
    }
}

/// Open the thread (with or without its room timeline) from cached history
/// before the live `RoomListService` handoff while the reply is undecryptable,
/// make the reply key available without a room-key notification, then run
/// `SyncStarted`; returns the thread's reply row afterwards.
async fn reply_after_sync_started_with_silent_key(with_room: bool) -> (ReplyRow, PreHandoffThread) {
    let fixture = encrypted_thread_fixture().await;
    fixture.sync_reply().await;
    let mut thread = PreHandoffThread::open(&fixture, with_room).await;
    let before = thread
        .wait_reply(&fixture.reply_id, |row| {
            matches!(row, ReplyRow::Undecryptable { .. })
        })
        .await;
    assert_eq!(
        before,
        ReplyRow::Undecryptable {
            can_request_keys: true
        },
        "before the handoff the open thread offers a key request for the reply"
    );

    fixture.store_reply_key_without_notification().await;
    thread.settle().await;
    assert!(
        matches!(
            reply_row_in(&thread.thread_rows, &fixture.reply_id),
            ReplyRow::Undecryptable { .. }
        ),
        "precondition: the key reached the store without refreshing the open thread"
    );
    let probe = fixture
        .bob
        .get_room(fixture.room_id)
        .unwrap()
        .decrypt_event(fixture.reply_event.cast_ref_unchecked(), None)
        .await;
    assert!(
        matches!(
            probe.as_ref().map(|event| &event.kind),
            Ok(matrix_sdk_base::deserialized_responses::TimelineEventKind::Decrypted(_))
        ),
        "precondition: the stored key decrypts the reply: {probe:?}"
    );

    thread.sync_started(&fixture).await;
    thread.wait_reply(&fixture.reply_id, decrypted).await;
    thread.settle().await;
    (reply_row_in(&thread.thread_rows, &fixture.reply_id), thread)
}

/// #2376 (opened while sync was incomplete): a thread opened from cached
/// history before the live `RoomListService` handoff, without its room
/// timeline, shows the reply undecryptable with a "Request key" action. The
/// key then becomes available without reaching the open thread. `SyncStarted`
/// must rebuild the open thread like it rebuilds an open room timeline (the
/// rebuild retries decryption from current SDK state), so the row shows the
/// decrypted reply text and no longer offers the key request, without an app
/// restart. On main only room timelines are rebuilt, so nothing retries the
/// thread's decryption and the row keeps "Request key".
#[tokio::test(flavor = "multi_thread")]
async fn sync_started_rebuilds_an_open_thread_like_the_room_preview() {
    let (after, thread) = reply_after_sync_started_with_silent_key(false).await;
    assert!(
        decrypted(&after),
        "after SyncStarted the open thread row must show the decrypted reply text and drop \
         its \"Request key\" action: {after:?} (thread rebuilt: {})",
        thread.thread_rebuilt
    );
    thread.stop().await;
}

/// #2376 guard: with the room timeline open beside the thread, the room
/// rebuild's decryption retry also refreshes the open thread in place; the
/// thread rebuild must keep that outcome.
#[tokio::test(flavor = "multi_thread")]
async fn sync_started_refreshes_an_open_thread_beside_its_open_room() {
    let (after, thread) = reply_after_sync_started_with_silent_key(true).await;
    assert!(
        thread.room_rebuilt,
        "SyncStarted rebuilds the open room timeline (the preview's repair)"
    );
    assert!(
        decrypted(&after),
        "after SyncStarted the open thread row must show the decrypted reply text and drop \
         its \"Request key\" action: {after:?}"
    );
    thread.stop().await;
}

/// #2376 guard: a reply whose key never arrives keeps its "Request key"
/// action across the `SyncStarted` rebuild; the rebuild must not claim a
/// decryption it did not get.
#[tokio::test(flavor = "multi_thread")]
async fn sync_started_keeps_request_key_for_a_reply_whose_key_never_arrives() {
    let fixture = encrypted_thread_fixture().await;
    fixture.sync_reply().await;
    let mut thread = PreHandoffThread::open(&fixture, true).await;
    let before = thread
        .wait_reply(&fixture.reply_id, |row| {
            matches!(row, ReplyRow::Undecryptable { .. })
        })
        .await;
    assert_eq!(
        before,
        ReplyRow::Undecryptable {
            can_request_keys: true
        },
        "before the handoff the open thread offers a key request for the reply"
    );

    thread.sync_started(&fixture).await;
    thread.settle().await;
    assert!(thread.room_rebuilt, "SyncStarted rebuilds the open room");
    assert_eq!(
        reply_row_in(&thread.thread_rows, &fixture.reply_id),
        ReplyRow::Undecryptable {
            can_request_keys: true
        },
        "a reply whose key is genuinely missing keeps its key-request action"
    );
    thread.stop().await;
}

/// #2376 guard: a redacted reply stays redacted across the `SyncStarted`
/// rebuild; re-deriving the thread from current SDK state must not resurrect
/// its content or a key-request action. (The redaction strips the reply's
/// thread relation, so the SDK thread view drops the row rather than keeping
/// a redacted placeholder; either outcome is accepted, but it must not change
/// across the rebuild.)
#[tokio::test(flavor = "multi_thread")]
async fn sync_started_keeps_a_redacted_thread_reply_redacted() {
    use matrix_sdk::test_utils::mocks::RoomRelationsResponseTemplate;
    let fixture = encrypted_thread_fixture().await;
    // The server no longer relates the redacted reply to the thread.
    fixture
        .server
        .mock_room_relations()
        .expect_any_access_token()
        .ok(RoomRelationsResponseTemplate::default())
        .mount()
        .await;
    fixture.sync_reply().await;
    fixture.sync_reply_key().await;
    let mut thread = PreHandoffThread::open(&fixture, true).await;
    let shown = thread.wait_reply(&fixture.reply_id, decrypted).await;
    assert!(
        decrypted(&shown),
        "the reply first renders decrypted: {shown:?}"
    );
    let redacted_or_removed =
        |row: &ReplyRow| matches!(row, ReplyRow::Redacted | ReplyRow::Missing);
    fixture.sync_reply_redaction().await;
    let before = thread
        .wait_reply(&fixture.reply_id, redacted_or_removed)
        .await;
    assert!(
        redacted_or_removed(&before),
        "before the handoff the redaction reaches the open thread: {before:?}"
    );

    thread.sync_started(&fixture).await;
    thread.settle().await;
    assert!(thread.room_rebuilt, "SyncStarted rebuilds the open room");
    assert_eq!(
        reply_row_in(&thread.thread_rows, &fixture.reply_id),
        before,
        "a redacted reply stays redacted after the rebuild (no content, no key request)"
    );
    thread.stop().await;
}
