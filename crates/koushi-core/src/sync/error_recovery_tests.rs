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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WhoamiFault {
    Ok,
    Unauthorized { soft_logout: bool },
    /// Hold the request until the fixture closes.
    Hold,
}

struct FixtureState {
    sync_fault: SyncFault,
    whoami: WhoamiFault,
    /// After a successful `whoami`, heal sliding sync (new epoch).
    heal_on_whoami: bool,
    epoch: u64,
    served: HashMap<&'static str, u64>,
    whoami_calls: u32,
    unauthorized_sync_responses: u32,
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
                epoch: 1,
                served: HashMap::new(),
                whoami_calls: 0,
                unauthorized_sync_responses: 0,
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
        let txn_id = text
            .split_once("\r\n\r\n")
            .and_then(|(_, body)| serde_json::from_str::<serde_json::Value>(body).ok())
            .and_then(|request| request.get("txn_id").cloned());
        let mut state = lock.lock().unwrap();
        loop {
            if state.closed {
                return;
            }
            match state.sync_fault {
                SyncFault::OfflineThenUnauthorized => return,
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
                SyncFault::None => {
                    let epoch = state.epoch;
                    if state.served.get(conn).copied().unwrap_or(0) < epoch {
                        state.served.insert(conn, epoch);
                        drop(state);
                        let mut body = if conn == "encryption" {
                            serde_json::json!({"pos": format!("e{epoch}"), "extensions": {}})
                        } else {
                            serde_json::json!({
                                "pos": format!("r{epoch}"),
                                "lists": {"all_rooms": {"count": 0}},
                                "rooms": {},
                                "extensions": {}
                            })
                        };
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

struct Harness {
    fixture: Fixture,
    handle: Option<SyncActorHandle>,
    actions: mpsc::Receiver<Vec<AppAction>>,
    events: broadcast::Receiver<CoreEvent>,
    account_rx: mpsc::Receiver<crate::account::AccountMessage>,
    session: Arc<MatrixClientSession>,
}

async fn harness() -> Harness {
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
    executor::spawn(async move {
        while let Some(message) = room_rx.recv().await {
            match message {
                RoomMessage::ReconcileCommittedRange {
                    backend_generation,
                    response_sequence,
                    ack,
                    ..
                } => {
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
    let handle = SyncActor::spawn(
        session.clone(),
        action_tx,
        event_tx,
        room_tx,
        timeline_tx,
        Arc::new(AtomicU64::new(0)),
        koushi_sdk::new_encryption_sync_permit_owner(),
        SlidingSyncDiagnostics::default(),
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
        let mut seen = Vec::new();
        loop {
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

    fn no_account_message(&mut self) {
        assert!(
            self.account_rx.try_recv().is_err(),
            "no credential rejection may be reported"
        );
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
    let rejected_requests = harness.fixture.read(|state| state.unauthorized_sync_responses);
    assert_eq!(harness.fixture.read(|state| state.whoami_calls), 1);
    harness.shutdown().await;
    assert!(rejected_requests <= 2, "one rejected request per connection");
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
        seen.iter()
            .any(|status| matches!(status, SyncLifecycleStatus::Reconnecting { .. })),
        "offline mode projects Reconnecting first: {seen:?}"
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
    harness.no_account_message();
    harness.shutdown().await;
}
