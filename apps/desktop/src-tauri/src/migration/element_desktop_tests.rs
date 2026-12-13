//! The CDP export conversation against a fake loopback DevTools server. No test
//! touches a real Element installation or any address outside 127.0.0.1.

use super::element_desktop::{
    AccountMatch, ElementDesktopError, check_account_match, export_from_devtools,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

/// Synthetic exported key, shaped like Element's own export.
const EXPORTED: &str = concat!(
    r#"[{"algorithm":"m.megolm.v1.aes-sha2","room_id":"!fixture:example.invalid","#,
    r#""sender_key":"Zml4dHVyZS1zZW5kZXIta2V5","session_id":"Zml4dHVyZS1zZXNzaW9u","#,
    r#""session_key":"Zml4dHVyZS1zZXNzaW9uLWtleQ==","#,
    r#""sender_claimed_keys":{"ed25519":"Zml4dHVyZS1lZDI1NTE5"},"#,
    r#""forwarding_curve25519_key_chain":[]}]"#
);

const SESSION_USER: &str = "@alice:example.invalid";
const OTHER_USER: &str = "@bob:example.invalid";
const WEBAPP: &str = "vector://vector/webapp/";
/// `{port}` stands for the fake server's own port.
const LOOPBACK_SOCKET: &str = "ws://127.0.0.1:{port}/devtools/page/1";

type Targets = dyn Fn(u16) -> Value + Send + Sync;
type Reply = dyn Fn(u64, &str) -> Value + Send + Sync;

struct FakeServer {
    port: u16,
    upgrades: Arc<AtomicUsize>,
    evaluated: Arc<Mutex<Vec<String>>>,
}

impl FakeServer {
    fn evaluated(&self) -> Vec<String> {
        self.evaluated.lock().expect("evaluated log").clone()
    }
}

fn page(url: &str, socket: &str) -> Value {
    json!([{"id": "page-1", "type": "page", "url": url, "webSocketDebuggerUrl": socket}])
}

fn string_reply(id: u64, value: &str) -> Value {
    json!({"id": id, "result": {"result": {"type": "string", "value": value}}})
}

fn null_reply(id: u64) -> Value {
    json!({"id": id, "result": {"result": {"type": "object", "subtype": "null", "value": null}}})
}

fn exception_reply(id: u64) -> Value {
    json!({
        "id": id,
        "result": {
            "result": {"type": "object", "subtype": "error", "description": "Error"},
            "exceptionDetails": {"text": "Uncaught (in promise)"},
        },
    })
}

fn matching_user_and_export(id: u64, expression: &str) -> Value {
    if expression.contains("getUserId") {
        string_reply(id, SESSION_USER)
    } else {
        string_reply(id, EXPORTED)
    }
}

/// Serves `/json/list` from `targets` and every `Runtime.evaluate` from
/// `evaluate`, one task per connection.
async fn serve<F, R>(targets: F, evaluate: R) -> FakeServer
where
    F: Fn(u16) -> Value + Send + Sync + 'static,
    R: Fn(u64, &str) -> Value + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let upgrades = Arc::new(AtomicUsize::new(0));
    let evaluated = Arc::new(Mutex::new(Vec::new()));
    let targets = Arc::new(targets);
    let evaluate = Arc::new(evaluate);
    let counter = Arc::clone(&upgrades);
    let log = Arc::clone(&evaluated);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let targets = Arc::clone(&targets);
            let evaluate = Arc::clone(&evaluate);
            let counter = Arc::clone(&counter);
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                handle(stream, port, &*targets, &*evaluate, &counter, &log).await
            });
        }
    });
    FakeServer {
        port,
        upgrades,
        evaluated,
    }
}

/// One page target with `url`, whose socket URL is `socket` with `{port}` filled
/// in from the bound port.
async fn serve_page<R>(url: &'static str, socket: &'static str, reply: R) -> FakeServer
where
    R: Fn(u64, &str) -> Value + Send + Sync + 'static,
{
    serve(
        move |port| page(url, &socket.replace("{port}", &port.to_string())),
        reply,
    )
    .await
}

async fn handle(
    mut stream: TcpStream,
    port: u16,
    targets: &Targets,
    evaluate: &Reply,
    upgrades: &AtomicUsize,
    evaluated: &Mutex<Vec<String>>,
) {
    // Peek first: the upgrade request must stay unread for `accept_async`.
    let mut buffer = [0_u8; 512];
    let peeked = stream.peek(&mut buffer).await.unwrap_or(0);
    if !String::from_utf8_lossy(&buffer[..peeked]).starts_with("GET /json/list") {
        upgrades.fetch_add(1, Ordering::SeqCst);
        let mut socket = accept_async(stream).await.expect("websocket upgrade");
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let request: Value = serde_json::from_str(&text).expect("valid cdp json");
            let id = request
                .get("id")
                .and_then(Value::as_u64)
                .expect("cdp request id");
            let expression = request
                .get("params")
                .and_then(|params| params.get("expression"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            evaluated
                .lock()
                .expect("evaluated log")
                .push(expression.to_owned());
            let reply = evaluate(id, expression).to_string();
            socket
                .send(Message::Text(reply.into()))
                .await
                .expect("evaluate reply");
        }
        return;
    }
    // Drain the request head: closing with unread data can reset the socket.
    let mut request = [0_u8; 1024];
    let _ = stream.read(&mut request).await;
    let body = targets(port).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .expect("http response");
}

#[test]
fn account_match_accepts_identical_matrix_user_ids_and_refuses_mismatches() {
    assert_eq!(
        check_account_match(Some(SESSION_USER), SESSION_USER),
        AccountMatch::Matched
    );
    assert_eq!(
        check_account_match(
            Some("@alice:example.invalid:8448"),
            "@alice:example.invalid:8448"
        ),
        AccountMatch::Matched
    );
    assert_eq!(
        check_account_match(Some(OTHER_USER), SESSION_USER),
        AccountMatch::Mismatch
    );
    assert_eq!(
        check_account_match(Some("@alice:other.invalid"), SESSION_USER),
        AccountMatch::Mismatch
    );
    // Matrix localparts are case-sensitive: never fold distinct accounts.
    assert_eq!(
        check_account_match(Some("@Alice:example.invalid"), SESSION_USER),
        AccountMatch::Mismatch
    );
}

#[test]
fn account_match_fails_closed_when_either_user_id_is_missing_or_malformed() {
    for bad_element in [
        None,
        Some(""),
        Some("   "),
        Some("alice:example.invalid"),
        Some("@alice"),
        Some("@alice:"),
        Some("@:example.invalid"),
        Some("@alice :example.invalid"),
    ] {
        assert_eq!(
            check_account_match(bad_element, SESSION_USER),
            AccountMatch::Unavailable,
            "element user id {bad_element:?} must fail closed"
        );
    }

    for bad_session in ["", "   ", "not-a-user-id", "@alice:"] {
        assert_eq!(
            check_account_match(Some(SESSION_USER), bad_session),
            AccountMatch::Unavailable,
            "session user id {bad_session:?} must fail closed"
        );
    }
}

#[test]
fn account_mismatch_error_code_is_stable_and_carries_no_user_id() {
    assert_eq!(
        ElementDesktopError::AccountMismatch.code(),
        "migration_element_desktop_account_mismatch"
    );
    assert_eq!(
        super::MigrationError::Source(ElementDesktopError::AccountMismatch).to_string(),
        "migration_element_desktop_account_mismatch"
    );
}

#[tokio::test]
async fn an_exported_key_array_comes_back_from_the_webapp_target() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, matching_user_and_export).await;
    let keys = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect("export");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["room_id"], "!fixture:example.invalid");
    assert_eq!(keys[0]["algorithm"], "m.megolm.v1.aes-sha2");
    // Account check and export must share one CDP WebSocket session.
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 1);
    let evaluated = server.evaluated();
    assert_eq!(evaluated.len(), 2);
    assert!(
        evaluated[0].contains("mxMatrixClientPeg.get().getUserId()"),
        "expected user id check first, got {evaluated:?}"
    );
    assert!(
        evaluated[1].contains("exportRoomKeys"),
        "expected room key export second, got {evaluated:?}"
    );
}

#[tokio::test]
async fn a_legacy_export_fallback_still_works_after_the_account_check() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, |id, expression| {
        if expression.contains("getUserId") {
            string_reply(id, SESSION_USER)
        } else if expression.contains("getCrypto()") {
            exception_reply(id)
        } else {
            string_reply(id, EXPORTED)
        }
    })
    .await;

    let keys = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect("legacy export fallback");

    assert_eq!(keys.len(), 1);
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 1);
    assert_eq!(server.evaluated().len(), 3);
}

/// #1879 P0-3: Element signed in as `@bob` must never export keys into `@alice`.
#[tokio::test]
async fn a_different_element_account_is_refused_without_exporting_keys() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, |id, expression| {
        if expression.contains("getUserId") {
            string_reply(id, OTHER_USER)
        } else {
            string_reply(id, EXPORTED)
        }
    })
    .await;

    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("account mismatch must refuse export");

    assert_eq!(error, ElementDesktopError::AccountMismatch);
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 1);
    let evaluated = server.evaluated();
    assert_eq!(
        evaluated.len(),
        1,
        "must stop before exporting keys: {evaluated:?}"
    );
    assert!(
        !evaluated.iter().any(|expr| expr.contains("exportRoomKeys")),
        "exportRoomKeys must never be called for a mismatched account"
    );
}

/// #1879 P0-3 & P1: a missing `mxMatrixClientPeg` (or signed-out/rogue target on
/// the raced port) fails closed before any export is attempted.
#[tokio::test]
async fn a_missing_matrix_client_peg_fails_closed_without_exporting_keys() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, |id, expression| {
        if expression.contains("getUserId") {
            exception_reply(id)
        } else {
            string_reply(id, EXPORTED)
        }
    })
    .await;

    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("missing mxMatrixClientPeg must fail closed");

    assert_eq!(error, ElementDesktopError::ExportUnavailable);
    let evaluated = server.evaluated();
    assert_eq!(
        evaluated.len(),
        1,
        "must stop before exporting keys: {evaluated:?}"
    );
    assert!(
        !evaluated.iter().any(|expr| expr.contains("exportRoomKeys")),
        "exportRoomKeys must never be called when mxMatrixClientPeg is missing"
    );
}

#[tokio::test]
async fn a_null_element_user_id_fails_closed_without_exporting_keys() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, |id, expression| {
        if expression.contains("getUserId") {
            null_reply(id)
        } else {
            string_reply(id, EXPORTED)
        }
    })
    .await;

    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("null user id must fail closed");

    assert_eq!(error, ElementDesktopError::ExportUnavailable);
    let evaluated = server.evaluated();
    assert_eq!(
        evaluated.len(),
        1,
        "must stop before exporting keys: {evaluated:?}"
    );
}

#[tokio::test]
async fn an_exception_details_reply_is_an_unavailable_export() {
    let server = serve_page(WEBAPP, LOOPBACK_SOCKET, |id, _| exception_reply(id)).await;
    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("unavailable");
    assert_eq!(error, ElementDesktopError::ExportUnavailable);
}

#[tokio::test]
async fn a_target_that_is_not_the_webapp_is_rejected() {
    let server = serve_page(
        "https://example.invalid/",
        LOOPBACK_SOCKET,
        matching_user_and_export,
    )
    .await;
    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_millis(300))
        .await
        .expect_err("no target");
    assert_eq!(error, ElementDesktopError::NoWebappTarget);
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_non_loopback_socket_url_is_never_dialled() {
    let server = serve_page(
        WEBAPP,
        "ws://192.0.2.1:{port}/devtools/page/1",
        matching_user_and_export,
    )
    .await;
    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("invalid endpoint");
    assert_eq!(error, ElementDesktopError::InvalidEndpoint);
    // Give a stray upgrade time to arrive before asserting none did.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_socket_url_on_another_port_is_rejected() {
    // Same host, one port up: only the port Koushi launched may be dialled.
    let server = serve(
        |port| {
            let socket = format!("ws://127.0.0.1:{}/devtools/page/1", port.wrapping_add(1));
            page(WEBAPP, &socket)
        },
        matching_user_and_export,
    )
    .await;
    let error = export_from_devtools(server.port, SESSION_USER, Duration::from_secs(5))
        .await
        .expect_err("invalid endpoint");
    assert_eq!(error, ElementDesktopError::InvalidEndpoint);
    assert_eq!(server.upgrades.load(Ordering::SeqCst), 0);
}
