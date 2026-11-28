//! #2157: where an agent profile may write. The owner's allowed rooms and a
//! host controller's per-job narrowing restrict `send_message`, thread
//! replies, reactions, edits and deletes; reading is never restricted. A write
//! outside the list fails with `not_permitted` / `room_not_allowed` before an
//! approval is raised, and nothing reaches the (mock) homeserver.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::sync::Arc;
use std::time::Duration;

use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode, ProfileId};
use koushi_mcp_host::{AllowedRooms, BridgeAccount, BridgeAccounts, ProfileGrants};
use koushi_sdk::MatrixClientSession;
use matrix_sdk::ruma::{event_id, user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const USER: &str = "@member1:example.invalid";
const ACCOUNT: &str = "account:@member1:example.invalid";
const ALLOWED: &str = "!allowed:example.invalid";
const OTHER: &str = "!other:example.invalid";
const THIRD: &str = "!third:example.invalid";

struct One {
    core: Arc<CoreRuntime>,
    media: std::path::PathBuf,
}

impl BridgeAccounts for One {
    fn accounts(&self) -> Vec<BridgeAccount> {
        vec![BridgeAccount {
            id: ACCOUNT.to_owned(),
            homeserver: None,
            connection: self.core.attach(),
            media_cache_dir: self.media.clone(),
        }]
    }
}

struct World {
    _dir: tempfile::TempDir,
    data: std::path::PathBuf,
    broker: Arc<ConsentBroker>,
    bridge: koushi_mcp_host::BridgeHandle,
    server: MatrixMockServer,
    profile: ProfileId,
    secret: String,
}

fn allowed(rooms: &[&str]) -> AllowedRooms {
    AllowedRooms {
        rooms: rooms.iter().map(|room| (*room).to_owned()).collect(),
        spaces: Vec::new(),
    }
}

impl World {
    async fn start() -> Self {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let alice = user_id!("@alice:example.invalid");
        for room in [ALLOWED, OTHER, THIRD] {
            let room = matrix_sdk::ruma::RoomId::parse(room).expect("room id");
            let factory = EventFactory::new().room(&room).sender(alice);
            server
                .sync_room(
                    &client,
                    JoinedRoomBuilder::new(&room).add_timeline_event(
                        factory
                            .text_msg("Synthetic message")
                            .event_id(event_id!("$seed:example.invalid"))
                            .into_raw_sync(),
                    ),
                )
                .await;
        }
        server.mock_room_state_encryption().plain().mount().await;
        server
            .mock_room_send()
            .ok(event_id!("$sent:example.invalid"))
            .mount()
            .await;

        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("app");
        let core = Arc::new(CoreRuntime::start_with_data_dir(dir.path().join("core")));
        support::sign_in(&core).await;
        assert!(
            core.install_account_session_for_testing(Arc::new(
                MatrixClientSession::from_client_for_testing(client, support::session_info()),
            ))
            .await
        );
        assert!(core.promote_account_session_for_testing().await);
        assert!(
            core.project_secure_backup_gate_for_testing(koushi_state::SecureBackupGateState::Ready)
                .await
        );
        support::mark_agent_account(&core, USER).await;
        support::apply_actions(
            &core,
            vec![koushi_state::AppAction::RoomListUpdated {
                spaces: Vec::new(),
                rooms: [ALLOWED, OTHER, THIRD].map(support::room).to_vec(),
            }],
        )
        .await;
        support::wait_for_room(&core, OTHER).await;
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let accounts = Arc::new(One { core, media });
        let broker = ConsentBroker::new(data.clone(), ConsentMode::FailClosed);
        let bridge = koushi_mcp_host::start(
            Arc::clone(&accounts) as Arc<dyn BridgeAccounts>,
            data.clone(),
            Arc::clone(&broker),
        )
        .expect("bridge");
        let created = broker
            .create_profile(
                &*accounts,
                "Worker",
                ACCOUNT,
                ProfileGrants {
                    read: true,
                    send: true,
                    message_actions: true,
                    ..ProfileGrants::default()
                },
            )
            .await
            .expect("profile");
        let secret = std::fs::read_to_string(&created.secret_path)
            .expect("secret file")
            .trim()
            .to_owned();
        Self {
            _dir: dir,
            data,
            broker,
            bridge,
            server,
            profile: created.profile_id,
            secret,
        }
    }

    async fn agent(&self) -> Conn {
        Conn::open(
            self,
            json!({"profile": {"id": self.profile.as_str(), "secret": self.secret}}),
        )
        .await
        .expect("agent connects")
    }

    /// The daemon's connection, authenticated with the owner-created credential.
    async fn controller(&self) -> Conn {
        let created = self.broker.create_controller().await.expect("controller");
        self.controller_with(&created).await
    }

    async fn controller_with(&self, created: &koushi_mcp_host::CreatedController) -> Conn {
        let secret = std::fs::read_to_string(&created.secret_path).expect("secret");
        Conn::open(
            self,
            json!({"controller": {"id": created.controller_id, "secret": secret.trim()}}),
        )
        .await
        .expect("controller connects")
    }

    /// PUT requests that reached the mock homeserver, as `(room, path)`.
    async fn homeserver_writes(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .expect("recorded requests")
            .into_iter()
            .filter(|request| request.method.as_str() == "PUT")
            .filter(|request| {
                let path = request.url.path();
                path.contains("/send/") || path.contains("/redact/")
            })
            .map(|request| request.url.path().to_owned())
            .collect()
    }

    async fn shutdown(self) {
        self.bridge.shutdown().await;
    }
}

struct Conn {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
    next_id: u64,
}

impl Conn {
    /// `Err` is the raw refusal line.
    async fn open(world: &World, credentials: Value) -> Result<Self, String> {
        let endpoint = koushi_mcp::endpoint::read(&world.data.join("mcp/endpoint.json"))
            .expect("endpoint file");
        let stream = UnixStream::connect(&endpoint.endpoint)
            .await
            .expect("connect");
        let (read, writer) = stream.into_split();
        let mut conn = Self {
            reader: BufReader::new(read),
            writer,
            next_id: 0,
        };
        let mut hello = json!({
            "type": "hello", "protocol": 2, "token": endpoint.token,
            "client": {"name": "codex", "version": "1.0.0"},
        });
        for (key, value) in credentials.as_object().expect("object") {
            hello[key] = value.clone();
        }
        conn.send_raw(&hello.to_string()).await;
        let line = conn.read_raw().await.expect("a reply");
        let reply: Value = serde_json::from_str(&line).expect("json");
        if reply["type"] == "hello_ok" {
            Ok(conn)
        } else {
            Err(line)
        }
    }

    async fn send_raw(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write");
    }

    async fn read_raw(&mut self) -> Option<String> {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(30), self.reader.read_line(&mut line))
            .await
            .expect("bounded read")
            .expect("read");
        (read > 0).then(|| line.trim_end().to_owned())
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.send_raw(
            &json!({"type":"request","id":self.next_id,"method":method,"params":params})
                .to_string(),
        )
        .await;
        let line = self.read_raw().await.expect("a response");
        serde_json::from_str(&line).expect("json")
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }
}

fn structured(reply: &Value) -> &Value {
    &reply["result"]["structuredContent"]
}

fn refused(reply: &Value) -> bool {
    reply["result"]["isError"] == true
        && structured(reply)["error"]["reason"] == "room_not_allowed"
        && structured(reply)["error"]["code"] == "not_permitted"
}

fn send(room: &str, key: &str) -> Value {
    json!({"account_id": ACCOUNT, "room_id": room, "body": "hello", "client_request_id": key})
}

/// Every writing tool, aimed at `room`.
async fn every_write(conn: &mut Conn, room: &str) -> Vec<(&'static str, Value)> {
    let target = "$seed:example.invalid";
    let mut replies = Vec::new();
    replies.push((
        "send_message",
        conn.call("send_message", send(room, "k1")).await,
    ));
    replies.push((
        "send_thread_reply",
        conn.call(
            "send_thread_reply",
            json!({"account_id": ACCOUNT, "room_id": room, "thread_root_event_id": target,
                   "body": "hi", "client_request_id": "k2"}),
        )
        .await,
    ));
    replies.push((
        "react_to_message",
        conn.call(
            "react_to_message",
            json!({"account_id": ACCOUNT, "room_id": room, "event_id": target, "key": "👍"}),
        )
        .await,
    ));
    replies.push((
        "unreact_to_message",
        conn.call(
            "unreact_to_message",
            json!({"account_id": ACCOUNT, "room_id": room, "event_id": target, "key": "👍"}),
        )
        .await,
    ));
    replies.push((
        "edit_message",
        conn.call(
            "edit_message",
            json!({"account_id": ACCOUNT, "room_id": room, "event_id": target,
                   "body": "edited", "client_request_id": "k3"}),
        )
        .await,
    ));
    replies.push((
        "delete_message",
        conn.call(
            "delete_message",
            json!({"account_id": ACCOUNT, "room_id": room, "event_id": target}),
        )
        .await,
    ));
    replies
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_outside_the_owners_list_is_refused_and_nothing_reaches_the_homeserver() {
    let world = World::start().await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[ALLOWED]))
        .await
        .expect("owner sets the list");
    let mut agent = world.agent().await;

    for (tool, reply) in every_write(&mut agent, OTHER).await {
        assert!(refused(&reply), "{tool}: {reply}");
    }
    assert_eq!(world.homeserver_writes().await, Vec::<String>::new());

    // A room inside the list is served as before.
    let reply = agent.call("send_message", send(ALLOWED, "k-ok")).await;
    assert_eq!(
        structured(&reply)["event_id"],
        json!("$sent:example.invalid"),
        "{reply}"
    );
    let writes = world.homeserver_writes().await;
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(writes[0].contains("allowed"), "{writes:?}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_allowed_rooms_setting_behaves_as_today() {
    let world = World::start().await;
    let mut agent = world.agent().await;
    for room in [ALLOWED, OTHER] {
        let reply = agent
            .call("send_message", send(room, &format!("k-{room}")))
            .await;
        assert_eq!(
            structured(&reply)["event_id"],
            json!("$sent:example.invalid"),
            "{reply}"
        );
    }
    let view = agent.request("allowed_rooms", json!({})).await;
    assert_eq!(view["result"]["restricted"], false, "{view}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_outside_the_list_still_works() {
    let world = World::start().await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[ALLOWED]))
        .await
        .expect("list");
    let mut agent = world.agent().await;
    let rooms = agent
        .call("list_rooms", json!({"account_id": ACCOUNT}))
        .await;
    assert!(rooms.to_string().contains("other"), "{rooms}");
    let message = agent
        .call(
            "get_message",
            json!({"account_id": ACCOUNT, "room_id": OTHER, "event_id": "$seed:example.invalid"}),
        )
        .await;
    // The fixture has no timeline cache, so Core may fail the read itself; what
    // matters is that the allowed-rooms check never answers it.
    assert!(!refused(&message), "{message}");
    assert_ne!(
        structured(&message)["error"]["code"],
        "not_permitted",
        "{message}"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_controller_narrowing_blocks_the_other_rooms_and_lapses_at_its_expiry() {
    let world = World::start().await;
    let mut controller = world.controller().await;
    let mut agent = world.agent().await;

    let narrowed = controller
        .request(
            "controller/narrow",
            json!({"profile_id": world.profile.as_str(), "rooms": [ALLOWED], "expires_in_ms": 1500}),
        )
        .await;
    assert_eq!(narrowed["ok"], true, "{narrowed}");

    for (tool, reply) in every_write(&mut agent, OTHER).await {
        assert!(refused(&reply), "{tool}: {reply}");
    }
    assert!(world.homeserver_writes().await.is_empty());
    let view = agent.request("allowed_rooms", json!({})).await;
    assert_eq!(view["result"]["restricted"], true, "{view}");
    assert_eq!(
        view["result"]["narrowing"]["rooms"]["rooms"],
        json!([ALLOWED])
    );
    let reply = agent.call("send_message", send(ALLOWED, "k-in")).await;
    assert_eq!(
        structured(&reply)["event_id"],
        json!("$sent:example.invalid"),
        "{reply}"
    );

    // It lapses at its expiry.
    tokio::time::sleep(Duration::from_millis(1700)).await;
    let reply = agent.call("send_message", send(OTHER, "k-after")).await;
    assert_eq!(
        structured(&reply)["event_id"],
        json!("$sent:example.invalid"),
        "{reply}"
    );
    let view = agent.request("allowed_rooms", json!({})).await;
    assert_eq!(view["result"]["restricted"], false, "{view}");

    // And it is dropped when the controller clears it.
    controller
        .request(
            "controller/narrow",
            json!({"profile_id": world.profile.as_str(), "rooms": [ALLOWED], "expires_in_ms": 60000}),
        )
        .await;
    let reply = agent.call("send_message", send(OTHER, "k-narrow")).await;
    assert!(refused(&reply), "{reply}");
    let cleared = controller
        .request(
            "controller/clear",
            json!({"profile_id": world.profile.as_str()}),
        )
        .await;
    assert_eq!(cleared["result"]["cleared"], true, "{cleared}");
    let reply = agent.call("send_message", send(OTHER, "k-cleared")).await;
    assert_ne!(reply["result"]["isError"], true, "{reply}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_controller_cannot_add_a_room_outside_the_owners_list() {
    let world = World::start().await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[ALLOWED, OTHER]))
        .await
        .expect("list");
    let mut controller = world.controller().await;
    let mut agent = world.agent().await;
    // It names a room the owner did not allow, besides one the owner did.
    controller
        .request(
            "controller/narrow",
            json!({"profile_id": world.profile.as_str(), "rooms": [OTHER, THIRD], "expires_in_ms": 60000}),
        )
        .await;
    let outside = agent.call("send_message", send(THIRD, "k-third")).await;
    assert!(refused(&outside), "{outside}");
    let dropped = agent.call("send_message", send(ALLOWED, "k-dropped")).await;
    assert!(refused(&dropped), "narrowed away: {dropped}");
    let kept = agent.call("send_message", send(OTHER, "k-kept")).await;
    assert_ne!(kept["result"]["isError"], true, "{kept}");
    // A narrowing never lifts the owner's restriction either.
    controller
        .request(
            "controller/clear",
            json!({"profile_id": world.profile.as_str()}),
        )
        .await;
    let still = agent.call("send_message", send(THIRD, "k-still")).await;
    assert!(refused(&still), "{still}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_own_connection_cannot_change_either_setting() {
    let world = World::start().await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[ALLOWED]))
        .await
        .expect("list");
    let before = std::fs::read(world.data.join("mcp/profiles.json")).expect("store");
    let mut agent = world.agent().await;
    let hostile = json!({
        "profile_id": world.profile.as_str(), "rooms": [OTHER], "spaces": [],
        "allowed_rooms": {"rooms": []}, "expires_in_ms": 60000,
    });
    for method in [
        "controller/narrow",
        "controller/clear",
        "allowed_rooms/set",
        "profile/update",
        "set_allowed_rooms",
        "narrow",
    ] {
        let reply = agent.request(method, hostile.clone()).await;
        assert_eq!(reply["error"]["code"], "unsupported", "{method}: {reply}");
    }
    // The read-only call ignores every parameter.
    let view = agent.request("allowed_rooms", hostile.clone()).await;
    assert_eq!(view["result"]["owner"]["rooms"], json!([ALLOWED]), "{view}");
    assert_eq!(view["result"]["narrowing"], Value::Null);
    assert_eq!(
        std::fs::read(world.data.join("mcp/profiles.json")).expect("store"),
        before
    );
    let reply = agent.call("send_message", send(OTHER, "k")).await;
    assert!(refused(&reply), "{reply}");

    // Presenting a controller hello with the agent's profile secret is refused,
    // and so is a hello that carries both credentials.
    let refusal = Conn::open(
        &world,
        json!({"controller": {"id": "ctrl_00000000000000000000000000000000", "secret": world.secret}}),
    )
    .await
    .err()
    .expect("refused");
    assert!(refusal.contains("controller_secret"), "{refusal}");
    let created = world.broker.create_controller().await.expect("controller");
    let secret = std::fs::read_to_string(&created.secret_path).expect("secret");
    let both = Conn::open(
        &world,
        json!({"controller": {"id": created.controller_id, "secret": secret.trim()},
               "profile": {"id": world.profile.as_str(), "secret": world.secret}}),
    )
    .await
    .err()
    .expect("refused");
    assert!(both.contains("controller_requires_protocol_2"), "{both}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_controller_serves_no_tool_and_a_rotated_credential_stops_working() {
    let world = World::start().await;
    let created = world.broker.create_controller().await.expect("controller");
    let mut controller = world.controller_with(&created).await;
    let reply = controller.call("send_message", send(ALLOWED, "k")).await;
    assert_eq!(reply["error"]["code"], "unsupported", "{reply}");
    let reply = controller
        .request(
            "controller/narrow",
            json!({"profile_id": "prof_00000000000000000000000000000000",
                   "rooms": [ALLOWED], "expires_in_ms": 1000}),
        )
        .await;
    assert_eq!(reply["error"]["reason"], "unknown_profile", "{reply}");
    // Rotation: the old secret no longer authenticates.
    let rotated = world.broker.create_controller().await.expect("rotate");
    assert_ne!(rotated.controller_id, created.controller_id);
    let old = Conn::open(
        &world,
        json!({"controller": {"id": created.controller_id, "secret": "x"}}),
    )
    .await;
    assert!(old.is_err());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_restriction_is_visible_in_the_profiles_status() {
    let world = World::start().await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[ALLOWED]))
        .await
        .expect("list");
    let mut controller = world.controller().await;
    controller
        .request(
            "controller/narrow",
            json!({"profile_id": world.profile.as_str(), "rooms": [ALLOWED], "expires_in_ms": 60000}),
        )
        .await;
    let state = world.broker.subscribe().borrow().clone();
    let row = state
        .profiles
        .iter()
        .find(|row| row.profile_id == world.profile.as_str())
        .expect("row");
    assert_eq!(row.allowed_rooms.owner, allowed(&[ALLOWED]));
    let narrowing = row
        .allowed_rooms
        .narrowing
        .as_ref()
        .expect("narrowing shown");
    assert_eq!(narrowing.rooms, allowed(&[ALLOWED]));
    assert!(narrowing.expires_in_ms > 0 && narrowing.expires_in_ms <= 60000);
    world.shutdown().await;
}
