//! #2194: a homeserver refusal reaches the MCP `send_message` caller at once,
//! with the refusal in the error, instead of after the call's 60-second budget
//! as `internal` / "send timed out". The fake homeserver answers the send with
//! a Matrix 403, so this drives the shipped MCP -> Core -> SDK send path.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode};
use koushi_mcp_host::{BridgeAccount, BridgeAccounts};
use koushi_sdk::MatrixClientSession;
use matrix_sdk::ruma::room_id;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const ACCOUNT: &str = "account:@member1:example.invalid";
const ROOM: &str = "!refused:example.invalid";

struct OneAccount {
    core: Arc<CoreRuntime>,
    media: std::path::PathBuf,
}

impl BridgeAccounts for OneAccount {
    fn accounts(&self) -> Vec<BridgeAccount> {
        vec![BridgeAccount {
            id: ACCOUNT.to_owned(),
            homeserver: None,
            connection: self.core.attach(),
            media_cache_dir: self.media.clone(),
        }]
    }
}

struct Harness {
    dir: tempfile::TempDir,
    bridge: koushi_mcp_host::BridgeHandle,
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl Harness {
    async fn start(client: matrix_sdk::Client) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().join("app");
        std::fs::create_dir_all(data_dir.join("mcp")).expect("mcp dir");
        std::fs::write(
            data_dir.join("mcp/connections.json"),
            json!({
                "schema": 3,
                "connections": [{
                    "client_name": "pi",
                    "accounts": [{
                        "account_id": ACCOUNT,
                        "read": true,
                        "send": true,
                        "attachments": false,
                        "message_actions": false,
                    }]
                }]
            })
            .to_string(),
        )
        .expect("grants");
        let core = Arc::new(CoreRuntime::start_with_data_dir(dir.path().join("core")));
        support::sign_in(&core).await;
        assert!(
            core.install_account_session_for_testing(Arc::new(
                MatrixClientSession::from_client_for_testing(client, support::session_info()),
            ))
            .await,
            "install the mock-homeserver session"
        );
        assert!(
            core.promote_account_session_for_testing().await,
            "promote the installed mock session"
        );
        assert!(
            core.project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready)
                .await,
            "project the Secure Backup gate that admits sends"
        );
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let accounts: Arc<dyn BridgeAccounts> = Arc::new(OneAccount { core, media });
        let broker = ConsentBroker::new(data_dir.clone(), ConsentMode::FailClosed);
        let bridge = koushi_mcp_host::start(accounts, data_dir.clone(), broker).expect("bridge");

        let endpoint =
            koushi_mcp::endpoint::read(&data_dir.join("mcp/endpoint.json")).expect("endpoint");
        let stream = UnixStream::connect(&endpoint.endpoint)
            .await
            .expect("connect");
        let (read, writer) = stream.into_split();
        let mut harness = Self {
            dir,
            bridge,
            reader: BufReader::new(read),
            writer,
        };
        harness
            .send(json!({
                "type": "hello", "protocol": 1, "token": endpoint.token,
                "client": { "name": "pi", "version": "1.0.0" }
            }))
            .await;
        let hello = harness.line().await;
        assert!(hello.contains("hello_ok"), "{hello}");
        harness
    }

    async fn send(&mut self, value: Value) {
        self.writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .expect("write");
    }

    async fn line(&mut self) -> String {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(30), self.reader.read_line(&mut line))
            .await
            .expect("reply in time")
            .expect("read");
        line
    }

    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.send(json!({
            "type": "request", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }))
        .await;
        let line = self.line().await;
        serde_json::from_str(line.trim()).expect("json reply")
    }

    async fn stop(self) {
        let _ = &self.dir;
        self.bridge.shutdown().await;
    }
}

/// The homeserver's 403 is the send's answer. The call must return it long
/// before its 60-second budget, as `not_permitted` / `homeserver_refused`, not
/// as a timeout, and the reply must name the homeserver's status without
/// leaking a Rust `Debug` rendering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_homeserver_refusal_returns_at_once_with_the_homeserver_error() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room = room_id!("!refused:example.invalid");
    server.sync_joined_room(&client, room).await;
    server.mock_room_state_encryption().plain().mount().await;
    server
        .mock_room_send()
        .respond_with_code_and_json(
            403,
            json!({
                "errcode": "M_FORBIDDEN",
                "error": "You are not allowed to post in this room",
            }),
        )
        .expect(1)
        .mount()
        .await;

    let mut harness = Harness::start(client).await;
    let started = Instant::now();
    let reply = tokio::time::timeout(
        Duration::from_secs(5),
        harness.call(
            "send_message",
            json!({
                "account_id": ACCOUNT, "room_id": ROOM,
                "body": "Synthetic refused text", "client_request_id": "uuid-2194",
            }),
        ),
    )
    .await
    .expect("a refused send must not wait for the call's 60-second deadline");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "a refused send returned after {elapsed:?}"
    );

    let error = &reply["result"]["structuredContent"]["error"];
    assert_eq!(error["code"], json!("not_permitted"), "{reply}");
    assert_eq!(error["reason"], json!("homeserver_refused"), "{reply}");
    let message = error["message"].as_str().unwrap_or_default();
    assert!(message.contains("403"), "{reply}");
    assert!(
        !message.contains("TimelineOperationFailed") && !message.contains("kind:"),
        "a Rust Debug rendering leaked into {reply}"
    );

    harness.stop().await;
}
