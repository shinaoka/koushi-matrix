//! #2569: a terminal SDK sync `Error` must start recovery or surface an
//! actionable failure; it must never leave the actor in `Reconnecting`.
//!
//! These tests drive the real SDK `SyncService` through a `SyncActor` against
//! a loopback fixture homeserver with scripted faults. They assert on the
//! projected sync lifecycle and Core events only; the fixture's blocking
//! request handlers are released by state changes, never by sleeps. Every
//! identifier and token is synthetic.

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Condvar, Mutex},
};

use matrix_sdk::{
    SessionMeta, SessionTokens,
    authentication::matrix::MatrixSession,
    ruma::{owned_device_id, owned_user_id},
    store::RoomLoadSettings,
};
use tokio::sync::{broadcast, mpsc};

use super::*;

const STATUS_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SyncFault {
    /// Answer each connection once per epoch, then hold the long poll.
    None,
    /// Every sliding-sync request gets `401 M_UNKNOWN_TOKEN`.
    Unauthorized { soft_logout: bool },
    /// Drop sliding-sync connections (transport failure → SDK offline
    /// mode). The SDK's `/versions` reachability check then succeeds and
    /// switches the fault to `Unauthorized`, so the resumed sync gets 401.
    OfflineThenUnauthorized,
    /// Drop sliding-sync connections until the SDK's `/versions` check, then
    /// heal (ordinary offline recovery).
    OfflineThenHeal,
    /// #2894: fail every request of one connection while `/versions` and the
    /// other connection stay healthy.
    Failing {
        connection: &'static str,
        failure: RequestFailure,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RequestFailure {
    /// `400 M_BAD_JSON`: a retry of the same request cannot succeed.
    Refused,
    /// Like `Refused`, and the other connection commits a new position each
    /// time.
    RefusedWhileOtherAdvances,
    /// The connection is dropped: a transport error, known to be transient.
    Dropped,
    /// Like `Refused`, but every other request is answered with the position
    /// it came from: a commit without an advance.
    RefusedAfterUnchangedPosition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WhoamiFault {
    Ok,
    Unauthorized {
        soft_logout: bool,
    },
    /// Hold the request until the fixture closes.
    Hold,
}

/// #2894: a script of incremental room-list answers. Answer `n` is given to a
/// request that resumes from answer `n - 1`, so an answer the client could not
/// commit is requested, and given, again with the same content.
#[derive(Clone, Copy, Debug, Default)]
struct RoomListAnswers {
    total: usize,
    /// Name a room the client does not know in the receipts extension.
    unknown_receipt: bool,
    /// Name a room the client does not know in the typing extension.
    unknown_typing: bool,
    /// The last answer brings the room the earlier ones only named, without
    /// repeating its receipt or typing notice.
    unknown_arrives: bool,
}

/// Sorts before [`KNOWN_ROOM`]: the SDK handles rooms in order, so a failure
/// on this one would also skip the other.
const UNKNOWN_ROOM: &str = "!a-unknown:example.invalid";
const KNOWN_ROOM: &str = "!b-known:example.invalid";
const PEER: &str = "@fixture-peer:example.invalid";

/// Answer `n` (1-based): one new message, a receipt on it and a typing notice
/// in the known room, next to the scripted entries for the unknown one.
fn room_list_answer(script: RoomListAnswers, epoch: u64, n: usize) -> serde_json::Value {
    let arrives = script.unknown_arrives && n == script.total;
    let receipt = |event: String| {
        serde_json::json!({
            "type": "m.receipt",
            "content": {event: {"m.read": {PEER: {"ts": n}}}}
        })
    };
    let typing = serde_json::json!({"type": "m.typing", "content": {"user_ids": [PEER]}});
    let mut receipts = serde_json::json!({KNOWN_ROOM: receipt(format!("$known-{n}"))});
    let mut typings = serde_json::json!({KNOWN_ROOM: typing.clone()});
    if script.unknown_receipt && !arrives {
        receipts[UNKNOWN_ROOM] = receipt(format!("$unknown-{n}"));
    }
    if script.unknown_typing && !arrives {
        typings[UNKNOWN_ROOM] = typing;
    }
    let room = |initial: bool, event: String| {
        serde_json::json!({
            "initial": initial,
            "required_state": [{
                "type": "m.room.member",
                "state_key": "@fixture-user:example.invalid",
                "sender": "@fixture-user:example.invalid",
                "event_id": "$own-member",
                "origin_server_ts": 1,
                "content": {"membership": "join"}
            }],
            "timeline": [{
                "type": "m.room.message",
                "sender": PEER,
                "event_id": event,
                "origin_server_ts": n + 1,
                "content": {"msgtype": "m.text", "body": "synthetic"}
            }]
        })
    };
    let mut rooms = serde_json::json!({KNOWN_ROOM: room(n == 1, format!("$known-{n}"))});
    if arrives {
        // The message the last receipt for this room pointed at.
        rooms[UNKNOWN_ROOM] = room(true, format!("$unknown-{}", n - 1));
    }
    serde_json::json!({
        "pos": format!("r{epoch}x{n}"),
        "lists": {"all_rooms": {"count": if arrives { 2 } else { 1 }}},
        "rooms": rooms,
        "extensions": {"receipts": {"rooms": receipts}, "typing": {"rooms": typings}}
    })
}

struct FixtureState {
    sync_fault: SyncFault,
    whoami: WhoamiFault,
    /// After a successful `whoami`, heal sliding sync (new epoch).
    heal_on_whoami: bool,
    /// Hold every healthy encryption-connection response until cleared.
    hold_encryption: bool,
    epoch: u64,
    /// #2894: room-list answers to give after the epoch's first one, before
    /// holding the long poll. See [`RoomListAnswers`].
    room_list_answers: RoomListAnswers,
    served: HashMap<&'static str, u64>,
    /// How often a room-list request resumed from each scripted answer
    /// (index 0: the epoch's first answer).
    resumed_from: Vec<usize>,
    whoami_calls: u32,
    unauthorized_sync_responses: u32,
    /// Arrival time and position of every request failed by
    /// [`SyncFault::Failing`].
    failed_requests: Vec<(Instant, Option<String>)>,
    /// Answers of [`RequestFailure::RefusedAfterUnchangedPosition`].
    unchanged_answers: usize,
    closed: bool,
}

struct Fixture {
    address: std::net::SocketAddr,
    shared: Arc<(Mutex<FixtureState>, Condvar)>,
}

impl Fixture {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
        let address = listener.local_addr().expect("fixture address");
        let shared = Arc::new((
            Mutex::new(FixtureState {
                sync_fault: SyncFault::None,
                whoami: WhoamiFault::Ok,
                heal_on_whoami: false,
                hold_encryption: false,
                epoch: 1,
                room_list_answers: RoomListAnswers::default(),
                served: HashMap::new(),
                resumed_from: Vec::new(),
                whoami_calls: 0,
                unauthorized_sync_responses: 0,
                failed_requests: Vec::new(),
                unchanged_answers: 0,
                closed: false,
            }),
            Condvar::new(),
        ));
        let accept_shared = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                if accept_shared.0.lock().unwrap().closed {
                    return;
                }
                let shared = accept_shared.clone();
                std::thread::spawn(move || serve(stream, &shared));
            }
        });
        Self { address, shared }
    }

    fn update(&self, change: impl FnOnce(&mut FixtureState)) {
        let (lock, condvar) = &*self.shared;
        change(&mut lock.lock().unwrap());
        condvar.notify_all();
    }

    fn read<T>(&self, read: impl FnOnce(&FixtureState) -> T) -> T {
        read(&self.shared.0.lock().unwrap())
    }

    /// Wait for a fixture state without sleeping; `false` at the deadline.
    async fn wait(&self, until: impl Fn(&FixtureState) -> bool + Send + 'static) -> bool {
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || {
            let (lock, condvar) = &*shared;
            let (_state, timeout) = condvar
                .wait_timeout_while(lock.lock().unwrap(), STATUS_DEADLINE, |state| !until(state))
                .unwrap();
            !timeout.timed_out()
        })
        .await
        .expect("fixture wait")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.update(|state| state.closed = true);
        // Wake the accept loop so it observes `closed`.
        let _ = TcpStream::connect(self.address);
    }
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        request.extend_from_slice(&buffer[..count]);
        let text = String::from_utf8_lossy(&request);
        let Some(end) = text.find("\r\n\r\n") else {
            continue;
        };
        let length = text
            .lines()
            .find_map(|line| {
                line.strip_prefix("Content-Length: ")
                    .or_else(|| line.strip_prefix("content-length: "))
            })
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if request.len() >= end + 4 + length {
            return Some(String::from_utf8_lossy(&request).into_owned());
        }
    }
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn unknown_token_body(soft_logout: bool) -> String {
    format!(r#"{{"errcode":"M_UNKNOWN_TOKEN","error":"synthetic","soft_logout":{soft_logout}}}"#)
}

fn serve(mut stream: TcpStream, shared: &Arc<(Mutex<FixtureState>, Condvar)>) {
    let Some(text) = read_request(&mut stream) else {
        return;
    };
    let (lock, condvar) = &**shared;
    if text.starts_with("GET /_matrix/client/versions ") {
        {
            let mut state = lock.lock().unwrap();
            if state.sync_fault == SyncFault::OfflineThenUnauthorized {
                state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
                condvar.notify_all();
            } else if state.sync_fault == SyncFault::OfflineThenHeal {
                state.sync_fault = SyncFault::None;
                state.epoch += 1;
                condvar.notify_all();
            }
        }
        respond(
            &mut stream,
            "200 OK",
            r#"{"versions":["v1.7"],"unstable_features":{"org.matrix.simplified_msc3575":true}}"#,
        );
        return;
    }
    if text.contains("/account/whoami") {
        let mut state = lock.lock().unwrap();
        state.whoami_calls += 1;
        loop {
            if state.closed {
                return;
            }
            match state.whoami {
                WhoamiFault::Hold => state = condvar.wait(state).unwrap(),
                WhoamiFault::Unauthorized { soft_logout } => {
                    drop(state);
                    respond(
                        &mut stream,
                        "401 Unauthorized",
                        &unknown_token_body(soft_logout),
                    );
                    return;
                }
                WhoamiFault::Ok => {
                    if state.heal_on_whoami {
                        state.sync_fault = SyncFault::None;
                        state.epoch += 1;
                        condvar.notify_all();
                    }
                    drop(state);
                    respond(
                        &mut stream,
                        "200 OK",
                        r#"{"user_id":"@fixture-user:example.invalid","device_id":"FIXTUREDEVICE"}"#,
                    );
                    return;
                }
            }
        }
    }
    if text.contains("/org.matrix.simplified_msc3575/sync") {
        let conn: &'static str = if text.contains(r#""conn_id":"encryption""#) {
            "encryption"
        } else {
            "room-list"
        };
        // The `pos` this request resumes from. Only a request that already
        // holds the current epoch's position long-polls; any other request is
        // answered, like a real server. Serving one response per epoch
        // instead let a request from the connection being replaced (sent
        // before the heal, read after it) take the only response, leaving the
        // replacement connection's fresh request waiting forever.
        let pos = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|target| target.split_once('?'))
            .and_then(|(_, query)| {
                query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("pos="))
                    .map(str::to_owned)
            });
        let prefix = if conn == "encryption" { "e" } else { "r" };
        let txn_id = text
            .split_once("\r\n\r\n")
            .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
            .and_then(|request| request.get("txn_id").cloned());
        let mut state = lock.lock().unwrap();
        let mut resume_counted = false;
        loop {
            if state.closed {
                return;
            }
            match state.sync_fault {
                SyncFault::OfflineThenUnauthorized | SyncFault::OfflineThenHeal => return,
                SyncFault::Unauthorized { soft_logout } => {
                    state.unauthorized_sync_responses += 1;
                    drop(state);
                    respond(
                        &mut stream,
                        "401 Unauthorized",
                        &unknown_token_body(soft_logout),
                    );
                    return;
                }
                SyncFault::Failing {
                    connection,
                    failure,
                } if connection == conn => {
                    if failure == RequestFailure::RefusedAfterUnchangedPosition
                        && state.unchanged_answers == state.failed_requests.len()
                        && let Some(pos) = &pos
                    {
                        state.unchanged_answers += 1;
                        drop(state);
                        let mut body = healthy_answer(conn, pos);
                        if let Some(txn_id) = txn_id {
                            body["txn_id"] = txn_id;
                        }
                        respond(&mut stream, "200 OK", &body.to_string());
                        return;
                    }
                    state.failed_requests.push((Instant::now(), pos));
                    if failure == RequestFailure::RefusedWhileOtherAdvances {
                        state.epoch += 1;
                    }
                    condvar.notify_all();
                    drop(state);
                    if failure != RequestFailure::Dropped {
                        respond(
                            &mut stream,
                            "400 Bad Request",
                            r#"{"errcode":"M_BAD_JSON","error":"synthetic"}"#,
                        );
                    }
                    return;
                }
                SyncFault::None | SyncFault::Failing { .. }
                    if conn == "encryption" && state.hold_encryption =>
                {
                    state = condvar.wait(state).unwrap();
                }
                SyncFault::None | SyncFault::Failing { .. } => {
                    let epoch = state.epoch;
                    let script = state.room_list_answers;
                    if conn == "room-list"
                        && script.total > 0
                        && let Some(answered) = (0..=script.total).find(|n| {
                            let position = match n {
                                0 => format!("r{epoch}"),
                                n => format!("r{epoch}x{n}"),
                            };
                            pos.as_deref() == Some(position.as_str())
                        })
                    {
                        if !resume_counted {
                            resume_counted = true;
                            state.resumed_from.resize(script.total + 1, 0);
                            state.resumed_from[answered] += 1;
                            condvar.notify_all();
                        }
                        if answered < script.total {
                            drop(state);
                            let mut body = room_list_answer(script, epoch, answered + 1);
                            if let Some(txn_id) = txn_id {
                                body["txn_id"] = txn_id;
                            }
                            respond(&mut stream, "200 OK", &body.to_string());
                            return;
                        }
                        state = condvar.wait(state).unwrap();
                        continue;
                    }
                    if pos.as_deref() != Some(format!("{prefix}{epoch}").as_str()) {
                        state.served.insert(conn, epoch);
                        drop(state);
                        let mut body = healthy_answer(conn, &format!("{prefix}{epoch}"));
                        if let Some(txn_id) = txn_id {
                            body["txn_id"] = txn_id;
                        }
                        respond(&mut stream, "200 OK", &body.to_string());
                        return;
                    }
                    state = condvar.wait(state).unwrap();
                }
            }
        }
    }
    if text.contains("/keys/upload") {
        respond(
            &mut stream,
            "200 OK",
            r#"{"one_time_key_counts":{"signed_curve25519":50}}"#,
        );
        return;
    }
    if text.contains("/keys/query") {
        respond(&mut stream, "200 OK", r#"{"device_keys":{},"failures":{}}"#);
        return;
    }
    respond(
        &mut stream,
        "404 Not Found",
        r#"{"errcode":"M_NOT_FOUND","error":"not found"}"#,
    );
}

/// An answer without content that moves `conn` to `pos`.
fn healthy_answer(conn: &str, pos: &str) -> serde_json::Value {
    if conn == "encryption" {
        serde_json::json!({"pos": pos, "extensions": {}})
    } else {
        serde_json::json!({
            "pos": pos,
            "lists": {"all_rooms": {"count": 0}},
            "rooms": {},
            "extensions": {}
        })
    }
}

struct Harness {
    fixture: Fixture,
    handle: Option<SyncActorHandle>,
    actions: mpsc::Receiver<Vec<AppAction>>,
    events: broadcast::Receiver<CoreEvent>,
    account_rx: mpsc::Receiver<crate::account::AccountMessage>,
    session: Arc<MatrixClientSession>,
    owner: SyncDiagnosticsOwner,
    diagnostics: SlidingSyncDiagnostics,
    /// Response sequence of every room-list reconciliation the fake room
    /// actor received. The observer projects any first-response `Running`
    /// before it requests that reconciliation, so a received sequence marks a
    /// point after which such a projection is already in `actions`.
    reconciles: mpsc::UnboundedReceiver<u64>,
}

async fn harness() -> Harness {
    harness_with(false).await
}

/// `hold_first_reconcile`: the fake room actor never acks the run's first
/// room-list reconciliation, so the observer stays room-list unconnected
/// after projecting `Running` (the #1634 window). Later reconciliations are
/// acked immediately.
async fn harness_with(hold_first_reconcile: bool) -> Harness {
    let fixture = Fixture::start();
    let client = matrix_sdk::Client::builder()
        .homeserver_url(format!("http://{}", fixture.address))
        .build()
        .await
        .expect("client");
    client
        .matrix_auth()
        .restore_session(
            MatrixSession {
                meta: SessionMeta {
                    user_id: owned_user_id!("@fixture-user:example.invalid"),
                    device_id: owned_device_id!("FIXTUREDEVICE"),
                },
                tokens: SessionTokens {
                    access_token: "synthetic".to_owned(), // secret-scan: allow (synthetic test credential)
                    refresh_token: None,
                },
            },
            RoomLoadSettings::default(),
        )
        .await
        .expect("restore synthetic session");
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        koushi_state::SessionInfo {
            homeserver: format!("http://{}", fixture.address),
            user_id: "@fixture-user:example.invalid".to_owned(),
            device_id: "FIXTUREDEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Password,
        },
    ));
    let (action_tx, actions) = mpsc::channel(256);
    let (event_tx, events) = broadcast::channel(256);
    let (room_tx, mut room_rx) = mpsc::channel::<RoomMessage>(64);
    let (timeline_tx, mut timeline_rx) = mpsc::channel(64);
    let (account_tx, account_rx) = mpsc::channel(8);
    let (reconcile_tx, reconciles) = mpsc::unbounded_channel();
    executor::spawn(async move {
        let mut held_acks = Vec::new();
        let mut hold_next = hold_first_reconcile;
        while let Some(message) = room_rx.recv().await {
            match message {
                RoomMessage::ReconcileCommittedRange {
                    response_sequence,
                    ack,
                    ..
                } if hold_next => {
                    // Kept alive, never answered: a dropped sender would
                    // fail the reconcile instead of leaving it pending.
                    let _ = reconcile_tx.send(response_sequence);
                    hold_next = false;
                    held_acks.push(ack);
                }
                RoomMessage::ReconcileCommittedRange {
                    backend_generation,
                    response_sequence,
                    ack,
                    ..
                } => {
                    let _ = reconcile_tx.send(response_sequence);
                    let _ = ack.send(RoomListReconcileAck::Projected {
                        backend_generation,
                        room_generation: 1,
                        response_sequence,
                    });
                }
                RoomMessage::StopSyncObservation { ack, .. } => {
                    let _ = ack.send(());
                }
                _ => {}
            }
        }
    });
    executor::spawn(async move { while timeline_rx.recv().await.is_some() {} });
    let diagnostics = SlidingSyncDiagnostics::default();
    let owner = diagnostics.owner();
    let handle = SyncActor::spawn(
        session.clone(),
        action_tx,
        event_tx,
        room_tx,
        timeline_tx,
        Arc::new(AtomicU64::new(0)),
        koushi_sdk::new_encryption_sync_permit_owner(),
        diagnostics.clone(),
        None,
        Some(account_tx),
    );
    Harness {
        fixture,
        handle: Some(handle),
        actions,
        events,
        account_rx,
        session,
        owner,
        diagnostics,
        reconciles,
    }
}

fn request_id(sequence: u64) -> RequestId {
    RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence,
    }
}

impl Harness {
    async fn command(&self, command: SyncCommand) {
        assert!(
            self.handle
                .as_ref()
                .expect("actor")
                .send(SyncMessage::Command(command))
                .await
        );
    }

    async fn next_status(&mut self, context: &str) -> SyncLifecycleStatus {
        let deadline = executor::Instant::now() + STATUS_DEADLINE;
        loop {
            let batch = executor::timeout_at(deadline, self.actions.recv())
                .await
                .unwrap_or_else(|_| panic!("no sync status before deadline: {context}"))
                .expect("action channel open");
            for action in batch {
                if let AppAction::SyncStatusChanged { status, .. } = action {
                    return status;
                }
            }
        }
    }

    /// Wait for the first status matching `want`, returning every status seen.
    async fn wait_status(
        &mut self,
        context: &str,
        want: impl Fn(&SyncLifecycleStatus) -> bool,
    ) -> Vec<SyncLifecycleStatus> {
        let deadline = executor::Instant::now() + STATUS_DEADLINE;
        let mut seen = Vec::new();
        loop {
            // A status that keeps flipping must fail the test, not hang it.
            assert!(
                executor::Instant::now() < deadline,
                "{context}: not reached after {} statuses",
                seen.len()
            );
            let status = self.next_status(context).await;
            let done = want(&status);
            seen.push(status);
            if done {
                return seen;
            }
            assert!(
                !matches!(seen.last(), Some(SyncLifecycleStatus::Failed { .. })) || done,
                "{context}: unexpected failure, saw {seen:?}"
            );
        }
    }

    async fn start(&self) {
        self.command(SyncCommand::Start {
            request_id: request_id(1),
        })
        .await;
    }

    /// Every status already delivered to the action channel, without waiting.
    fn drain_statuses(&mut self) -> Vec<SyncLifecycleStatus> {
        let mut seen = Vec::new();
        while let Ok(batch) = self.actions.try_recv() {
            for action in batch {
                if let AppAction::SyncStatusChanged { status, .. } = action {
                    seen.push(status);
                }
            }
        }
        seen
    }

    async fn next_reconcile(&mut self, context: &str) -> u64 {
        executor::timeout(STATUS_DEADLINE, self.reconciles.recv())
            .await
            .unwrap_or_else(|_| panic!("no room-list reconciliation before deadline: {context}"))
            .expect("room actor alive")
    }

    async fn start_running(&mut self) {
        self.command(SyncCommand::Start {
            request_id: request_id(1),
        })
        .await;
        self.wait_status("initial run", |status| {
            matches!(status, SyncLifecycleStatus::Running)
        })
        .await;
    }

    /// The rejection handed to the account lock flow, fenced to this session.
    async fn credentials_rejected(&mut self) -> bool {
        let message = executor::timeout(STATUS_DEADLINE, self.account_rx.recv())
            .await
            .expect("credential rejection reported before deadline")
            .expect("account channel open");
        match message {
            crate::account::AccountMessage::SyncCredentialsRejected {
                session,
                soft_logout,
            } => {
                assert!(
                    std::sync::Weak::ptr_eq(&session, &Arc::downgrade(&self.session)),
                    "the report names the session this actor was built for"
                );
                soft_logout
            }
            _ => panic!("unexpected account message"),
        }
    }

    /// Whether a `SyncEvent::Failed` was broadcast to Core clients.
    fn failed_event_emitted(&mut self) -> bool {
        let mut failed = false;
        while let Ok(event) = self.events.try_recv() {
            failed |= matches!(event, CoreEvent::Sync(SyncEvent::Failed));
        }
        failed
    }

    fn no_account_message(&mut self) {
        assert!(
            self.account_rx.try_recv().is_err(),
            "no credential rejection may be reported"
        );
    }

    /// This actor's `error_recovery` records, as `(class, probe, decision)`.
    fn recovery_records(
        &self,
        since: koushi_diagnostics::test_support::DetailCursor,
    ) -> Vec<(String, String, String)> {
        let field = |record: &koushi_diagnostics::DiagnosticRecord, key: &str| {
            record
                .event
                .fields
                .iter()
                .find(|field| field.key == key)
                .and_then(|field| match &field.value {
                    koushi_diagnostics::DiagnosticValue::Token(value) => Some(value.to_string()),
                    koushi_diagnostics::DiagnosticValue::Count(value) => Some(value.to_string()),
                    _ => None,
                })
                .unwrap_or_default()
        };
        koushi_diagnostics::test_support::detail_records_since(since)
            .iter()
            .filter(|record| {
                record.event.source == "core.sync"
                    && record.event.stage == "error_recovery"
                    && field(record, "sync_owner") == self.owner.get().to_string()
            })
            .map(|record| {
                (
                    field(record, "error_class"),
                    field(record, "session_probe"),
                    field(record, "decision"),
                )
            })
            .collect()
    }

    /// The `failure_variant` of every `Offline` this actor's SDK service
    /// entered.
    fn offline_variants(
        &self,
        since: koushi_diagnostics::test_support::DetailCursor,
    ) -> Vec<&'static str> {
        use koushi_diagnostics::DiagnosticValue;

        koushi_diagnostics::test_support::detail_records_since(since)
            .iter()
            .filter(|record| {
                record.event.source == "core.sync" && record.event.stage == "sync_service_state"
            })
            .filter_map(|record| {
                let value = |key: &str| {
                    record
                        .event
                        .fields
                        .iter()
                        .find(|field| field.key == key)
                        .map(|field| field.value.clone())
                };
                if value("state") != Some(DiagnosticValue::Token("offline"))
                    || value("sync_owner") != Some(DiagnosticValue::Count(self.owner.get()))
                {
                    return None;
                }
                match value("failure_variant") {
                    Some(DiagnosticValue::Token(variant)) => Some(variant),
                    other => panic!("offline without a failure variant: {other:?}"),
                }
            })
            .collect()
    }

    /// This actor's `stalled_restart` records, as
    /// `(origin, failures, decision, pause in ms)`.
    fn stalled_records(
        &self,
        since: koushi_diagnostics::test_support::DetailCursor,
    ) -> Vec<(&'static str, u64, &'static str, u64)> {
        use koushi_diagnostics::DiagnosticValue as Value;

        koushi_diagnostics::test_support::detail_records_since(since)
            .iter()
            .filter(|record| {
                record.event.source == "core.sync" && record.event.stage == "stalled_restart"
            })
            .filter_map(|record| {
                let value = |key: &str| {
                    record
                        .event
                        .fields
                        .iter()
                        .find(|field| field.key == key)
                        .map(|field| field.value.clone())
                };
                if value("sync_owner") != Some(Value::Count(self.owner.get())) {
                    return None;
                }
                match (
                    value("origin"),
                    value("failures_without_progress"),
                    value("decision"),
                    value("pause_ms"),
                ) {
                    (
                        Some(Value::Token(origin)),
                        Some(Value::Count(failures)),
                        Some(Value::Token(decision)),
                        Some(Value::Milliseconds(pause)),
                    ) => Some((origin, failures, decision, pause)),
                    other => panic!("incomplete stalled_restart record: {other:?}"),
                }
            })
            .collect()
    }

    fn fail_requests(&self, connection: &'static str, failure: RequestFailure) {
        self.fixture.update(|state| {
            state.sync_fault = SyncFault::Failing {
                connection,
                failure,
            };
        });
    }

    /// Answer every request again, each connection with a new position.
    fn heal(&self) {
        self.fixture.update(|state| {
            state.sync_fault = SyncFault::None;
            state.epoch += 1;
        });
    }

    /// Wait until a restart is paused at the cap, so that no attempt is under
    /// way. An attempt that meets the heal halfway can take the healthy
    /// connection's only new answer and then fail; the fixture would hold that
    /// connection's next long poll forever.
    async fn reach_a_long_pause(&self) {
        let pause = restart_budget::stalled_restart_pause(u32::MAX);
        let seen = self.fixture.read(|state| state.failed_requests.len());
        // The sixth failure is the first with a pause at the cap.
        let wanted = (seen + 1).max(6);
        assert!(
            self.fixture
                .wait(move |state| state.failed_requests.len() >= wanted)
                .await
        );
        executor::sleep(pause / 4).await;
    }

    async fn restart(&self) {
        self.command(SyncCommand::Restart {
            request_id: request_id(2),
        })
        .await;
    }

    async fn shutdown(mut self) {
        if let Some(handle) = self.handle.take() {
            assert!(handle.shutdown().await, "sync actor shut down in time");
        }
    }
}

fn is_auth_failure(status: &SyncLifecycleStatus) -> bool {
    matches!(status, SyncLifecycleStatus::Failed { reason } if reason == "sync_failed_auth")
}

/// RED for #2569 (Running → Error): the SDK publishes `Error` for an
/// `M_UNKNOWN_TOKEN` without soft logout and stops both workers. When the
/// session cannot be confirmed usable, the actor must surface an actionable
/// authentication failure instead of staying in `Reconnecting`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_then_unknown_token_with_rejected_session_surfaces_auth_failure() {
    let mut harness = harness().await;
    harness.start_running().await;

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Unauthorized { soft_logout: false };
    });
    let seen = harness
        .wait_status("unknown token while running", is_auth_failure)
        .await;
    assert!(
        seen.iter()
            .all(|status| !matches!(status, SyncLifecycleStatus::Running)),
        "no false Running after the rejection: {seen:?}"
    );
    // No restart loop on rejected credentials: the actor never re-enters the
    // SDK sync after the rejection was confirmed.
    assert!(!harness.credentials_rejected().await);
    assert!(
        harness.failed_event_emitted(),
        "Core clients see the failure"
    );
    let rejected_requests = harness
        .fixture
        .read(|state| state.unauthorized_sync_responses);
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    harness.shutdown().await;
    assert!(
        rejected_requests <= 2,
        "one rejected request per connection"
    );
}

/// RED for #2569 (Offline → Error): an `Error` published after the SDK left
/// offline mode used to be swallowed because the observer was already
/// `reconnecting`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_then_unknown_token_is_not_swallowed() {
    let mut harness = harness().await;
    harness.start_running().await;

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::OfflineThenUnauthorized;
        state.whoami = WhoamiFault::Unauthorized { soft_logout: false };
    });
    let seen = harness
        .wait_status("offline then unknown token", is_auth_failure)
        .await;
    assert!(
        seen.iter().any(|status| matches!(
            status,
            SyncLifecycleStatus::Reconnecting { reason } if reason == "network_offline"
        )),
        "offline mode projects Reconnecting(network_offline) first: {seen:?}"
    );
    assert!(!harness.credentials_rejected().await);
    harness.shutdown().await;
}

/// RED for #2569 (successful refresh / transient rejection): when the session
/// is independently confirmed usable, one supervised restart must recover the
/// run, with fresh room-list and encryption evidence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_token_with_confirmed_session_restarts_and_recovers() {
    let mut harness = harness().await;
    harness.start_running().await;
    let pre_loss_sequence = harness.next_reconcile("initial room-list handoff").await;
    let healthy_epoch = harness.fixture.read(|state| state.epoch);

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Ok;
        state.heal_on_whoami = true;
    });
    harness
        .wait_status("error enters recovery", |status| {
            matches!(status, SyncLifecycleStatus::Reconnecting { .. })
        })
        .await;
    harness
        .wait_status("recovered after confirmed session", |status| {
            matches!(status, SyncLifecycleStatus::Running)
        })
        .await;
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    // Both replacement proof inputs, checked independently of the status:
    // the restarted room-list connection committed a response beyond the
    // pre-loss one and handed it to the room actor, and the restarted
    // encryption connection received a response of the healed epoch.
    let mut replacement_sequence = None;
    while let Ok(sequence) = harness.reconciles.try_recv() {
        replacement_sequence = Some(sequence);
    }
    assert!(
        replacement_sequence.is_some_and(|sequence| sequence > pre_loss_sequence),
        "a fresh room-list response was reconciled after the loss: \
         {replacement_sequence:?} vs {pre_loss_sequence}"
    );
    let (epoch, room_list_served, encryption_served) = harness.fixture.read(|state| {
        (
            state.epoch,
            state.served.get("room-list").copied(),
            state.served.get("encryption").copied(),
        )
    });
    assert!(epoch > healthy_epoch, "the fixture healed into a new epoch");
    assert_eq!(
        room_list_served,
        Some(epoch),
        "room list answered after heal"
    );
    assert_eq!(
        encryption_served,
        Some(epoch),
        "encryption answered after heal"
    );
    harness.no_account_message();
    harness.shutdown().await;
}

/// #2569 review: `Running` was projected by the run's first committed
/// response, but that response's reconciliation is still un-acked
/// (`connected` is false) when the terminal `Error` arrives. The Error
/// projects `Reconnecting`; once the restarted service satisfies the
/// replacement proof the status must return to `Running` even though the run
/// never became room-list connected before the loss.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn error_before_first_reconcile_ack_still_recovers_to_running() {
    let mut harness = harness_with(true).await;
    harness.start_running().await;

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Ok;
        state.heal_on_whoami = true;
    });
    harness
        .wait_status("error before first reconcile ack", |status| {
            matches!(status, SyncLifecycleStatus::Reconnecting { .. })
        })
        .await;
    harness
        .wait_status("recovered without a prior room-list handoff", |status| {
            matches!(status, SyncLifecycleStatus::Running)
        })
        .await;
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    harness.no_account_message();
    harness.shutdown().await;
}

/// #2569 re-review: a terminal `Error` before the run's first committed
/// response installs the replacement proof while nothing has projected
/// `Running` yet. The restarted room-list response must not take the
/// first-response path and publish `Running` while the replacement encryption
/// connection has not received a response: `Running` needs both proofs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_error_waits_for_both_replacement_proofs_before_running() {
    let mut harness = harness().await;
    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Ok;
        state.heal_on_whoami = true;
        state.hold_encryption = true;
    });
    harness.start().await;
    let seen = harness
        .wait_status("startup error enters recovery", |status| {
            matches!(status, SyncLifecycleStatus::Reconnecting { .. })
        })
        .await;
    assert!(
        seen.iter()
            .all(|status| !matches!(status, SyncLifecycleStatus::Running)),
        "no Running before the first committed response: {seen:?}"
    );
    // The restarted room-list connection committed a response: any
    // first-response `Running` would already be in the action channel.
    harness
        .next_reconcile("replacement room-list response")
        .await;
    let seen = harness.drain_statuses();
    assert!(
        seen.iter()
            .all(|status| !matches!(status, SyncLifecycleStatus::Running)),
        "no Running while the replacement encryption proof is pending: {seen:?}"
    );
    assert_eq!(
        harness
            .fixture
            .read(|state| state.served.get("encryption").copied()),
        None,
        "the encryption connection is still held"
    );

    harness
        .fixture
        .update(|state| state.hold_encryption = false);
    harness
        .wait_status("recovered once both proofs hold", |status| {
            matches!(status, SyncLifecycleStatus::Running)
        })
        .await;
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    harness.no_account_message();
    harness.shutdown().await;
}

/// Retry exhaustion: the session keeps probing usable while sync keeps being
/// rejected. The actor makes a bounded number of restarts, one at a time, then
/// fails with a restartable status. It never locks the session for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_rejection_with_usable_probe_exhausts_bounded_restarts() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Ok;
    });
    let seen = harness
        .wait_status("retry exhaustion", |status| {
            matches!(status, SyncLifecycleStatus::Failed { reason } if reason == "sync_failed_http")
        })
        .await;
    assert!(
        seen.iter()
            .all(|status| !matches!(status, SyncLifecycleStatus::Running)),
        "no false Running while every restart is rejected: {seen:?}"
    );
    assert_eq!(
        harness.fixture.read(|state| state.whoami_calls),
        error_recovery::MAX_ERROR_RECOVERY_ATTEMPTS,
        "one probe per restart, none after exhaustion"
    );
    let decisions: Vec<_> = harness
        .recovery_records(since)
        .into_iter()
        .map(|(_, _, decision)| decision)
        .collect();
    let mut expected =
        vec!["restart".to_owned(); error_recovery::MAX_ERROR_RECOVERY_ATTEMPTS as usize];
    expected.push("fail".to_owned());
    assert_eq!(decisions, expected);
    harness.no_account_message();
    harness.shutdown().await;
}

/// Cancellation: an explicit stop while the session probe is in flight ends
/// the run as Stopped, makes no restart and reports nothing to the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_during_session_probe_cancels_recovery() {
    let mut harness = harness().await;
    harness.start_running().await;

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Hold;
    });
    harness
        .wait_status("probe in flight", |status| {
            matches!(status, SyncLifecycleStatus::Reconnecting { .. })
        })
        .await;
    harness
        .command(SyncCommand::Stop {
            request_id: request_id(2),
        })
        .await;
    harness
        .wait_status("stopped during probe", |status| {
            matches!(status, SyncLifecycleStatus::Stopped)
        })
        .await;
    let rejected = harness
        .fixture
        .read(|state| state.unauthorized_sync_responses);
    // Releasing the held probe after the stop must not revive the run.
    harness
        .fixture
        .update(|state| state.whoami = WhoamiFault::Ok);
    harness.shutdown().await;
    assert!(rejected <= 2, "no restart after the stop");
}

/// Soft logout reported by the independent probe is preserved into the lock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn soft_logout_probe_rejection_is_preserved() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Unauthorized { soft_logout: true };
    });
    harness.wait_status("soft logout", is_auth_failure).await;
    assert!(
        harness.credentials_rejected().await,
        "soft_logout preserved"
    );
    assert_eq!(
        harness.recovery_records(since),
        vec![(
            "credentials_rejected".to_owned(),
            "rejected_soft_logout".to_owned(),
            "lock_session".to_owned()
        )]
    );
    harness.shutdown().await;
}

/// Ordinary offline recovery stays under SDK supervision: no probe, no
/// restart from Koushi, and Running returns through fresh evidence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_offline_recovery_stays_under_sdk_supervision() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness
        .fixture
        .update(|state| state.sync_fault = SyncFault::OfflineThenHeal);
    let seen = harness
        .wait_status("offline recovery", |status| {
            matches!(status, SyncLifecycleStatus::Running)
        })
        .await;
    assert!(
        seen.iter().any(|status| matches!(
            status,
            SyncLifecycleStatus::Reconnecting { reason } if reason == "network_offline"
        )),
        "offline projects Reconnecting: {seen:?}"
    );
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 0);
    assert!(harness.recovery_records(since).is_empty());
    harness.no_account_message();
    harness.shutdown().await;
}

fn is_running(status: &SyncLifecycleStatus) -> bool {
    matches!(status, SyncLifecycleStatus::Running)
}

fn is_stalled(status: &SyncLifecycleStatus) -> bool {
    matches!(
        status,
        SyncLifecycleStatus::Reconnecting { reason } if reason == koushi_state::SYNC_REASON_STALLED
    )
}

fn is_failed(status: &SyncLifecycleStatus) -> bool {
    matches!(status, SyncLifecycleStatus::Failed { .. })
}

/// The records of one stall of `origin` that ends in `give_up`.
fn full_stall_records(origin: &'static str) -> Vec<(&'static str, u64, &'static str, u64)> {
    let restarts = restart_budget::MAX_STALLED_RESTARTS;
    let mut records = vec![(origin, 1, "leave_to_sdk", 0)];
    records.extend((1..=restarts).map(|attempt| {
        (
            origin,
            u64::from(attempt) + 1,
            "pause",
            restart_budget::stalled_restart_pause(attempt).as_millis() as u64,
        )
    }));
    records.push((origin, u64::from(restarts) + 2, "give_up", 0));
    records
}

/// RED for #2894: the same room-list request fails again and again while
/// `/versions` is healthy. The restarts are paused for longer and longer, they
/// end, the user sees two changes in all, and a retry resumes the run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_failure_without_progress_backs_off_ends_and_can_be_retried() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness.fail_requests("room-list", RequestFailure::Refused);
    let seen = harness.wait_status("restarts exhausted", is_failed).await;
    assert_eq!(
        seen,
        [
            SyncLifecycleStatus::Reconnecting {
                reason: "network_offline".to_owned()
            },
            SyncLifecycleStatus::Reconnecting {
                reason: koushi_state::SYNC_REASON_STALLED.to_owned()
            },
            SyncLifecycleStatus::Failed {
                reason: "sync_failed_http".to_owned()
            },
        ],
        "one state change per stage, not one per attempt"
    );
    assert_eq!(
        harness.stalled_records(since),
        full_stall_records("room_list")
    );
    let requests = harness.fixture.read(|state| state.failed_requests.clone());
    assert_eq!(
        requests.len(),
        restart_budget::MAX_STALLED_RESTARTS as usize + 2,
        "the first failure, the SDK's own restart and the paused ones"
    );
    assert!(
        requests
            .iter()
            .all(|(_, pos)| pos.is_some() && *pos == requests[0].1),
        "every attempt resumes from the same position: {requests:?}"
    );
    for (attempt, pair) in (1..).zip(requests[1..].windows(2)) {
        let pause = restart_budget::stalled_restart_pause(attempt);
        let gap = pair[1].0.duration_since(pair[0].0);
        assert!(
            gap >= pause,
            "restart {attempt}: {gap:?} is under {pause:?}"
        );
    }
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 0);
    harness.no_account_message();

    // The retry action.
    harness.heal();
    harness.restart().await;
    harness
        .wait_status("retry after the failure", is_running)
        .await;
    assert!(
        harness.drain_statuses().is_empty(),
        "the resumed run is stable"
    );
    harness.shutdown().await;
}

/// The encryption connection fails while the room list keeps committing. Those
/// commits are not progress of the failing connection: they neither reset its
/// count nor flip the status back to `Running` on every attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_list_progress_does_not_hide_a_failing_encryption_connection() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    // Both connections answered: the failure is a loss, not a slow start.
    assert!(
        harness
            .fixture
            .wait(|state| state.served.contains_key("encryption"))
            .await
    );
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness.fail_requests("encryption", RequestFailure::RefusedWhileOtherAdvances);
    harness.wait_status("encryption stalled", is_stalled).await;
    let seen = harness.wait_status("restarts exhausted", is_failed).await;
    assert_eq!(seen.len(), 1, "nothing between stalled and failed");
    assert_eq!(
        harness.stalled_records(since),
        full_stall_records("encryption")
    );
    let (epoch, room_list_served) = harness
        .fixture
        .read(|state| (state.epoch, state.served.get("room-list").copied()));
    assert!(
        room_list_served.is_some_and(|served| served > 2),
        "the room list did advance meanwhile: {room_list_served:?} of {epoch}"
    );
    let snapshot = harness.diagnostics.snapshot();
    assert_eq!(snapshot.lifecycle, crate::SlidingSyncLifecycle::Failed);
    assert!(!snapshot.connectivity_proven);
    assert!(snapshot.server_reachable, "a refusal is an answer");
    assert_eq!(
        snapshot.consecutive_failure_count,
        u64::from(restart_budget::MAX_STALLED_RESTARTS) + 2
    );
    harness.shutdown().await;
}

/// The same stall healing by itself: diagnostics return to `Running` when the
/// encryption connection completes the proof pair after the room list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_follow_a_proof_that_encryption_completes() {
    let mut harness = harness().await;
    harness.start_running().await;
    harness.fail_requests("encryption", RequestFailure::RefusedWhileOtherAdvances);
    harness.wait_status("encryption stalled", is_stalled).await;
    assert!(!harness.diagnostics.snapshot().connectivity_proven);

    // Hold encryption: the attempt after the pause commits only the room list.
    harness.reach_a_long_pause().await;
    while harness.reconciles.try_recv().is_ok() {}
    harness.fixture.update(|state| state.hold_encryption = true);
    harness.heal();
    harness
        .next_reconcile("room list commits during the stall")
        .await;
    // The observer handles the answer to that reconciliation.
    executor::sleep(restart_budget::stalled_restart_pause(u32::MAX)).await;
    let snapshot = harness.diagnostics.snapshot();
    assert_eq!(
        snapshot.lifecycle,
        crate::SlidingSyncLifecycle::Reconnecting
    );
    assert!(!snapshot.connectivity_proven);
    assert!(snapshot.consecutive_failure_count >= 6);
    assert!(harness.drain_statuses().is_empty(), "still stalled");

    harness
        .fixture
        .update(|state| state.hold_encryption = false);
    harness.wait_status("both answered", is_running).await;
    let snapshot = harness.diagnostics.snapshot();
    assert_eq!(snapshot.lifecycle, crate::SlidingSyncLifecycle::Running);
    assert!(snapshot.connectivity_proven);
    assert_eq!(snapshot.consecutive_failure_count, 0);
    harness.shutdown().await;
}

/// A 200 that leaves the position where it was is not progress: the restarts
/// stay bounded on either connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_without_a_position_advance_do_not_refill_the_budget() {
    for connection in ["encryption", "room-list"] {
        let mut harness = harness().await;
        harness.start_running().await;
        assert!(
            harness
                .fixture
                .wait(move |state| state.served.contains_key(connection))
                .await
        );
        harness.fail_requests(connection, RequestFailure::RefusedAfterUnchangedPosition);
        let seen = harness.wait_status(connection, is_failed).await;
        assert_eq!(
            harness.fixture.read(|state| state.failed_requests.len()),
            restart_budget::MAX_STALLED_RESTARTS as usize + 2,
            "{connection}: {seen:?}"
        );
        harness.shutdown().await;
    }
}

/// A committed position gives the next stall its full budget again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_position_advance_resets_the_restart_budget() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;

    harness.fail_requests("room-list", RequestFailure::Dropped);
    harness.wait_status("first stall", is_stalled).await;
    harness.reach_a_long_pause().await;
    harness.heal();
    let seen = harness
        .wait_status("recovered without a retry", is_running)
        .await;
    assert_eq!(seen.len(), 1, "no status while the attempts went on");

    let since = koushi_diagnostics::test_support::detail_cursor();
    harness.fail_requests("room-list", RequestFailure::Refused);
    let seen = harness.wait_status("second stall ends", is_failed).await;
    assert_eq!(seen.len(), 3, "reported as a new loss: {seen:?}");
    assert_eq!(
        harness.stalled_records(since),
        full_stall_records("room_list")
    );
    harness.shutdown().await;
}

/// A transient failure is never given up, so a long outage of the sync
/// endpoint heals by itself, at the capped pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transient_failure_outlasts_the_budget_and_heals() {
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let mut harness = harness().await;
    harness.start_running().await;
    let since = koushi_diagnostics::test_support::detail_cursor();

    harness.fail_requests("room-list", RequestFailure::Dropped);
    let beyond_budget = restart_budget::MAX_STALLED_RESTARTS as usize + 4;
    assert!(
        harness
            .fixture
            .wait(move |state| state.failed_requests.len() >= beyond_budget)
            .await
    );
    let records = harness.stalled_records(since);
    assert!(
        records
            .iter()
            .all(|(_, _, decision, _)| *decision != "give_up"),
        "{records:?}"
    );
    harness.reach_a_long_pause().await;
    harness.heal();
    let seen = harness.wait_status("healed", is_running).await;
    assert_eq!(
        seen.iter().filter(|status| is_stalled(status)).count(),
        1,
        "stalled is reported once: {seen:?}"
    );
    harness.no_account_message();
    harness.shutdown().await;
}

/// The retry action works during a pause too: it replaces the waiting run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_during_a_pause_replaces_the_waiting_run() {
    let mut harness = harness().await;
    harness.start_running().await;
    harness.fail_requests("room-list", RequestFailure::Dropped);
    harness.wait_status("stalled", is_stalled).await;

    harness.restart().await;
    harness
        .wait_status("old run stopped", |status| {
            matches!(status, SyncLifecycleStatus::Stopped)
        })
        .await;
    // Only now: healed earlier, the waiting run could recover by itself.
    harness.heal();
    let seen = harness.wait_status("new run", is_running).await;
    assert_eq!(seen[0], SyncLifecycleStatus::Starting);
    harness.shutdown().await;
}

/// #2894: giving up is final. Without the user's retry nothing restarts sync
/// again, even when the server has recovered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn giving_up_ends_the_restarts() {
    let mut harness = harness().await;
    harness.start_running().await;
    harness.fail_requests("room-list", RequestFailure::Refused);
    harness.wait_status("restarts exhausted", is_failed).await;

    let requests = harness.fixture.read(|state| state.failed_requests.len());
    // Longer than any pause: a further restart would show up.
    let quiet = restart_budget::stalled_restart_pause(u32::MAX) * 3;
    executor::sleep(quiet).await;
    assert_eq!(
        harness.fixture.read(|state| state.failed_requests.len()),
        requests
    );
    harness.heal();
    executor::sleep(quiet).await;
    assert!(harness.drain_statuses().is_empty());
    harness.shutdown().await;
}

/// Sign-out and explicit stop: a pause is cancelled and nothing restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_during_a_stall_ends_the_restarts() {
    let mut harness = harness().await;
    harness.start_running().await;
    harness.fail_requests("room-list", RequestFailure::Dropped);
    harness.wait_status("stalled", is_stalled).await;

    harness
        .command(SyncCommand::Stop {
            request_id: request_id(2),
        })
        .await;
    harness
        .wait_status("stopped", |status| {
            matches!(status, SyncLifecycleStatus::Stopped)
        })
        .await;
    let requests = harness.fixture.read(|state| state.failed_requests.len());
    // Longer than any pause: a surviving restart would show up.
    executor::sleep(restart_budget::stalled_restart_pause(u32::MAX) * 3).await;
    assert_eq!(
        harness.fixture.read(|state| state.failed_requests.len()),
        requests
    );
    assert!(harness.drain_statuses().is_empty());
    harness.shutdown().await;
}

/// #2569 is unchanged during a stall: a rejected token ends it at once through
/// the session probe and the account's lock flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_token_during_a_stall_still_locks_the_session() {
    let mut harness = harness().await;
    harness.start_running().await;
    harness.fail_requests("room-list", RequestFailure::Dropped);
    harness.wait_status("stalled", is_stalled).await;

    harness.fixture.update(|state| {
        state.sync_fault = SyncFault::Unauthorized { soft_logout: false };
        state.whoami = WhoamiFault::Unauthorized { soft_logout: false };
    });
    harness
        .wait_status("token rejected during the stall", is_auth_failure)
        .await;
    assert!(!harness.credentials_rejected().await);
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    harness.shutdown().await;
}

/// Same-position requests that prove the SDK is looping rather than resuming a
/// request it cancelled itself.
const LOOPING_RESUMES: usize = 5;

/// Run `script` through the real SDK supervisor, on top of a run that already
/// committed its first response, and check that every answer was committed once
/// without leaving `Running` and that the known room received all of it.
async fn assert_answers_commit_without_offline(script: RoomListAnswers) {
    use matrix_sdk::ruma::{
        OwnedEventId,
        events::{
            receipt::{ReceiptThread, ReceiptType},
            typing::SyncTypingEvent,
        },
        owned_room_id, owned_user_id, room_id,
    };

    let mut harness = harness().await;
    let since = koushi_diagnostics::test_support::detail_cursor();
    let client = harness.session.client();
    let known_typing = Arc::new(AtomicU64::new(0));
    let seen_typing = known_typing.clone();
    client.add_room_event_handler(
        &owned_room_id!("!b-known:example.invalid"),
        move |_event: SyncTypingEvent| {
            let seen_typing = seen_typing.clone();
            async move {
                seen_typing.fetch_add(1, Ordering::SeqCst);
            }
        },
    );
    harness
        .fixture
        .update(|state| state.room_list_answers = script);
    harness.start_running().await;

    // The request that resumes from the last answer is sent only after that
    // answer was handled and its position committed.
    let settled = harness
        .fixture
        .wait(move |state| {
            state.resumed_from.get(script.total).is_some_and(|n| *n > 0)
                || state.resumed_from.iter().any(|n| *n >= LOOPING_RESUMES)
        })
        .await;
    let resumed_from = harness.fixture.read(|state| state.resumed_from.clone());
    let offline = harness.offline_variants(since);
    assert!(
        settled && resumed_from.last().is_some_and(|n| *n > 0),
        "sync never got past an answer naming an unknown room: \
         requests per position {resumed_from:?}, SDK offline transitions {offline:?}"
    );
    assert!(
        offline.is_empty(),
        "a healthy connection never goes offline: {offline:?}"
    );
    let statuses = harness.drain_statuses();
    assert!(
        !statuses
            .iter()
            .any(|status| matches!(status, SyncLifecycleStatus::Reconnecting { .. })),
        "the run stays connected: {statuses:?}"
    );

    // Nothing of the known room was lost or skipped.
    let known = client
        .get_room(room_id!("!b-known:example.invalid"))
        .expect("the known room was stored");
    let (cache, _drop_handles) = client
        .event_cache()
        .expect("event cache")
        .room(known.room_id())
        .await
        .expect("known room cache");
    for n in 1..=script.total {
        let event_id: OwnedEventId = format!("$known-{n}").try_into().expect("event id");
        assert!(
            cache.find_event(&event_id).await.expect("cache").is_some(),
            "message {n} of the known room reached the event cache"
        );
    }
    let (receipt_event, _) = known
        .load_user_receipt(
            ReceiptType::Read,
            &ReceiptThread::Unthreaded,
            &owned_user_id!("@fixture-peer:example.invalid"),
        )
        .await
        .expect("receipt store")
        .expect("the known room's receipt was stored");
    assert_eq!(receipt_event.as_str(), format!("$known-{}", script.total));
    assert_eq!(
        known_typing.load(Ordering::SeqCst),
        script.total as u64,
        "every typing notice of the known room was delivered once"
    );
    assert!(
        client
            .get_room(room_id!("!a-unknown:example.invalid"))
            .is_some()
            == script.unknown_arrives,
        "only the room's own data creates it, not an extension entry"
    );
    if script.unknown_arrives {
        // Skipping the cache update lost nothing durable: the receipt that
        // came before the room applies to it now.
        let arrived = client
            .get_room(room_id!("!a-unknown:example.invalid"))
            .expect("the room arrived");
        let event_id: OwnedEventId = format!("$unknown-{}", script.total - 1)
            .try_into()
            .expect("event id");
        let (cache, _drop_handles) = client
            .event_cache()
            .expect("event cache")
            .room(arrived.room_id())
            .await
            .expect("arrived room cache");
        assert!(
            cache.find_event(&event_id).await.expect("cache").is_some(),
            "the arrived room's message reached the event cache"
        );
        let (receipt_event, _) = arrived
            .load_user_receipt(
                ReceiptType::Read,
                &ReceiptThread::Unthreaded,
                &owned_user_id!("@fixture-peer:example.invalid"),
            )
            .await
            .expect("receipt store")
            .expect("the receipt that preceded the room was kept");
        assert_eq!(receipt_event, event_id);
    }
    harness.no_account_message();
    harness.shutdown().await;
}

/// RED for #2894: one receipts-extension entry for a room this client does not
/// know made the SDK fail the whole response.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_for_an_unknown_room_does_not_stop_sync() {
    assert_answers_commit_without_offline(RoomListAnswers {
        total: 1,
        unknown_receipt: true,
        unknown_typing: false,
        unknown_arrives: false,
    })
    .await;
}

/// RED for #2894: the same through the typing extension.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_notice_for_an_unknown_room_does_not_stop_sync() {
    assert_answers_commit_without_offline(RoomListAnswers {
        total: 1,
        unknown_receipt: false,
        unknown_typing: true,
        unknown_arrives: false,
    })
    .await;
}

/// RED for #2894, the reported loop: `/versions` stays healthy and every
/// answer after the first committed one names an unknown room. The position was
/// never committed, so the server repeated the answer and the SDK cycled
/// Offline → Running without progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_unknown_room_answers_make_progress_instead_of_looping_offline() {
    assert_answers_commit_without_offline(RoomListAnswers {
        total: 4,
        unknown_receipt: true,
        unknown_typing: true,
        unknown_arrives: false,
    })
    .await;
}

/// #2894: a receipt can precede its room. Going on without the room must not
/// lose the receipt: it is there once the room arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receipt_that_precedes_its_room_is_kept_until_the_room_arrives() {
    assert_answers_commit_without_offline(RoomListAnswers {
        total: 3,
        unknown_receipt: true,
        unknown_typing: true,
        unknown_arrives: true,
    })
    .await;
}

mod decision {
    use super::super::error_recovery::*;
    use crate::{
        SlidingSyncFailureDiagnostic, SlidingSyncFailureKind, SlidingSyncFailureRetryability,
        SlidingSyncFailureStage, SlidingSyncHttpErrorSource, SlidingSyncHttpStatus,
        SlidingSyncMatrixErrorKind,
    };
    use koushi_protocol::failure::SyncFailureKind;

    fn diagnostic(
        kind: SlidingSyncFailureKind,
        status: SlidingSyncHttpStatus,
        matrix: SlidingSyncMatrixErrorKind,
    ) -> SlidingSyncFailureDiagnostic {
        SlidingSyncFailureDiagnostic {
            kind,
            http_status: status,
            matrix_error_kind: matrix,
            http_error_source: SlidingSyncHttpErrorSource::ServerResponse,
            retryability: SlidingSyncFailureRetryability::Permanent,
            ..SlidingSyncFailureDiagnostic::default()
        }
    }

    #[test]
    fn classification_is_typed() {
        let unknown_token = diagnostic(
            SlidingSyncFailureKind::Auth,
            SlidingSyncHttpStatus::Unauthorized,
            SlidingSyncMatrixErrorKind::UnknownToken,
        );
        assert_eq!(
            classify_sync_error(&unknown_token, true),
            SyncErrorClass::CredentialsRejected { soft_logout: true }
        );
        let forbidden = diagnostic(
            SlidingSyncFailureKind::Auth,
            SlidingSyncHttpStatus::Forbidden,
            SlidingSyncMatrixErrorKind::Forbidden,
        );
        assert!(matches!(
            classify_sync_error(&forbidden, false),
            SyncErrorClass::Permanent(_)
        ));
        let refresh = SlidingSyncFailureDiagnostic {
            http_error_source: SlidingSyncHttpErrorSource::TokenRefresh,
            kind: SlidingSyncFailureKind::Http,
            ..SlidingSyncFailureDiagnostic::default()
        };
        assert_eq!(
            classify_sync_error(&refresh, false),
            SyncErrorClass::RefreshFailed
        );
        let supervisor = SlidingSyncFailureDiagnostic {
            kind: SlidingSyncFailureKind::Internal,
            stage: SlidingSyncFailureStage::Supervisor,
            ..SlidingSyncFailureDiagnostic::default()
        };
        assert_eq!(
            classify_sync_error(&supervisor, false),
            SyncErrorClass::Recoverable
        );
        let store = SlidingSyncFailureDiagnostic {
            kind: SlidingSyncFailureKind::Store,
            ..SlidingSyncFailureDiagnostic::default()
        };
        assert_eq!(
            classify_sync_error(&store, false),
            SyncErrorClass::Permanent(SyncFailureKind::Store)
        );
    }

    #[test]
    fn permanent_errors_fail_without_a_probe() {
        assert_eq!(
            decide_error_recovery(SyncErrorClass::Permanent(SyncFailureKind::Store), None, 0),
            RecoveryDecision::Fail(SyncFailureKind::Store)
        );
    }

    #[test]
    fn restart_requires_a_usable_probe() {
        for class in [
            SyncErrorClass::CredentialsRejected { soft_logout: false },
            SyncErrorClass::RefreshFailed,
            SyncErrorClass::Recoverable,
        ] {
            assert_eq!(
                decide_error_recovery(class, None, 0),
                RecoveryDecision::Probe
            );
            assert_eq!(
                decide_error_recovery(class, Some(SessionProbe::Unavailable), 0),
                RecoveryDecision::Fail(SyncFailureKind::Http)
            );
            assert_eq!(
                decide_error_recovery(class, Some(SessionProbe::Usable), 0),
                RecoveryDecision::Restart {
                    attempt: 1,
                    backoff: error_recovery_backoff(1)
                }
            );
        }
    }

    #[test]
    fn rejection_locks_and_preserves_soft_logout_from_either_signal() {
        let rejected = Some(SessionProbe::Rejected { soft_logout: false });
        assert_eq!(
            decide_error_recovery(SyncErrorClass::RefreshFailed, rejected, 0),
            RecoveryDecision::LockSession { soft_logout: false }
        );
        assert_eq!(
            decide_error_recovery(
                SyncErrorClass::CredentialsRejected { soft_logout: true },
                rejected,
                0
            ),
            RecoveryDecision::LockSession { soft_logout: true }
        );
        assert_eq!(
            decide_error_recovery(
                SyncErrorClass::Recoverable,
                Some(SessionProbe::Rejected { soft_logout: true }),
                0
            ),
            RecoveryDecision::LockSession { soft_logout: true }
        );
    }

    #[test]
    fn restarts_are_bounded_and_backoff_is_capped() {
        let class = SyncErrorClass::CredentialsRejected { soft_logout: false };
        assert_eq!(
            decide_error_recovery(class, None, MAX_ERROR_RECOVERY_ATTEMPTS),
            RecoveryDecision::Fail(SyncFailureKind::Http),
            "exhaustion fails before probing again and never locks"
        );
        let mut previous = std::time::Duration::ZERO;
        for attempt in 1..=64 {
            let backoff = error_recovery_backoff(attempt);
            assert!(backoff >= previous);
            assert!(backoff <= std::time::Duration::from_secs(8));
            previous = backoff;
        }
    }

    #[test]
    fn probe_classification_is_typed() {
        let ok: Result<(), matrix_sdk::HttpError> = Ok(());
        assert_eq!(classify_session_probe(&ok), SessionProbe::Usable);
        let missing_refresh: Result<(), matrix_sdk::HttpError> =
            Err(matrix_sdk::HttpError::RefreshToken(
                matrix_sdk::RefreshTokenError::RefreshTokenRequired,
            ));
        assert_eq!(
            classify_session_probe(&missing_refresh),
            SessionProbe::Rejected { soft_logout: false }
        );
    }
}
