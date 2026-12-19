//! Fast production-runtime SendQueue feedback integration lane.

use std::collections::BTreeSet;
use std::io;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use koushi_core::composer_draft_lifecycle::ComposerDraftScope;
use koushi_core::runtime::{CoreConnection, CoreRuntime};
use koushi_protocol::command::{AccountCommand, CoreCommand, SyncCommand, TimelineCommand};
use koushi_protocol::event::{
    AccountEvent, CoreEvent, SyncEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId,
    TimelineMessageActions, TimelineSendState,
};
use koushi_protocol::ids::{AccountKey, RequestId, TimelineKey};
use koushi_state::{AuthSecret, ComposerDocument, ComposerTarget, SessionState, SubmissionId};
use matrix_sdk::{
    ruma::{event_id, room_id},
    test_utils::mocks::MatrixMockServer,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

const FAST_SEND_QUEUE_SLIDING_SYNC_PATH: &str =
    "/_matrix/client/unstable/org.matrix.simplified_msc3575/sync";

#[derive(Clone)]
struct EchoRequestedLoginDevice;

impl Respond for EchoRequestedLoginDevice {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).expect("login request JSON");
        let device_id = body["device_id"]
            .as_str()
            .expect("fresh login generated device id");
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "synthetic-access-token",
            "device_id": device_id,
            "user_id": "@fast-send-queue:localhost"
        }))
    }
}

struct FastSendQueueSlidingSyncResponder {
    room_id: String,
    request_count: AtomicUsize,
}

impl Respond for FastSendQueueSlidingSyncResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let request_body: Value =
            serde_json::from_slice(&request.body).expect("fast SendQueue sliding-sync request");
        let position = format!(
            "fast-send-queue-pos-{}",
            self.request_count.fetch_add(1, Ordering::AcqRel)
        );
        let room_id = self.room_id.clone();
        let mut rooms = serde_json::Map::new();
        rooms.insert(
            room_id.clone(),
            json!({
                "initial": true,
                "required_state": [{
                    "type": "m.room.member",
                    "state_key": "@fast-send-queue:localhost",
                    "sender": "@fast-send-queue:localhost",
                    "event_id": "$fast-send-queue-member:localhost",
                    "origin_server_ts": 1,
                    "content": { "membership": "join" }
                }]
            }),
        );
        let mut response = json!({
            "pos": position,
            "lists": {
                "all_rooms": {
                    "count": 1,
                    "ops": [{
                        "op": "SYNC",
                        "range": [0, 0],
                        "room_ids": [room_id]
                    }]
                }
            },
            "rooms": rooms,
            "extensions": {}
        });
        if let Some(transaction_id) = request_body.get("txn_id") {
            response["txn_id"] = transaction_id.clone();
        }
        ResponseTemplate::new(200).set_body_json(response)
    }
}

struct FastTcpProxy {
    listen_addr: SocketAddr,
    enabled: Arc<AtomicBool>,
    rejected_connections: Arc<AtomicUsize>,
    running: Arc<AtomicBool>,
    active_streams: Arc<Mutex<Vec<TcpStream>>>,
    response_gate: Arc<FastProxyResponseGate>,
    accept_thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct FastProxyResponseGate {
    state: Mutex<FastProxyResponseGateState>,
    changed: Condvar,
}

#[derive(Default)]
struct FastProxyResponseGateState {
    armed: bool,
    reached: bool,
    released: bool,
    expected_fragment: Vec<u8>,
    preceding_tail: Vec<u8>,
    held_expected_response: bool,
}

impl FastProxyResponseGate {
    fn arm(&self, expected_fragment: &str) {
        assert!(
            !expected_fragment.is_empty(),
            "response gate requires a non-empty expected fragment"
        );
        let mut state = self.state.lock().expect("response gate lock");
        assert!(
            !state.armed && !state.reached,
            "response gate already armed"
        );
        state.armed = true;
        state.released = false;
        state.expected_fragment = expected_fragment.as_bytes().to_vec();
        state.preceding_tail.clear();
        state.held_expected_response = false;
    }

    fn pause_response_if_expected(&self, response: &[u8]) {
        let mut state = self.state.lock().expect("response gate lock");
        if !state.armed {
            return;
        }
        let mut observed = Vec::with_capacity(state.preceding_tail.len() + response.len());
        observed.extend_from_slice(&state.preceding_tail);
        observed.extend_from_slice(response);
        if !observed
            .windows(state.expected_fragment.len())
            .any(|window| window == state.expected_fragment)
        {
            let tail_len = state.expected_fragment.len().saturating_sub(1);
            state.preceding_tail = observed
                .get(observed.len().saturating_sub(tail_len)..)
                .unwrap_or_default()
                .to_vec();
            return;
        }
        state.armed = false;
        state.reached = true;
        state.held_expected_response = true;
        self.changed.notify_all();
        while !state.released {
            state = self.changed.wait(state).expect("response gate wait lock");
        }
        state.reached = false;
        state.expected_fragment.clear();
        state.preceding_tail.clear();
    }

    fn wait_until_reached(&self, timeout: Duration) -> bool {
        let state = self.state.lock().expect("response gate lock");
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |state| !state.reached)
            .expect("response gate timed wait lock");
        state.reached
    }

    fn release(&self) {
        let mut state = self.state.lock().expect("response gate lock");
        state.released = true;
        self.changed.notify_all();
    }

    fn held_expected_response(&self) -> bool {
        self.state
            .lock()
            .expect("response gate lock")
            .held_expected_response
    }
}

#[derive(Default)]
struct FastProxyRegistrationGate {
    state: Mutex<FastProxyRegistrationGateState>,
    changed: Condvar,
}

#[derive(Default)]
struct FastProxyRegistrationGateState {
    reached: bool,
    released: bool,
}

impl FastProxyRegistrationGate {
    fn pause_before_registration(&self) {
        let mut state = self.state.lock().expect("registration gate lock");
        state.reached = true;
        self.changed.notify_all();
        while !state.released {
            state = self
                .changed
                .wait(state)
                .expect("registration gate wait lock");
        }
    }

    fn wait_until_reached(&self, timeout: Duration) -> bool {
        let state = self.state.lock().expect("registration gate lock");
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |state| !state.reached)
            .expect("registration gate timed wait lock");
        state.reached
    }

    fn release(&self) {
        let mut state = self.state.lock().expect("registration gate lock");
        state.released = true;
        self.changed.notify_all();
    }
}

impl FastTcpProxy {
    fn start(target_homeserver: &str) -> Result<Self, String> {
        Self::start_inner(target_homeserver, None)
    }

    fn start_with_registration_gate(
        target_homeserver: &str,
        registration_gate: Arc<FastProxyRegistrationGate>,
    ) -> Result<Self, String> {
        Self::start_inner(target_homeserver, Some(registration_gate))
    }

    fn start_inner(
        target_homeserver: &str,
        registration_gate: Option<Arc<FastProxyRegistrationGate>>,
    ) -> Result<Self, String> {
        let target = parse_http_homeserver_addr(target_homeserver)?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("fast SendQueue proxy bind failed: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("fast SendQueue proxy setup failed: {error}"))?;
        let listen_addr = listener
            .local_addr()
            .map_err(|error| format!("fast SendQueue proxy address failed: {error}"))?;
        let enabled = Arc::new(AtomicBool::new(true));
        let rejected_connections = Arc::new(AtomicUsize::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let active_streams = Arc::new(Mutex::new(Vec::new()));
        let response_gate = Arc::new(FastProxyResponseGate::default());
        let thread_enabled = Arc::clone(&enabled);
        let thread_rejected = Arc::clone(&rejected_connections);
        let thread_running = Arc::clone(&running);
        let thread_streams = Arc::clone(&active_streams);
        let thread_response_gate = Arc::clone(&response_gate);
        let thread_registration_gate = registration_gate.clone();
        let accept_thread = thread::spawn(move || {
            while thread_running.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((client, _)) if !thread_enabled.load(Ordering::SeqCst) => {
                        let _ = client.shutdown(Shutdown::Both);
                        thread_rejected.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok((client, _)) => {
                        let _ = client.set_nonblocking(false);
                        spawn_fast_proxy_pair(
                            client,
                            target,
                            Arc::clone(&thread_streams),
                            Arc::clone(&thread_enabled),
                            Arc::clone(&thread_rejected),
                            thread_registration_gate.clone(),
                            Arc::clone(&thread_response_gate),
                        );
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) if thread_running.load(Ordering::SeqCst) => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            listen_addr,
            enabled,
            rejected_connections,
            running,
            active_streams,
            response_gate,
            accept_thread: Some(accept_thread),
        })
    }

    fn homeserver_url(&self) -> String {
        format!("http://{}", self.listen_addr)
    }

    fn rejected_connection_count(&self) -> usize {
        self.rejected_connections.load(Ordering::SeqCst)
    }

    fn disable(&self) {
        let mut streams = self.active_streams.lock().expect("active streams lock");
        self.enabled.store(false, Ordering::SeqCst);
        shutdown_fast_proxy_streams(&mut streams);
    }

    fn enable(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }

    fn arm_response_containing(&self, expected_fragment: &str) {
        self.response_gate.arm(expected_fragment);
    }

    async fn wait_for_held_response(&self, timeout: Duration) -> bool {
        let gate = Arc::clone(&self.response_gate);
        tokio::task::spawn_blocking(move || gate.wait_until_reached(timeout))
            .await
            .unwrap_or(false)
    }

    fn release_held_response(&self) {
        self.response_gate.release();
    }

    fn held_expected_response(&self) -> bool {
        self.response_gate.held_expected_response()
    }
}

impl Drop for FastTcpProxy {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.response_gate.release();
        self.disable();
        let _ = TcpStream::connect(self.listen_addr);
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
    }
}

fn parse_http_homeserver_addr(homeserver: &str) -> Result<SocketAddr, String> {
    let authority = homeserver
        .strip_prefix("http://")
        .ok_or_else(|| format!("fast SendQueue proxy requires http://, got {homeserver}"))?
        .split('/')
        .next()
        .unwrap_or_default();
    authority
        .to_socket_addrs()
        .map_err(|error| format!("fast SendQueue proxy resolution failed: {error}"))?
        .next()
        .ok_or_else(|| "fast SendQueue proxy resolved no address".to_owned())
}

fn spawn_fast_proxy_pair(
    client: TcpStream,
    target: SocketAddr,
    active_streams: Arc<Mutex<Vec<TcpStream>>>,
    enabled: Arc<AtomicBool>,
    rejected_connections: Arc<AtomicUsize>,
    registration_gate: Option<Arc<FastProxyRegistrationGate>>,
    response_gate: Arc<FastProxyResponseGate>,
) {
    thread::spawn(move || {
        let Ok(upstream) = TcpStream::connect(target) else {
            let _ = client.shutdown(Shutdown::Both);
            return;
        };
        let Ok(client_guard) = client.try_clone() else {
            return;
        };
        let Ok(upstream_guard) = upstream.try_clone() else {
            return;
        };
        if let Some(registration_gate) = registration_gate {
            registration_gate.pause_before_registration();
        }
        let registered = if let Ok(mut streams) = active_streams.lock() {
            if enabled.load(Ordering::SeqCst) {
                streams.push(client_guard);
                streams.push(upstream_guard);
                true
            } else {
                rejected_connections.fetch_add(1, Ordering::SeqCst);
                false
            }
        } else {
            false
        };
        if !registered {
            let _ = client.shutdown(Shutdown::Both);
            let _ = upstream.shutdown(Shutdown::Both);
            return;
        }
        let Ok(mut client_reader) = client.try_clone() else {
            return;
        };
        let Ok(mut upstream_writer) = upstream.try_clone() else {
            return;
        };
        let upload = thread::spawn(move || {
            let _ = io::copy(&mut client_reader, &mut upstream_writer);
            let _ = upstream_writer.shutdown(Shutdown::Write);
        });
        let mut upstream_reader = upstream;
        let mut client_writer = client;
        let mut response = [0_u8; 8 * 1024];
        while let Ok(read) = io::Read::read(&mut upstream_reader, &mut response) {
            if read == 0 {
                break;
            }
            response_gate.pause_response_if_expected(&response[..read]);
            if io::Write::write_all(&mut client_writer, &response[..read]).is_err() {
                break;
            }
        }
        let _ = client_writer.shutdown(Shutdown::Write);
        let _ = upload.join();
    });
}

#[test]
fn fast_proxy_response_gate_ignores_unrelated_responses() {
    let gate = Arc::new(FastProxyResponseGate::default());
    gate.arm("$expected-send:test");
    gate.pause_response_if_expected(b"HTTP/1.1 200 OK\r\n\r\n{\"event_id\":\"$unrelated:test\"}");
    {
        let state = gate.state.lock().expect("response gate lock");
        assert!(state.armed);
        assert!(!state.reached);
        assert!(!state.held_expected_response);
    }

    let thread_gate = Arc::clone(&gate);
    let paused = thread::spawn(move || {
        thread_gate.pause_response_if_expected(
            b"HTTP/1.1 200 OK\r\n\r\n{\"event_id\":\"$expected-send:test\"}",
        );
    });
    assert!(gate.wait_until_reached(Duration::from_secs(1)));
    assert!(gate.held_expected_response());
    gate.release();
    paused.join().expect("expected response gate worker");
}

#[test]
fn fast_proxy_disable_rejects_connection_accepted_before_registration() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").expect("upstream bind");
    let upstream_addr = upstream_listener.local_addr().expect("upstream address");
    let (payload_tx, payload_rx) = std::sync::mpsc::channel();
    let upstream_thread = thread::spawn(move || {
        let (mut upstream, _) = upstream_listener.accept().expect("upstream accept");
        upstream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .expect("upstream read timeout");
        let mut payload = [0_u8; 128];
        let read = io::Read::read(&mut upstream, &mut payload).unwrap_or(0);
        let _ = payload_tx.send(payload[..read].to_vec());
    });

    let registration_gate = Arc::new(FastProxyRegistrationGate::default());
    let proxy = FastTcpProxy::start_with_registration_gate(
        &format!("http://{upstream_addr}"),
        Arc::clone(&registration_gate),
    )
    .expect("proxy start");
    let mut client = TcpStream::connect(proxy.listen_addr).expect("proxy client connect");
    assert!(
        registration_gate.wait_until_reached(Duration::from_secs(1)),
        "accepted connection did not reach the pre-registration gate"
    );

    proxy.disable();
    registration_gate.release();
    let payload = b"GET /must-not-forward HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let _ = io::Write::write_all(&mut client, payload);
    let received = payload_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("upstream payload observation");
    let _ = upstream_thread.join();

    assert!(
        received.is_empty(),
        "connection accepted before disable forwarded payload after late registration"
    );
    assert_eq!(
        proxy.rejected_connection_count(),
        1,
        "late registration rejection must be counted"
    );
}

fn shutdown_fast_proxy_streams(streams: &mut Vec<TcpStream>) {
    for stream in streams.drain(..) {
        let _ = stream.shutdown(Shutdown::Both);
    }
}

async fn wait_for_logged_in(
    conn: &mut CoreConnection,
    request_id: RequestId,
    label: &str,
) -> Result<AccountKey, String> {
    loop {
        match conn
            .recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?
        {
            CoreEvent::Account(AccountEvent::LoggedIn {
                request_id: event_request_id,
                account_key,
            }) if event_request_id == request_id => return Ok(account_key),
            CoreEvent::OperationFailed {
                request_id: event_request_id,
                failure,
            } if event_request_id == request_id => {
                return Err(format!("{label}: login failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn wait_for_session_restored(
    conn: &mut CoreConnection,
    request_id: RequestId,
    expected_account_key: &AccountKey,
    label: &str,
) -> Result<(), String> {
    loop {
        match conn
            .recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?
        {
            CoreEvent::Account(AccountEvent::SessionRestored {
                request_id: event_request_id,
                account_key,
            }) if event_request_id == request_id => {
                if account_key == *expected_account_key {
                    return Ok(());
                }
                return Err(format!("{label}: restored account key mismatch"));
            }
            CoreEvent::OperationFailed {
                request_id: event_request_id,
                failure,
            } if event_request_id == request_id => {
                return Err(format!("{label}: restore failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn wait_for_ready_snapshot(conn: &mut CoreConnection, label: &str) -> Result<(), String> {
    loop {
        if matches!(conn.snapshot().session, SessionState::Ready(_)) {
            return Ok(());
        }
        conn.recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?;
    }
}

async fn wait_for_room_in_room_list(
    conn: &mut CoreConnection,
    expected_room_id: &str,
    label: &str,
) -> Result<(), String> {
    loop {
        if conn
            .snapshot()
            .rooms
            .iter()
            .any(|room| room.room_id == expected_room_id)
        {
            return Ok(());
        }
        conn.recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?;
    }
}

async fn stop_sync_for_qa(conn: &mut CoreConnection, label: &str) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Sync(SyncCommand::Stop { request_id }))
        .await
        .map_err(|error| format!("{label}: submit Sync stop failed: {error}"))?;
    loop {
        match conn
            .recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?
        {
            CoreEvent::Sync(SyncEvent::Stopped {
                request_id: Some(event_request_id),
            }) if event_request_id == request_id => return Ok(()),
            CoreEvent::OperationFailed {
                request_id: event_request_id,
                failure,
            } if event_request_id == request_id => {
                return Err(format!("{label}: stop sync failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn start_sync_and_wait_for_replacement_initial_items(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    first: &SendQueueLocalEcho,
    second: &SendQueueLocalEcho,
    label: &str,
) -> Result<Vec<TimelineItem>, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Sync(SyncCommand::Start { request_id }))
        .await
        .map_err(|error| format!("{label}: submit Sync start failed: {error}"))?;

    let deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    let mut started = false;
    let mut running = false;
    let mut replacement_items = None;
    let mut initial_items_seen = false;
    let mut first_restored = false;
    let mut first_state_restored = false;
    let mut second_restored = false;
    let mut second_state_restored = false;
    loop {
        let event = recv_fast_send_queue_event(conn, deadline, label)
            .await
            .map_err(|error| {
                format!(
                    "{error} started={started} running={running} initial_items_seen={initial_items_seen} \
                     first_restored={first_restored} first_state_restored={first_state_restored} \
                     second_restored={second_restored} \
                     second_state_restored={second_state_restored}"
                )
            })?;
        match event {
            CoreEvent::Sync(SyncEvent::Started {
                request_id: Some(event_request_id),
                ..
            }) if event_request_id == request_id => started = true,
            CoreEvent::Sync(SyncEvent::Running) => running = true,
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: event_key,
                items,
                ..
            }) if event_key == *key => {
                initial_items_seen = true;
                let first_item = items.iter().find(|item| {
                    timeline_item_transaction_id(item) == Some(first.sdk_transaction_id.as_str())
                });
                let second_item = items.iter().find(|item| {
                    timeline_item_transaction_id(item) == Some(second.sdk_transaction_id.as_str())
                });
                first_restored = first_item.is_some();
                first_state_restored =
                    first_item.is_some_and(|item| item.send_state.as_ref().is_some());
                second_restored = second_item.is_some();
                second_state_restored =
                    second_item.is_some_and(|item| item.send_state.as_ref().is_some());
                if first_state_restored && second_state_restored {
                    replacement_items = Some(items);
                }
            }
            CoreEvent::OperationFailed {
                request_id: event_request_id,
                failure,
            } if event_request_id == request_id => {
                return Err(format!("{label}: Sync start failed: {failure:?}"));
            }
            _ => {}
        }
        if started
            && running
            && let Some(items) = replacement_items
        {
            return Ok(items);
        }
    }
}

async fn wait_for_initial_items(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    request_id: RequestId,
    label: &str,
) -> Result<Vec<TimelineItem>, String> {
    loop {
        match conn
            .recv_event()
            .await
            .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))?
        {
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                cause_request_id: Some(event_cause_request_id),
                key: event_key,
                items,
                ..
            }) if event_key == *key && event_cause_request_id == request_id => return Ok(items),
            CoreEvent::OperationFailed {
                request_id: event_request_id,
                failure,
            } if event_request_id == request_id => {
                return Err(format!("{label}: subscribe failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

fn timeline_item_body_matches(item: &TimelineItem, expected_body: &str) -> bool {
    item.body
        .as_ref()
        .is_some_and(|body| body.contains(expected_body))
}

fn timeline_item_transaction_id(item: &TimelineItem) -> Option<&str> {
    match &item.id {
        TimelineItemId::Transaction { transaction_id } => Some(transaction_id),
        TimelineItemId::Event { .. } | TimelineItemId::Synthetic { .. } => None,
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct SendFlowOutcome {
    sdk_transaction_id: Option<String>,
    send_transaction_id: String,
    event_id: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct SendQueueLocalEcho {
    request_id: RequestId,
    client_transaction_id: String,
    sdk_transaction_id: String,
}

// No Debug: expected message text and transaction identities are private.
struct SendFlowWaiter {
    request_id: RequestId,
    key: TimelineKey,
    expected_client_txn_id: String,
    expected_body: String,
    sdk_transaction_id: Option<String>,
    local_echo_send_state: Option<TimelineSendState>,
    /// Event ids of Sent rows with the expected body observed on the timeline.
    /// When the manager's pending projection refresh is deferred past the
    /// terminal, Core publishes the fallback row directly under the terminal
    /// event id instead of a Transaction id (`apply_terminal` in
    /// `outbound_send.rs`).
    sent_event_ids: BTreeSet<String>,
    send_transaction_id: Option<String>,
    event_id: Option<String>,
}

impl SendFlowWaiter {
    fn new(
        request_id: RequestId,
        key: TimelineKey,
        expected_client_txn_id: impl Into<String>,
        expected_body: impl Into<String>,
    ) -> Self {
        Self {
            request_id,
            key,
            expected_client_txn_id: expected_client_txn_id.into(),
            expected_body: expected_body.into(),
            sdk_transaction_id: None,
            local_echo_send_state: None,
            sent_event_ids: BTreeSet::new(),
            send_transaction_id: None,
            event_id: None,
        }
    }

    fn observe(&mut self, event: CoreEvent) -> Result<(), String> {
        match event {
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                key: ref ev_key,
                diffs,
                ..
            }) if ev_key == &self.key => {
                for diff in &diffs {
                    let items = match diff {
                        TimelineDiff::PushBack { item }
                        | TimelineDiff::PushFront { item }
                        | TimelineDiff::Insert { item, .. }
                        | TimelineDiff::Set { item, .. } => std::slice::from_ref(item),
                        TimelineDiff::Reset { items } => items.as_slice(),
                        _ => continue,
                    };
                    self.observe_local_echo(items);
                }
            }
            CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: ref ev_key,
                items,
                ..
            }) if ev_key == &self.key => self.observe_local_echo(&items),
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id: ev_id,
                key: ref ev_key,
                transaction_id,
                event_id,
            }) if ev_id == self.request_id && ev_key == &self.key => {
                if transaction_id != self.expected_client_txn_id {
                    return Err("send completed transaction mismatch".to_owned());
                }
                self.send_transaction_id = Some(transaction_id);
                self.event_id = Some(event_id);
            }
            CoreEvent::OperationFailed {
                request_id: ev_id,
                failure,
            } if ev_id == self.request_id => {
                return Err(format!("send flow failed: {failure:?}"));
            }
            _ => {}
        }
        if matches!(
            self.local_echo_send_state,
            Some(TimelineSendState::NotSent { .. })
        ) && self.send_transaction_id.is_none()
        {
            return Err(format!("send flow failed: {}", self.status_summary()));
        }
        Ok(())
    }

    fn observe_local_echo(&mut self, items: &[TimelineItem]) {
        for item in items {
            if timeline_item_body_matches(item, &self.expected_body) {
                if let Some(state) = item.send_state.as_ref() {
                    self.local_echo_send_state = Some(state.clone());
                    if matches!(state, TimelineSendState::Sent)
                        && item.body.as_deref() == Some(self.expected_body.as_str())
                        && let TimelineItemId::Event { event_id } = &item.id
                    {
                        self.sent_event_ids.insert(event_id.clone());
                    }
                }
                if let TimelineItemId::Transaction { transaction_id } = &item.id {
                    if self.sdk_transaction_id.is_none() {
                        self.sdk_transaction_id = Some(transaction_id.clone());
                    }
                    break;
                }
            }
        }
    }

    fn sent_event_row_matches_completion(&self) -> bool {
        self.event_id
            .as_ref()
            .is_some_and(|event_id| self.sent_event_ids.contains(event_id))
    }

    fn completion_path_label(&self) -> &'static str {
        if self.sdk_transaction_id.is_some() {
            "local_echo"
        } else if self.sent_event_row_matches_completion() {
            "sent_event_row"
        } else {
            "none"
        }
    }

    fn is_complete(&self) -> bool {
        self.send_transaction_id.is_some()
            && self.event_id.is_some()
            && (self.sdk_transaction_id.is_some() || self.sent_event_row_matches_completion())
    }

    fn status_summary(&self) -> String {
        format!(
            "local_echo={} local_echo_send_state={} sent_event_row={} path={} send_completed={} event_id={}",
            self.sdk_transaction_id.is_some(),
            self.local_echo_send_state
                .as_ref()
                .map(timeline_send_state_label)
                .unwrap_or("missing"),
            self.sent_event_row_matches_completion(),
            self.completion_path_label(),
            self.send_transaction_id.is_some(),
            self.event_id.is_some()
        )
    }

    fn finish(self) -> Result<SendFlowOutcome, String> {
        Ok(SendFlowOutcome {
            sdk_transaction_id: self.sdk_transaction_id,
            send_transaction_id: self
                .send_transaction_id
                .ok_or_else(|| "send flow: missing SendCompleted".to_owned())?,
            event_id: self
                .event_id
                .ok_or_else(|| "send flow: missing SendCompleted event id".to_owned())?,
        })
    }
}

fn timeline_send_state_label(state: &TimelineSendState) -> &'static str {
    match state {
        TimelineSendState::Sending => "Sending",
        TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
        } => "NotSent(recoverable)",
        TimelineSendState::NotSent {
            reason: koushi_protocol::event::TimelineSendFailureReason::Unrecoverable,
        } => "NotSent(unrecoverable)",
        TimelineSendState::Cancelled => "Cancelled",
        TimelineSendState::Sent => "Sent",
    }
}

async fn retry_send_queue_item(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    sdk_transaction_id: &str,
    label: &str,
) -> Result<RequestId, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::RetrySend {
        request_id,
        key: key.clone(),
        transaction_id: sdk_transaction_id.to_owned(),
    }))
    .await
    .map_err(|error| format!("{label}: submit RetrySend failed: {error}"))?;
    Ok(request_id)
}

async fn cancel_send_queue_item(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    sdk_transaction_id: &str,
    label: &str,
) -> Result<RequestId, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::CancelSend {
        request_id,
        key: key.clone(),
        transaction_id: sdk_transaction_id.to_owned(),
    }))
    .await
    .map_err(|error| format!("{label}: submit CancelSend failed: {error}"))?;
    Ok(request_id)
}

fn projection_timeline_item(event_id: &str, is_redacted: bool) -> TimelineItem {
    TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: event_id.to_owned(),
        },
        sender: Some("@projection:example.invalid".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: (!is_redacted).then(|| "projection body".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: None,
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
        is_redacted,
        is_hidden: false,
        can_redact: false,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    }
}

const FAST_SEND_QUEUE_PHASE_TIMEOUT: Duration = Duration::from_secs(5);
// Deadlock backstop for the whole lane, not a performance budget: every
// lifecycle phase owns a FAST_SEND_QUEUE_PHASE_TIMEOUT deadline and fails with
// its own label, so a healthy run never approaches this bound.
const FAST_SEND_QUEUE_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);

fn fast_send_queue_rejected_connection_delta(baseline: usize, observed: usize) -> usize {
    observed.saturating_sub(baseline)
}

#[test]
fn fast_send_queue_offline_diagnostic_accepts_no_new_proxy_connection() {
    assert_eq!(
        fast_send_queue_rejected_connection_delta(4, 4),
        0,
        "a blocked reused connection may fail without a new proxy accept"
    );
}

#[test]
fn fast_send_queue_offline_diagnostic_does_not_treat_connections_as_retry_attempts() {
    assert_eq!(
        fast_send_queue_rejected_connection_delta(4, 5),
        1,
        "a reused keep-alive connection may fail without creating a rejected proxy connection"
    );
}

async fn fast_send_queue_phase<T>(
    label: &str,
    future: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::time::timeout(FAST_SEND_QUEUE_PHASE_TIMEOUT, future)
        .await
        .map_err(|_| format!("{label}: timed out"))
}

/// #1737: sending is admitted only once the session's Secure Backup gate is.
async fn open_fast_send_queue_admission(
    runtime: &CoreRuntime,
    conn: &mut CoreConnection,
    mut subscribed_projection: Option<(&mut Vec<TimelineItem>, &TimelineKey, &str)>,
) -> Result<(), String> {
    if !runtime
        .project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready)
        .await
    {
        return Err("fast_send_queue secure backup projection rejected".to_owned());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if conn.snapshot().conversation_access().send_admitted {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("fast_send_queue send admission timed out".to_owned());
        }
        match tokio::time::timeout(Duration::from_millis(10), conn.recv_event()).await {
            Ok(Ok(event)) => {
                if let Some((projection, key, label)) = subscribed_projection.as_mut() {
                    apply_fast_send_queue_event(projection, key, &event, label)?;
                }
            }
            Ok(Err(lag)) => {
                return Err(format!(
                    "fast_send_queue send admission: event stream lagged (skipped={})",
                    lag.skipped
                ));
            }
            Err(_) => {}
        }
    }
}

async fn configure_fast_send_queue_trust(runtime: &CoreRuntime) -> Result<(), String> {
    let configured = runtime
        .configure_trust_observation_for_testing(koushi_sdk::CurrentDeviceTrustObservation {
            current: koushi_state::CurrentDeviceTrustState::Verified,
            updates: Box::pin(futures_util::stream::pending()),
        })
        .await;
    if configured {
        Ok(())
    } else {
        Err("fast_send_queue trust observation actor unavailable".to_owned())
    }
}

fn apply_fast_send_queue_diffs(
    items: &mut Vec<TimelineItem>,
    diffs: &[TimelineDiff],
    label: &str,
) -> Result<(), String> {
    for diff in diffs {
        match diff {
            TimelineDiff::PushFront { item } => items.insert(0, item.clone()),
            TimelineDiff::PushBack { item } => items.push(item.clone()),
            TimelineDiff::Insert { index, item } if *index <= items.len() => {
                items.insert(*index, item.clone());
            }
            TimelineDiff::Set { index, item } if *index < items.len() => {
                items[*index] = item.clone();
            }
            TimelineDiff::Remove { index } if *index < items.len() => {
                items.remove(*index);
            }
            TimelineDiff::Truncate { length } => items.truncate(*length),
            TimelineDiff::Clear => items.clear(),
            TimelineDiff::Reset { items: reset } => items.clone_from(reset),
            TimelineDiff::Insert { index, .. }
            | TimelineDiff::Set { index, .. }
            | TimelineDiff::Remove { index } => {
                return Err(format!(
                    "{label}: display diff index {index} outside projection length {}",
                    items.len()
                ));
            }
        }
    }
    Ok(())
}

fn apply_fast_send_queue_event(
    items: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    event: &CoreEvent,
    label: &str,
) -> Result<(), String> {
    if let CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
        key: event_key,
        diffs,
        ..
    }) = event
        && event_key == key
    {
        apply_fast_send_queue_diffs(items, diffs, label)?;
    }
    Ok(())
}

async fn recv_fast_send_queue_event(
    conn: &mut CoreConnection,
    deadline: tokio::time::Instant,
    label: &str,
) -> Result<CoreEvent, String> {
    tokio::time::timeout_at(deadline, conn.recv_event())
        .await
        .map_err(|_| format!("{label}: timed out waiting for CoreEvent"))?
        .map_err(|lag| format!("{label}: event stream lagged (skipped={})", lag.skipped))
}

async fn wait_for_fast_send_queue_pending_removal(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    expected_body: &str,
    label: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    loop {
        let (events, transactions) = fast_send_queue_projection_counts(projection, expected_body);
        if events > 1 || transactions > 1 {
            return Err(format!(
                "{label}: duplicate send projection events={events} transactions={transactions}"
            ));
        }
        if transactions == 0 {
            return Ok(());
        }
        let event = recv_fast_send_queue_event(conn, deadline, label).await?;
        apply_fast_send_queue_event(projection, key, &event, label)?;
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "pre-existing internal signature; grouping its inputs is a separate refactor"
)]
async fn wait_for_fast_send_queue_authoritative_completion(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    send_request_id: RequestId,
    mut retry_request_id: Option<RequestId>,
    sdk_transaction_id: &str,
    expected_transaction_id: &str,
    expected_body: &str,
    expected_event_id: &str,
    label: &str,
) -> Result<String, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(event_id) = fast_send_queue_authoritative_projection(
            projection,
            expected_body,
            expected_event_id,
            label,
        )? {
            return Ok(event_id);
        }
        if retry_request_id.is_none()
            && projection.iter().any(|item| {
                timeline_item_transaction_id(item) == Some(sdk_transaction_id)
                    && matches!(
                        item.send_state,
                        Some(TimelineSendState::NotSent {
                            reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
                        })
                    )
            })
        {
            retry_request_id = Some(
                fast_send_queue_phase(
                    "fast_send_queue restored retry command",
                    retry_send_queue_item(conn, key, sdk_transaction_id, label),
                )
                .await??,
            );
        }

        let event = recv_fast_send_queue_event(conn, deadline, label).await?;
        apply_fast_send_queue_event(projection, key, &event, label)?;

        match event {
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                key: ref event_key,
                transaction_id,
                event_id,
            }) if request_id == send_request_id && event_key == key => {
                if transaction_id != expected_transaction_id {
                    return Err(format!(
                        "{label}: completion transaction mismatch: {transaction_id}"
                    ));
                }
                if event_id != expected_event_id {
                    return Err(format!("{label}: completion event mismatch: {event_id}"));
                }
            }
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == send_request_id || retry_request_id == Some(request_id) => {
                return Err(format!("{label}: operation failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn wait_for_fast_send_queue_flow_completion(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    request_id: RequestId,
    key: &TimelineKey,
    client_transaction_id: &str,
    expected_body: &str,
    label: &str,
) -> Result<SendFlowOutcome, String> {
    let mut waiter = SendFlowWaiter::new(
        request_id,
        key.clone(),
        client_transaction_id,
        expected_body,
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = recv_fast_send_queue_event(conn, deadline, label)
            .await
            .map_err(|error| format!("{error} ({})", waiter.status_summary()))?;
        apply_fast_send_queue_event(projection, key, &event, label)?;
        waiter.observe(event)?;
        if waiter.is_complete() {
            return waiter.finish();
        }
    }
}

async fn send_fast_send_queue_text_expect_local_echo(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    client_transaction_id: &str,
    body: &str,
    label: &str,
) -> Result<SendQueueLocalEcho, String> {
    let request_id = conn.next_request_id();
    fast_send_queue_phase(
        label,
        conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
            request_id,
            key: key.clone(),
            transaction_id: client_transaction_id.to_owned(),
            document: koushi_state::ComposerDocument::from_plain_text(body.to_owned()),
        })),
    )
    .await
    .map_err(|error| format!("{label}: submit SendText timed out: {error}"))?
    .map_err(|error| format!("{label}: submit SendText failed: {error}"))?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = recv_fast_send_queue_event(conn, deadline, label).await?;
        apply_fast_send_queue_event(projection, key, &event, label)?;
        if let CoreEvent::OperationFailed {
            request_id: event_request_id,
            failure,
        } = &event
            && *event_request_id == request_id
        {
            return Err(format!(
                "{label}: send failed before local echo: {failure:?}"
            ));
        }
        if let Some(sdk_transaction_id) = projection.iter().find_map(|item| {
            if !timeline_item_body_matches(item, body) {
                return None;
            }
            let transaction_id = timeline_item_transaction_id(item)?;
            (transaction_id != client_transaction_id).then(|| transaction_id.to_owned())
        }) {
            return Ok(SendQueueLocalEcho {
                request_id,
                client_transaction_id: client_transaction_id.to_owned(),
                sdk_transaction_id,
            });
        }
    }
}

async fn wait_for_fast_send_queue_not_sent(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    send: &SendQueueLocalEcho,
    label: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    loop {
        if let Some(item) = projection.iter().find(|item| {
            timeline_item_transaction_id(item) == Some(send.sdk_transaction_id.as_str())
        }) {
            match item.send_state {
                Some(TimelineSendState::NotSent {
                    reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
                }) => return Ok(()),
                Some(TimelineSendState::NotSent {
                    reason: koushi_protocol::event::TimelineSendFailureReason::Unrecoverable,
                }) => {
                    return Err(format!(
                        "{label}: expected recoverable transport failure, got unrecoverable NotSent"
                    ));
                }
                _ => {}
            }
        }
        let event = match recv_fast_send_queue_event(conn, deadline, label).await {
            Ok(event) => event,
            Err(error) => {
                let send_stages = koushi_diagnostics::snapshot()
                    .records
                    .iter()
                    .filter(|record| record.event.source == "core.send")
                    .rev()
                    .take(24)
                    .map(|record| {
                        let correlation = record.event.fields.iter().find_map(|field| {
                            if let koushi_diagnostics::DiagnosticValue::Correlation(value) =
                                field.value
                            {
                                Some(value)
                            } else {
                                None
                            }
                        });
                        format!("corr={correlation:?}:{}", record.event.stage)
                    })
                    .collect::<Vec<_>>();
                return Err(format!("{error}; send_stages={send_stages:?}"));
            }
        };
        apply_fast_send_queue_event(projection, key, &event, label)?;
        if let CoreEvent::OperationFailed {
            request_id,
            failure,
        } = event
            && request_id == send.request_id
        {
            return Err(format!("{label}: operation failed: {failure:?}"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_fast_send_queue_text_expect_recoverable_transport_failure(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    client_transaction_id: &str,
    body: &str,
    label: &str,
    attempt_phase: &str,
    proxy: &FastTcpProxy,
) -> Result<SendQueueLocalEcho, String> {
    let baseline = proxy.rejected_connection_count();
    let send = send_fast_send_queue_text_expect_local_echo(
        conn,
        projection,
        key,
        client_transaction_id,
        body,
        label,
    )
    .await?;
    wait_for_fast_send_queue_not_sent(conn, projection, key, &send, label).await?;
    // The disabled proxy plus Rust-owned recoverable NotSent state is the causal proof.
    // A request can fail on a reused connection without producing a new TCP accept, so
    // this delta is private-safe diagnostic context only.
    let rejected_connections =
        fast_send_queue_rejected_connection_delta(baseline, proxy.rejected_connection_count());
    eprintln!("fast_send_queue phase={attempt_phase} rejected_connections={rejected_connections}");
    Ok(send)
}

async fn wait_for_fast_send_queue_completions_in_order(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    retry_request_id: RequestId,
    first: &SendQueueLocalEcho,
    second: &SendQueueLocalEcho,
    label: &str,
) -> Result<(), String> {
    let mut first_completion_count = 0;
    let mut second_completion_count = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let event = recv_fast_send_queue_event(conn, deadline, label)
            .await
            .map_err(|error| {
                format!(
                    "{error} first_completion_count={first_completion_count} \
                     second_completion_count={second_completion_count}"
                )
            })?;
        apply_fast_send_queue_event(projection, key, &event, label)?;
        match event {
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                key: ref event_key,
                transaction_id,
                ..
            }) if request_id == first.request_id && event_key == key => {
                if transaction_id != first.client_transaction_id {
                    return Err(format!(
                        "{label}: first completion transaction mismatch: {transaction_id}"
                    ));
                }
                first_completion_count += 1;
                if first_completion_count != 1 {
                    return Err(format!(
                        "{label}: first completion was emitted more than once"
                    ));
                }
            }
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                key: ref event_key,
                transaction_id,
                ..
            }) if request_id == second.request_id && event_key == key => {
                if first_completion_count != 1 {
                    return Err(format!(
                        "{label}: later queued send completed before the failed predecessor"
                    ));
                }
                if transaction_id != second.client_transaction_id {
                    return Err(format!(
                        "{label}: second completion transaction mismatch: {transaction_id}"
                    ));
                }
                second_completion_count += 1;
                if second_completion_count != 1 {
                    return Err(format!(
                        "{label}: second completion was emitted more than once"
                    ));
                }
                return Ok(());
            }
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id,
                key: ref event_key,
                ..
            }) if request_id == retry_request_id && event_key == key => {
                return Err(format!(
                    "{label}: retry request id must not own SendCompleted"
                ));
            }
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == retry_request_id
                || request_id == first.request_id
                || request_id == second.request_id =>
            {
                return Err(format!("{label}: operation failed: {failure:?}"));
            }
            _ => {}
        }
    }
}

async fn wait_for_fast_send_queue_cancelled_or_removed(
    conn: &mut CoreConnection,
    projection: &mut Vec<TimelineItem>,
    key: &TimelineKey,
    cancel_request_id: RequestId,
    sdk_transaction_id: &str,
    label: &str,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if projection
            .iter()
            .all(|item| timeline_item_transaction_id(item) != Some(sdk_transaction_id))
        {
            return Ok(());
        }
        let event = recv_fast_send_queue_event(conn, deadline, label).await?;
        apply_fast_send_queue_event(projection, key, &event, label)?;
        if let CoreEvent::OperationFailed {
            request_id,
            failure,
        } = event
            && request_id == cancel_request_id
        {
            return Err(format!("{label}: cancel failed: {failure:?}"));
        }
    }
}

fn fast_send_queue_authoritative_projection(
    items: &[TimelineItem],
    expected_body: &str,
    expected_event_id: &str,
    label: &str,
) -> Result<Option<String>, String> {
    let mut event_ids = Vec::new();
    let mut transactions = 0;
    for item in items
        .iter()
        .filter(|item| timeline_item_body_matches(item, expected_body))
    {
        match &item.id {
            TimelineItemId::Event { event_id } => event_ids.push(event_id.as_str()),
            TimelineItemId::Transaction { .. } => transactions += 1,
            TimelineItemId::Synthetic { .. } => {}
        }
    }

    if event_ids.len() > 1 || transactions > 1 {
        return Err(format!(
            "{label}: duplicate send projection events={} transactions={transactions}",
            event_ids.len()
        ));
    }
    if let Some(event_id) = event_ids.first()
        && *event_id != expected_event_id
    {
        return Err(format!("{label}: authoritative event mismatch: {event_id}"));
    }
    if event_ids.len() == 1 && transactions == 0 {
        return Ok(Some(expected_event_id.to_owned()));
    }
    Ok(None)
}

fn fast_send_queue_projection_counts(
    items: &[TimelineItem],
    expected_body: &str,
) -> (usize, usize) {
    items
        .iter()
        .filter(|item| timeline_item_body_matches(item, expected_body))
        .fold((0, 0), |(events, transactions), item| match item.id {
            TimelineItemId::Event { .. } => (events + 1, transactions),
            TimelineItemId::Transaction { .. } => (events, transactions + 1),
            TimelineItemId::Synthetic { .. } => (events, transactions),
        })
}

fn validate_fast_send_queue_projection_counts(
    items: &[TimelineItem],
    expected_body: &str,
    expected_counts: (usize, usize),
    phase: &str,
) -> Result<(), String> {
    let actual = fast_send_queue_projection_counts(items, expected_body);
    if actual == expected_counts {
        Ok(())
    } else {
        Err(format!(
            "{phase}: projection counts mismatch: actual={actual:?} expected={expected_counts:?}"
        ))
    }
}

fn assert_fast_send_queue_success_projection(
    items: &[TimelineItem],
    expected_body: &str,
    phase: &str,
) {
    validate_fast_send_queue_projection_counts(items, expected_body, (1, 0), phase)
        .expect("success projection must contain one Event and no Transaction row");
}

fn assert_fast_send_queue_cancel_projection(
    items: &[TimelineItem],
    expected_body: &str,
    phase: &str,
) {
    validate_fast_send_queue_projection_counts(items, expected_body, (0, 0), phase)
        .expect("cancelled projection must contain neither an Event nor a Transaction row");
}

#[test]
fn fast_send_queue_cancel_projection_rejects_event_rows() {
    let mut event = projection_timeline_item("$cancelled:localhost", false);
    event.body = Some("fast cancel body".to_owned());
    let projection = vec![event];

    let rejected = validate_fast_send_queue_projection_counts(
        &projection,
        "fast cancel body",
        (0, 0),
        "fast_send_queue cancel regression",
    );
    assert!(
        rejected.is_err(),
        "cancel assertion must reject a surviving Event row"
    );
}

#[test]
fn fast_send_queue_authoritative_projection_requires_one_exact_event_and_no_transaction() {
    let body = "fast authoritative body";
    let expected_event_id = "$fast-authoritative:localhost";
    let mut transaction = projection_timeline_item("$placeholder:localhost", false);
    transaction.id = TimelineItemId::Transaction {
        transaction_id: "fast-authoritative-transaction".to_owned(),
    };
    transaction.body = Some(body.to_owned());
    let mut event = projection_timeline_item(expected_event_id, false);
    event.body = Some(body.to_owned());

    assert_eq!(
        fast_send_queue_authoritative_projection(
            &[],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .expect("empty projection is still waiting"),
        None
    );
    assert_eq!(
        fast_send_queue_authoritative_projection(
            &[transaction.clone()],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .expect("transaction-only projection is still waiting"),
        None
    );
    assert_eq!(
        fast_send_queue_authoritative_projection(
            &[event.clone(), transaction],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .expect("mixed projection is still waiting for transaction removal"),
        None
    );
    assert_eq!(
        fast_send_queue_authoritative_projection(
            &[event.clone()],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .expect("exact event projection"),
        Some(expected_event_id.to_owned())
    );

    let mut wrong = event.clone();
    wrong.id = TimelineItemId::Event {
        event_id: "$fast-wrong:localhost".to_owned(),
    };
    assert!(
        fast_send_queue_authoritative_projection(
            &[wrong],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .is_err(),
        "wrong Event rows must be rejected"
    );
    assert!(
        fast_send_queue_authoritative_projection(
            &[event.clone(), event],
            body,
            expected_event_id,
            "fast_send_queue contract"
        )
        .is_err(),
        "duplicate Event rows must be rejected"
    );
}

fn send_flow_waiter_test_key() -> TimelineKey {
    TimelineKey::room(AccountKey("fixture".into()), "!room:example.invalid")
}

fn send_flow_waiter_test_request() -> RequestId {
    RequestId {
        connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
        sequence: 1,
    }
}

fn send_flow_waiter_test_item(
    event_id: &str,
    body: &str,
    send_state: TimelineSendState,
) -> TimelineItem {
    let mut item = projection_timeline_item(event_id, false);
    item.body = Some(body.to_owned());
    item.send_state = Some(send_state);
    item
}

#[test]
fn send_flow_waiter_accepts_pending_settled_sent_event_row_without_local_echo() {
    let key = send_flow_waiter_test_key();
    let request_id = send_flow_waiter_test_request();
    let mut waiter = SendFlowWaiter::new(request_id, key.clone(), "client-txn", "Synthetic send");
    let mut pending = send_flow_waiter_test_item(
        "$sent:example.invalid",
        "Synthetic send",
        TimelineSendState::Sending,
    );
    waiter
        .observe(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
            key: key.clone(),
            generation: koushi_protocol::ids::TimelineGeneration(1),
            batch_id: koushi_protocol::ids::TimelineBatchId(1),
            diffs: vec![TimelineDiff::PushBack {
                item: pending.clone(),
            }],
        }))
        .unwrap();
    assert!(!waiter.is_complete());
    pending.send_state = Some(TimelineSendState::Sent);
    waiter
        .observe(CoreEvent::Timeline(TimelineEvent::SendCompleted {
            request_id,
            key: key.clone(),
            transaction_id: "client-txn".into(),
            event_id: "$sent:example.invalid".into(),
        }))
        .unwrap();
    assert!(!waiter.is_complete());
    waiter
        .observe(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
            key,
            generation: koushi_protocol::ids::TimelineGeneration(1),
            batch_id: koushi_protocol::ids::TimelineBatchId(2),
            diffs: vec![TimelineDiff::Set {
                index: 0,
                item: pending,
            }],
        }))
        .unwrap();
    assert!(waiter.is_complete());
    assert!(waiter.status_summary().contains("path=sent_event_row"));
    let outcome = waiter.finish().unwrap();
    assert_eq!(outcome.sdk_transaction_id, None);
    assert_eq!(outcome.event_id, "$sent:example.invalid");
}

#[test]
fn send_flow_waiter_rejects_same_event_id_with_a_different_body() {
    let key = send_flow_waiter_test_key();
    let request_id = send_flow_waiter_test_request();
    let mut waiter = SendFlowWaiter::new(request_id, key.clone(), "client-txn", "Synthetic send");
    let other = send_flow_waiter_test_item(
        "$sent:example.invalid",
        "Synthetic send plus extra text",
        TimelineSendState::Sent,
    );
    waiter
        .observe(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
            key: key.clone(),
            generation: koushi_protocol::ids::TimelineGeneration(1),
            batch_id: koushi_protocol::ids::TimelineBatchId(1),
            diffs: vec![TimelineDiff::PushBack { item: other }],
        }))
        .unwrap();
    waiter
        .observe(CoreEvent::Timeline(TimelineEvent::SendCompleted {
            request_id,
            key,
            transaction_id: "client-txn".into(),
            event_id: "$sent:example.invalid".into(),
        }))
        .unwrap();
    assert!(!waiter.is_complete());
    assert!(waiter.status_summary().contains("sent_event_row=false"));
}

async fn run_fast_send_queue_feedback() {
    let server = MatrixMockServer::new().await;
    let proxy = FastTcpProxy::start(&server.uri()).expect("fast_send_queue proxy start");
    let room_id = room_id!("!fast-send-queue:localhost");
    let data_dir = tempfile::tempdir().expect("fast_send_queue data directory");
    let credential_dir = tempfile::tempdir().expect("fast_send_queue credential directory");

    server
        .mock_versions()
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(EchoRequestedLoginDevice)
        .expect(1)
        .mount(server.server())
        .await;
    server
        .mock_room_state_encryption()
        .ignore_access_token()
        .plain()
        .mount()
        .await;
    Mock::given(method("POST"))
        .and(path(FAST_SEND_QUEUE_SLIDING_SYNC_PATH))
        .respond_with(FastSendQueueSlidingSyncResponder {
            room_id: room_id.to_string(),
            request_count: AtomicUsize::new(0),
        })
        .mount(server.server())
        .await;

    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    fast_send_queue_phase(
        "fast_send_queue initial trust configure",
        configure_fast_send_queue_trust(&runtime),
    )
    .await
    .expect("fast_send_queue initial trust phase")
    .expect("fast_send_queue initial trust admission");
    let mut conn = runtime.attach();
    let login_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue login command",
        conn.command(CoreCommand::Account(AccountCommand::LoginPassword {
            request_id: login_id,
            request: koushi_state::LoginRequest {
                homeserver: proxy.homeserver_url(),
                username: "fast-send-queue".to_owned(),
                password: AuthSecret::new("fast-send-queue-password"),
                device_display_name: Some("Fast Send Queue QA".to_owned()),
            },
            platform: koushi_state::DisplayPlatform::Linux,
        })),
    )
    .await
    .expect("fast_send_queue login command phase")
    .expect("fast_send_queue submit login");
    let account_key = fast_send_queue_phase(
        "fast_send_queue LoggedIn event",
        wait_for_logged_in(&mut conn, login_id, "fast_send_queue login"),
    )
    .await
    .expect("fast_send_queue LoggedIn phase")
    .expect("fast_send_queue login event");
    fast_send_queue_phase(
        "fast_send_queue ready snapshot",
        wait_for_ready_snapshot(&mut conn, "fast_send_queue ready"),
    )
    .await
    .expect("fast_send_queue ready phase")
    .expect("fast_send_queue ready projection");
    // #1737: sending is admitted only through the Secure Backup gate. This fast
    // fixture models no backup endpoints or recovery material, so it projects an
    // established verdict once through the AccountActor's own admission path and
    // pins it for the rest of the fixture.
    fast_send_queue_phase(
        "fast_send_queue send admission",
        open_fast_send_queue_admission(&runtime, &mut conn, None),
    )
    .await
    .expect("fast_send_queue send admission phase")
    .expect("fast_send_queue send admission");
    fast_send_queue_phase(
        "fast_send_queue room-list snapshot",
        wait_for_room_in_room_list(&mut conn, room_id.as_str(), "fast_send_queue room list"),
    )
    .await
    .expect("fast_send_queue room-list phase")
    .expect("fast_send_queue room list projection");
    fast_send_queue_phase(
        "fast_send_queue initial stop sync",
        stop_sync_for_qa(&mut conn, "fast_send_queue stop background sync"),
    )
    .await
    .expect("fast_send_queue initial stop-sync phase")
    .expect("fast_send_queue background sync stopped");

    let key = TimelineKey::room(account_key.clone(), room_id.to_string());
    let subscribe_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue initial subscribe command",
        conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id: subscribe_id,
            key: key.clone(),
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        })),
    )
    .await
    .expect("fast_send_queue initial subscribe command phase")
    .expect("fast_send_queue submit subscribe");
    let mut projection = fast_send_queue_phase(
        "fast_send_queue initial subscribe replay",
        wait_for_initial_items(
            &mut conn,
            &key,
            subscribe_id,
            "fast_send_queue initial subscribe",
        ),
    )
    .await
    .expect("fast_send_queue initial subscribe replay phase")
    .expect("fast_send_queue initial projection");
    assert!(
        projection.is_empty(),
        "fast_send_queue starts with an empty timeline"
    );

    let initial_send_guard = tokio::time::timeout(
        Duration::from_secs(5),
        server
            .mock_room_send()
            .body_matches_partial_json(serde_json::json!({ "body": "fast initial body" }))
            .ok(event_id!("$fast-initial:localhost"))
            .mock_once()
            .mount_as_scoped(),
    )
    .await;
    let initial_send_guard =
        initial_send_guard.expect("fast_send_queue initial guard mount timed out");
    let initial_request_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue initial send command",
        conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
            request_id: initial_request_id,
            key: key.clone(),
            transaction_id: "fast-initial-client".to_owned(),
            document: koushi_state::ComposerDocument::from_plain_text(
                "fast initial body".to_owned(),
            ),
        })),
    )
    .await
    .expect("fast_send_queue initial send command phase")
    .expect("fast_send_queue submit initial send");
    let initial_outcome = wait_for_fast_send_queue_flow_completion(
        &mut conn,
        &mut projection,
        initial_request_id,
        &key,
        "fast-initial-client",
        "fast initial body",
        "fast_send_queue initial completion",
    )
    .await
    .expect("fast_send_queue initial local echo and completion");
    assert_eq!(initial_outcome.event_id, "$fast-initial:localhost");
    wait_for_fast_send_queue_pending_removal(
        &mut conn,
        &mut projection,
        &key,
        "fast initial body",
        "fast_send_queue initial pending removal",
    )
    .await
    .expect("fast_send_queue initial pending echo removed");
    assert_fast_send_queue_success_projection(
        &projection,
        "fast initial body",
        "fast_send_queue initial completion",
    );
    drop(initial_send_guard);

    let unsubscribe_send_guard = server
        .mock_room_send()
        .body_matches_partial_json(serde_json::json!({
            "body": "fast unsubscribe terminal body"
        }))
        .ok(event_id!("$fast-unsubscribe-terminal:localhost"))
        .mock_once()
        .mount_as_scoped()
        .await;
    proxy.arm_response_containing("$fast-unsubscribe-terminal:localhost");
    let unsubscribe_submission_id = SubmissionId::new("fast-unsubscribe-submission");
    let unsubscribe_request_id = conn.next_request_id();
    let unsubscribe_account = match &conn.snapshot().session {
        SessionState::Ready(info) => koushi_protocol::SessionKeyId {
            homeserver: info.homeserver.clone(),
            user_id: info.user_id.clone(),
            device_id: info.device_id.clone(),
        },
        other => panic!("expected ready session before unsubscribe send, got {other:?}"),
    };
    let composer_generation = conn
        .begin_composer_draft_renderer_generation()
        .expect("begin fast-send composer renderer generation");
    let composer_scope = ComposerDraftScope {
        account: unsubscribe_account.clone(),
        target: ComposerTarget::Main {
            room_id: room_id.to_string(),
        },
    };
    let composer_lease = conn
        .acquire_composer_draft_lease(composer_generation, composer_scope)
        .expect("acquire fast-send composer lease");
    fast_send_queue_phase(
        "fast_send_queue unsubscribe send command",
        conn.command_with_composer_lease(
            composer_generation,
            composer_lease,
            CoreCommand::Timeline(TimelineCommand::SubmitText {
                request_id: unsubscribe_request_id,
                expected_account: unsubscribe_account,
                submission_id: unsubscribe_submission_id.clone(),
                key: key.clone(),
                transaction_id: "fast-unsubscribe-client".to_owned(),
                document: ComposerDocument::from_plain_text(
                    "fast unsubscribe terminal body".to_owned(),
                ),
                draft_revision: 0.into(),
            }),
        ),
    )
    .await
    .expect("fast_send_queue unsubscribe send command phase")
    .expect("fast_send_queue submit unsubscribe send");
    conn.release_composer_draft_lease(composer_generation, composer_lease)
        .expect("release fast-send composer lease");

    let pending_deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    let mut unsubscribe_sdk_transaction_id = None;
    let mut submission_accepted = false;
    while unsubscribe_sdk_transaction_id.is_none()
        || !submission_accepted
        || !conn
            .snapshot()
            .timeline
            .submission_registry
            .active_submissions
            .iter()
            .any(|active| active.submission_id == unsubscribe_submission_id)
    {
        let event = recv_fast_send_queue_event(
            &mut conn,
            pending_deadline,
            "fast_send_queue unsubscribe pending",
        )
        .await
        .expect("fast_send_queue unsubscribe pending event");
        apply_fast_send_queue_event(
            &mut projection,
            &key,
            &event,
            "fast_send_queue unsubscribe pending",
        )
        .expect("fast_send_queue unsubscribe pending projection");
        match event {
            CoreEvent::Timeline(TimelineEvent::SubmissionAccepted { submission_id, .. })
                if submission_id == unsubscribe_submission_id =>
            {
                submission_accepted = true
            }
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == unsubscribe_request_id => {
                panic!("fast_send_queue unsubscribe send failed early: {failure:?}")
            }
            _ => {}
        }
        unsubscribe_sdk_transaction_id = projection.iter().find_map(|item| {
            timeline_item_body_matches(item, "fast unsubscribe terminal body")
                .then(|| timeline_item_transaction_id(item))
                .flatten()
                .map(str::to_owned)
        });
    }
    assert!(
        proxy
            .wait_for_held_response(FAST_SEND_QUEUE_PHASE_TIMEOUT)
            .await,
        "fast_send_queue send response never reached the deterministic proxy gate"
    );
    assert!(
        proxy.held_expected_response(),
        "fast_send_queue proxy gate held an unrelated response"
    );

    let unsubscribe_command_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
        request_id: unsubscribe_command_id,
        key: key.clone(),
    }))
    .await
    .expect("fast_send_queue submit unsubscribe command");
    let unsubscribe_barrier_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id: unsubscribe_barrier_id,
        key: key.clone(),
        direction: koushi_protocol::event::PaginationDirection::Backward,
        event_count: 1,
    }))
    .await
    .expect("fast_send_queue submit unsubscribe barrier");
    let barrier_deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    loop {
        match recv_fast_send_queue_event(
            &mut conn,
            barrier_deadline,
            "fast_send_queue unsubscribe barrier",
        )
        .await
        .expect("fast_send_queue unsubscribe barrier event")
        {
            CoreEvent::OperationFailed { request_id, .. }
                if request_id == unsubscribe_barrier_id =>
            {
                break;
            }
            CoreEvent::Timeline(TimelineEvent::SendCompleted { request_id, .. })
                if request_id == unsubscribe_request_id =>
            {
                panic!("held send completed before the causal unsubscribe barrier")
            }
            _ => {}
        }
    }

    proxy.release_held_response();
    let terminal_deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    let mut completion_count = 0;
    let mut settlement_transition_count = 0;
    let mut was_active = true;
    while completion_count == 0 || settlement_transition_count == 0 {
        let event = recv_fast_send_queue_event(
            &mut conn,
            terminal_deadline,
            "fast_send_queue unsubscribe terminal",
        )
        .await
        .expect("fast_send_queue unsubscribe terminal event");
        if let CoreEvent::Timeline(TimelineEvent::SendCompleted {
            request_id,
            key: event_key,
            transaction_id,
            event_id,
        }) = event
            && request_id == unsubscribe_request_id
        {
            assert_eq!(event_key, key);
            assert_eq!(transaction_id, "fast-unsubscribe-client");
            assert_eq!(event_id, "$fast-unsubscribe-terminal:localhost");
            completion_count += 1;
        }
        let snapshot = conn.snapshot();
        let is_active = snapshot
            .timeline
            .submission_registry
            .active_submissions
            .iter()
            .any(|active| active.submission_id == unsubscribe_submission_id);
        if was_active && !is_active {
            assert!(
                snapshot
                    .timeline
                    .submission_registry
                    .settled_submission_ids
                    .contains(&unsubscribe_submission_id),
                "active submission disappeared without reducer settlement"
            );
            settlement_transition_count += 1;
        }
        was_active = is_active;
    }

    let duplicate_barrier_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id: duplicate_barrier_id,
        key: key.clone(),
        direction: koushi_protocol::event::PaginationDirection::Backward,
        event_count: 1,
    }))
    .await
    .expect("fast_send_queue submit duplicate barrier");
    let duplicate_deadline = tokio::time::Instant::now() + FAST_SEND_QUEUE_PHASE_TIMEOUT;
    loop {
        match recv_fast_send_queue_event(
            &mut conn,
            duplicate_deadline,
            "fast_send_queue unsubscribe duplicate barrier",
        )
        .await
        .expect("fast_send_queue unsubscribe duplicate barrier event")
        {
            CoreEvent::OperationFailed { request_id, .. } if request_id == duplicate_barrier_id => {
                break;
            }
            CoreEvent::Timeline(TimelineEvent::SendCompleted { request_id, .. })
                if request_id == unsubscribe_request_id =>
            {
                completion_count += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        completion_count, 1,
        "SendCompleted must be emitted exactly once"
    );
    assert_eq!(
        settlement_transition_count, 1,
        "the accepted submission must settle exactly once"
    );
    assert_eq!(
        conn.snapshot()
            .timeline
            .submission_registry
            .settled_submission_ids
            .iter()
            .filter(|settled| *settled == &unsubscribe_submission_id)
            .count(),
        1,
        "the reducer settlement tombstone must be unique"
    );
    assert!(
        unsubscribe_sdk_transaction_id.is_some(),
        "the causal send must have reached an SDK local echo before unsubscribe"
    );
    drop(unsubscribe_send_guard);

    let resubscribe_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue post-proof resubscribe command",
        conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id: resubscribe_id,
            key: key.clone(),
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        })),
    )
    .await
    .expect("fast_send_queue post-proof resubscribe command phase")
    .expect("fast_send_queue submit post-proof resubscribe");
    projection = fast_send_queue_phase(
        "fast_send_queue post-proof resubscribe replay",
        wait_for_initial_items(
            &mut conn,
            &key,
            resubscribe_id,
            "fast_send_queue post-proof resubscribe",
        ),
    )
    .await
    .expect("fast_send_queue post-proof resubscribe replay phase")
    .expect("fast_send_queue post-proof projection");

    proxy.disable();
    let first = send_fast_send_queue_text_expect_recoverable_transport_failure(
        &mut conn,
        &mut projection,
        &key,
        "fast-offline-first-client",
        "fast offline first body",
        "fast_send_queue first offline failure",
        "offline_first",
        &proxy,
    )
    .await
    .expect("fast_send_queue first recoverable offline state");

    let second = send_fast_send_queue_text_expect_local_echo(
        &mut conn,
        &mut projection,
        &key,
        "fast-offline-second-client",
        "fast offline second body",
        "fast_send_queue second offline local echo",
    )
    .await
    .expect("fast_send_queue second offline local echo");
    proxy.enable();
    // Keep the expected first successful response in flight while Sync Start
    // produces Started, Running, and replacement InitialItems. This places
    // SentEvent after actor replacement without a blind orchestration sleep or
    // accidentally gating an unrelated response.
    let fifo_first_guard = server
        .mock_room_send()
        .body_matches_partial_json(serde_json::json!({ "body": "fast offline first body" }))
        .ok(event_id!("$fast-fifo-first:localhost"))
        .mock_once()
        .mount_as_scoped()
        .await;
    let fifo_second_guard = server
        .mock_room_send()
        .body_matches_partial_json(serde_json::json!({ "body": "fast offline second body" }))
        .ok(event_id!("$fast-fifo-second:localhost"))
        .mock_once()
        .mount_as_scoped()
        .await;
    proxy.arm_response_containing("$fast-fifo-first:localhost");
    let retry_id = fast_send_queue_phase(
        "fast_send_queue first retry command",
        retry_send_queue_item(
            &mut conn,
            &key,
            &first.sdk_transaction_id,
            "fast_send_queue retry first offline",
        ),
    )
    .await
    .expect("fast_send_queue first retry phase")
    .expect("fast_send_queue retry command");
    assert!(
        proxy
            .wait_for_held_response(FAST_SEND_QUEUE_PHASE_TIMEOUT)
            .await,
        "fast_send_queue FIFO response never reached the deterministic proxy gate"
    );
    assert!(
        proxy.held_expected_response(),
        "fast_send_queue FIFO proxy gate held an unrelated response"
    );
    projection = fast_send_queue_phase(
        "fast_send_queue replacement sync start",
        start_sync_and_wait_for_replacement_initial_items(
            &mut conn,
            &key,
            &first,
            &second,
            "fast_send_queue replacement sync start",
        ),
    )
    .await
    .expect("fast_send_queue replacement sync phase")
    .expect("fast_send_queue replacement InitialItems");
    proxy.release_held_response();
    wait_for_fast_send_queue_completions_in_order(
        &mut conn,
        &mut projection,
        &key,
        retry_id,
        &first,
        &second,
        "fast_send_queue FIFO completion",
    )
    .await
    .expect("fast_send_queue FIFO order");
    wait_for_fast_send_queue_pending_removal(
        &mut conn,
        &mut projection,
        &key,
        "fast offline first body",
        "fast_send_queue FIFO first pending removal",
    )
    .await
    .expect("fast_send_queue FIFO first pending echo removed");
    wait_for_fast_send_queue_pending_removal(
        &mut conn,
        &mut projection,
        &key,
        "fast offline second body",
        "fast_send_queue FIFO second pending removal",
    )
    .await
    .expect("fast_send_queue FIFO second pending echo removed");
    assert_fast_send_queue_success_projection(
        &projection,
        "fast offline first body",
        "fast_send_queue FIFO first",
    );
    assert_fast_send_queue_success_projection(
        &projection,
        "fast offline second body",
        "fast_send_queue FIFO second",
    );
    drop(fifo_second_guard);
    drop(fifo_first_guard);
    fast_send_queue_phase(
        "fast_send_queue stop replacement sync",
        stop_sync_for_qa(&mut conn, "fast_send_queue stop replacement sync"),
    )
    .await
    .expect("fast_send_queue replacement stop-sync phase")
    .expect("fast_send_queue replacement sync stopped");

    proxy.disable();
    let cancel = send_fast_send_queue_text_expect_recoverable_transport_failure(
        &mut conn,
        &mut projection,
        &key,
        "fast-cancel-client",
        "fast cancel body",
        "fast_send_queue cancel transport failure",
        "cancel",
        &proxy,
    )
    .await
    .expect("fast_send_queue cancel recoverable state");
    let cancel_id = fast_send_queue_phase(
        "fast_send_queue cancel command",
        cancel_send_queue_item(
            &mut conn,
            &key,
            &cancel.sdk_transaction_id,
            "fast_send_queue cancel",
        ),
    )
    .await
    .expect("fast_send_queue cancel command phase")
    .expect("fast_send_queue cancel command");
    wait_for_fast_send_queue_cancelled_or_removed(
        &mut conn,
        &mut projection,
        &key,
        cancel_id,
        &cancel.sdk_transaction_id,
        "fast_send_queue cancel removal",
    )
    .await
    .expect("fast_send_queue cancel removal event");
    assert_fast_send_queue_cancel_projection(
        &projection,
        "fast cancel body",
        "fast_send_queue cancel",
    );

    let restart = send_fast_send_queue_text_expect_recoverable_transport_failure(
        &mut conn,
        &mut projection,
        &key,
        "fast-restart-client",
        "fast restart body",
        "fast_send_queue restart transport failure",
        "restart",
        &proxy,
    )
    .await
    .expect("fast_send_queue restart recoverable state");

    drop(conn);
    fast_send_queue_phase("fast_send_queue first shutdown barrier", runtime.shutdown())
        .await
        .expect("fast_send_queue first ordered shutdown");

    let runtime = CoreRuntime::start_with_data_dir_and_file_credentials(
        data_dir.path().to_path_buf(),
        credential_dir.path().to_path_buf(),
    );
    fast_send_queue_phase(
        "fast_send_queue restored trust configure",
        configure_fast_send_queue_trust(&runtime),
    )
    .await
    .expect("fast_send_queue restored trust phase")
    .expect("fast_send_queue restore trust admission");
    let mut conn = runtime.attach();
    let restore_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue restore command",
        conn.command(CoreCommand::Account(AccountCommand::RestoreSession {
            request_id: restore_id,
            account_key: account_key.clone(),
        })),
    )
    .await
    .expect("fast_send_queue restore command phase")
    .expect("fast_send_queue submit restore");
    fast_send_queue_phase(
        "fast_send_queue SessionRestored event",
        wait_for_session_restored(
            &mut conn,
            restore_id,
            &account_key,
            "fast_send_queue restore",
        ),
    )
    .await
    .expect("fast_send_queue SessionRestored phase")
    .expect("fast_send_queue restored session event");
    fast_send_queue_phase(
        "fast_send_queue restored ready snapshot",
        wait_for_ready_snapshot(&mut conn, "fast_send_queue restored ready"),
    )
    .await
    .expect("fast_send_queue restored ready phase")
    .expect("fast_send_queue restored ready projection");
    fast_send_queue_phase(
        "fast_send_queue restored stop sync",
        stop_sync_for_qa(&mut conn, "fast_send_queue stop restored background sync"),
    )
    .await
    .expect("fast_send_queue restored stop-sync phase")
    .expect("fast_send_queue restored background sync stopped");

    let subscribe_id = conn.next_request_id();
    fast_send_queue_phase(
        "fast_send_queue restored subscribe command",
        conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id: subscribe_id,
            key: key.clone(),
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        })),
    )
    .await
    .expect("fast_send_queue restored subscribe command phase")
    .expect("fast_send_queue submit restored subscribe");
    let mut projection = fast_send_queue_phase(
        "fast_send_queue restored subscribe replay",
        wait_for_initial_items(
            &mut conn,
            &key,
            subscribe_id,
            "fast_send_queue restored subscribe",
        ),
    )
    .await
    .expect("fast_send_queue restored subscribe replay phase")
    .expect("fast_send_queue restored projection");
    assert_eq!(
        fast_send_queue_projection_counts(&projection, "fast restart body"),
        (0, 1),
        "fast_send_queue restored unsent echo: projection count mismatch",
    );
    let restored_send_state = projection
        .iter()
        .find(|item| timeline_item_body_matches(item, "fast restart body"))
        .and_then(|item| {
            (timeline_item_transaction_id(item) == Some(restart.sdk_transaction_id.as_str()))
                .then(|| item.send_state.clone())
                .flatten()
        })
        .expect("fast_send_queue restored unsent Transaction state");
    assert!(
        matches!(
            &restored_send_state,
            TimelineSendState::Sending
                | TimelineSendState::NotSent {
                    reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
                }
        ),
        "fast_send_queue restored Transaction must remain recoverable"
    );

    let restart_success_guard = fast_send_queue_phase(
        "fast_send_queue restored success fixture",
        server
            .mock_room_send()
            .body_matches_partial_json(serde_json::json!({ "body": "fast restart body" }))
            .ok(event_id!("$fast-restart:localhost"))
            .mock_once()
            .mount_as_scoped(),
    )
    .await
    .expect("fast_send_queue restored success fixture phase");
    proxy.enable();
    // #1737: a restored runtime is admitted only through the Secure Backup gate.
    // The fixture models an established verdict and admits its queue here, so the
    // persisted unsent request is released against the enabled proxy and the
    // mounted success fixture instead of failing first.
    fast_send_queue_phase(
        "fast_send_queue restored admission",
        open_fast_send_queue_admission(
            &runtime,
            &mut conn,
            Some((&mut projection, &key, "fast_send_queue restored admission")),
        ),
    )
    .await
    .expect("fast_send_queue restored admission phase")
    .expect("fast_send_queue restored admission");
    let restart_retry_id = if projection.iter().any(|item| {
        timeline_item_transaction_id(item) == Some(restart.sdk_transaction_id.as_str())
            && matches!(
                item.send_state,
                Some(TimelineSendState::NotSent {
                    reason: koushi_protocol::event::TimelineSendFailureReason::Recoverable,
                })
            )
    }) {
        Some(
            fast_send_queue_phase(
                "fast_send_queue restored retry command",
                retry_send_queue_item(
                    &mut conn,
                    &key,
                    &restart.sdk_transaction_id,
                    "fast_send_queue retry restored",
                ),
            )
            .await
            .expect("fast_send_queue restored retry phase")
            .expect("fast_send_queue restored retry command"),
        )
    } else {
        None
    };
    let restart_event_id = wait_for_fast_send_queue_authoritative_completion(
        &mut conn,
        &mut projection,
        &key,
        restart.request_id,
        restart_retry_id,
        &restart.sdk_transaction_id,
        &restart.client_transaction_id,
        "fast restart body",
        "$fast-restart:localhost",
        "fast_send_queue restored completion",
    )
    .await
    .expect("fast_send_queue restored authoritative completion");
    assert_eq!(restart_event_id, "$fast-restart:localhost");
    wait_for_fast_send_queue_pending_removal(
        &mut conn,
        &mut projection,
        &key,
        "fast restart body",
        "fast_send_queue restored pending removal",
    )
    .await
    .expect("fast_send_queue restored pending echo removed");
    assert_fast_send_queue_success_projection(
        &projection,
        "fast restart body",
        "fast_send_queue restored completion dedupe",
    );
    drop(restart_success_guard);

    drop(conn);
    fast_send_queue_phase("fast_send_queue final shutdown barrier", runtime.shutdown())
        .await
        .expect("fast_send_queue final ordered shutdown");
}

#[tokio::test]
async fn fast_send_queue_feedback_runs_production_runtime_without_homeserver() {
    tokio::time::timeout(
        FAST_SEND_QUEUE_TOTAL_TIMEOUT,
        run_fast_send_queue_feedback(),
    )
    .await
    .expect("fast_send_queue whole lane timed out without a labeled phase");
}
