//! #2160: reading room state, and writing events of a custom namespace.
//! Core decides what may be written: an `m.*` type, a type outside the owner's
//! namespaces and a profile with no namespace are refused as typed errors, and
//! none of them reaches the (mock) homeserver.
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
use koushi_mcp_host::{AllowedRooms, BridgeAccount, BridgeAccounts, ProfileError, ProfileGrants};
use koushi_sdk::MatrixClientSession;
use matrix_sdk::ruma::events::AnySyncStateEvent;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{event_id, user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const USER: &str = "@member1:example.invalid";
const ACCOUNT: &str = "account:@member1:example.invalid";
const ROOM: &str = "!room:example.invalid";
const OTHER: &str = "!other:example.invalid";
const NOT_JOINED: &str = "!elsewhere:example.invalid";
const KIND: &str = "org.example.swarm.broker";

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
    client: matrix_sdk::Client,
    profile: ProfileId,
    secret: String,
}

fn allowed(rooms: &[&str]) -> AllowedRooms {
    AllowedRooms {
        rooms: rooms.iter().map(|room| (*room).to_owned()).collect(),
        spaces: Vec::new(),
    }
}

fn state_event(
    room: &matrix_sdk::ruma::RoomId,
    key: &str,
    event_id: &str,
    content: Value,
) -> Raw<AnySyncStateEvent> {
    let _ = room;
    Raw::new(&json!({
        "type": KIND, "state_key": key, "sender": "@alice:example.invalid",
        "event_id": event_id, "origin_server_ts": 1_700_000_000_000u64,
        "content": content,
    }))
    .expect("raw")
    .cast_unchecked()
}

fn refusal(reply: &Value) -> (String, Option<String>) {
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let error = &structured(reply)["error"];
    (
        error["code"].as_str().expect("code").to_owned(),
        error["reason"].as_str().map(str::to_owned),
    )
}

impl World {
    async fn start() -> Self {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        let alice = user_id!("@alice:example.invalid");
        for room in [ROOM, OTHER] {
            let room = matrix_sdk::ruma::RoomId::parse(room).expect("room id");
            let factory = EventFactory::new().room(&room).sender(alice);
            server
                .sync_room(
                    &client,
                    JoinedRoomBuilder::new(&room)
                        .add_timeline_event(
                            factory
                                .text_msg("Synthetic message")
                                .event_id(event_id!("$seed:example.invalid"))
                                .into_raw_sync(),
                        )
                        .add_state_event(state_event(
                            &room,
                            "machine-1",
                            "$seed-state:example.invalid",
                            json!({"slots": 3, "paused": false}),
                        )),
                )
                .await;
        }
        server.mock_room_state_encryption().plain().mount().await;
        server
            .mock_room_send_state()
            .ok(event_id!("$state:example.invalid"))
            .mount()
            .await;

        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("app");
        let core = Arc::new(CoreRuntime::start_with_data_dir(dir.path().join("core")));
        support::sign_in(&core).await;
        assert!(
            core.install_account_session_for_testing(Arc::new(
                MatrixClientSession::from_client_for_testing(
                    client.clone(),
                    support::session_info(),
                ),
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
                rooms: [ROOM, OTHER].map(support::room).to_vec(),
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
            client,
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

    /// State PUTs that reached the mock homeserver, as paths.
    async fn homeserver_state_writes(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .expect("recorded requests")
            .into_iter()
            .filter(|request| request.method.as_str() == "PUT")
            .filter(|request| request.url.path().contains("/state/"))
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

impl World {
    /// The owner's grant: the namespaces this profile may write.
    async fn grant_namespaces(&self, namespaces: &[&str]) {
        self.broker
            .set_state_namespaces(
                &self.profile,
                namespaces.iter().map(|item| (*item).to_owned()).collect(),
            )
            .await
            .expect("namespaces");
    }

    fn set(&self, room: &str, kind: &str, key: &str, content: Value) -> Value {
        json!({"account_id": ACCOUNT, "room_id": room, "type": kind,
               "state_key": key, "content": content})
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_of_a_joined_room_is_read_and_a_room_not_joined_is_refused() {
    let world = World::start().await;
    let mut agent = world.agent().await;

    let got = agent
        .call(
            "get_room_state",
            json!({"account_id": ACCOUNT, "room_id": ROOM, "type": KIND, "state_key": "machine-1"}),
        )
        .await;
    let event = &structured(&got)["event"];
    assert_eq!(
        event["content"],
        json!({"slots": 3, "paused": false}),
        "{got}"
    );
    assert_eq!(event["state_key"], "machine-1");
    assert_eq!(event["sender"], "@alice:example.invalid");

    // A key nobody set is a quiet null, not an error.
    let missing = agent
        .call(
            "get_room_state",
            json!({"account_id": ACCOUNT, "room_id": ROOM, "type": KIND, "state_key": "nobody"}),
        )
        .await;
    assert_eq!(structured(&missing)["event"], Value::Null, "{missing}");

    let listed = agent
        .call(
            "list_room_state",
            json!({"account_id": ACCOUNT, "room_id": ROOM, "type": KIND}),
        )
        .await;
    let events = structured(&listed)["events"].as_array().expect("events");
    assert_eq!(events.len(), 1, "{listed}");
    assert_eq!(structured(&listed)["truncated"], false);

    // A room this account has not joined is not readable.
    let elsewhere = agent
        .call(
            "list_room_state",
            json!({"account_id": ACCOUNT, "room_id": NOT_JOINED, "type": KIND}),
        )
        .await;
    assert_eq!(refusal(&elsewhere).0, "room_not_found", "{elsewhere}");
    // Reading is not a write: nothing reached the homeserver.
    assert!(world.homeserver_state_writes().await.is_empty());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_inside_the_allowed_namespace_goes_out_and_reads_back() {
    let world = World::start().await;
    world.grant_namespaces(&["org.example.swarm.*"]).await;
    let mut agent = world.agent().await;

    let set = agent
        .call(
            "set_room_state",
            world.set(ROOM, KIND, "machine-1", json!({"slots": 1, "paused": true})),
        )
        .await;
    assert_eq!(set["result"]["isError"], false, "{set}");
    assert_eq!(structured(&set)["event_id"], "$state:example.invalid");
    let writes = world.homeserver_state_writes().await;
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(
        writes[0].ends_with("/state/org.example.swarm.broker/machine-1"),
        "{writes:?}"
    );

    // The homeserver echoes the event in the next sync; the read sees the new value.
    let room = matrix_sdk::ruma::RoomId::parse(ROOM).expect("room");
    world
        .server
        .sync_room(
            &world.client,
            JoinedRoomBuilder::new(&room).add_state_event(state_event(
                &room,
                "machine-1",
                "$state:example.invalid",
                json!({"slots": 1, "paused": true}),
            )),
        )
        .await;
    let got = agent
        .call(
            "get_room_state",
            json!({"account_id": ACCOUNT, "room_id": ROOM, "type": KIND, "state_key": "machine-1"}),
        )
        .await;
    assert_eq!(
        structured(&got)["event"]["content"],
        json!({"slots": 1, "paused": true}),
        "{got}"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_outside_the_namespace_is_refused_and_reaches_nobody() {
    let world = World::start().await;
    world.grant_namespaces(&["org.example.swarm.*"]).await;
    let mut agent = world.agent().await;

    for kind in ["org.example.other.thing", "org.example.swarm", "com.evil.x"] {
        let reply = agent
            .call("set_room_state", world.set(ROOM, kind, "k", json!({})))
            .await;
        assert_eq!(
            refusal(&reply),
            (
                "not_permitted".to_owned(),
                Some("namespace_not_allowed".to_owned())
            ),
            "{kind}: {reply}"
        );
    }
    // The caller cannot name its own namespace: extra arguments are ignored.
    let mut sneaky = world.set(ROOM, "org.example.other.thing", "k", json!({}));
    sneaky["allowed_namespaces"] = json!(["org.example.other.*"]);
    sneaky["namespaces"] = json!(["org.example.other.*"]);
    let reply = agent.call("set_room_state", sneaky).await;
    assert_eq!(
        refusal(&reply).1.as_deref(),
        Some("namespace_not_allowed"),
        "{reply}"
    );
    assert!(world.homeserver_state_writes().await.is_empty());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn matrix_state_is_refused_whatever_the_grant_and_reaches_nobody() {
    let world = World::start().await;
    // The owner cannot even list a reserved namespace.
    for bad in ["m.*", "m.room.member", "org.matrix.*", "im.vector.*"] {
        assert_eq!(
            world
                .broker
                .set_state_namespaces(&world.profile, vec![bad.to_owned()])
                .await,
            Err(ProfileError::InvalidNamespaces),
            "{bad}"
        );
    }
    world.grant_namespaces(&["org.example.swarm.*"]).await;
    let mut agent = world.agent().await;
    for kind in [
        "m.room.member",
        "m.room.power_levels",
        "m.room.encryption",
        "m.room.join_rules",
        "m.space.child",
        "org.matrix.msc3401.call.member",
    ] {
        let reply = agent
            .call("set_room_state", world.set(ROOM, kind, "", json!({})))
            .await;
        assert_eq!(
            refusal(&reply),
            (
                "not_permitted".to_owned(),
                Some("reserved_event_type".to_owned())
            ),
            "{kind}: {reply}"
        );
    }
    assert!(world.homeserver_state_writes().await.is_empty());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writing_state_needs_its_own_grant_and_the_allowed_rooms_still_apply() {
    let world = World::start().await;
    let mut agent = world.agent().await;
    // `read` is not enough: no namespace is no grant, and nothing is asked.
    let reply = agent
        .call("set_room_state", world.set(ROOM, KIND, "k", json!({})))
        .await;
    assert_eq!(
        refusal(&reply),
        (
            "not_permitted".to_owned(),
            Some("state_write_not_granted".to_owned())
        ),
        "{reply}"
    );

    // With the grant, the owner's allowed rooms still bound where it may write.
    world.grant_namespaces(&["org.example.swarm.*"]).await;
    world
        .broker
        .set_allowed_rooms(&world.profile, allowed(&[OTHER]))
        .await
        .expect("allowed rooms");
    let reply = agent
        .call("set_room_state", world.set(ROOM, KIND, "k", json!({})))
        .await;
    assert!(refused(&reply), "{reply}");
    // An unprofiled client has no namespaces at all.
    let endpoint = koushi_mcp::endpoint::read(&world.data.join("mcp/endpoint.json")).expect("ep");
    let stream = UnixStream::connect(&endpoint.endpoint)
        .await
        .expect("connect");
    let (read, writer) = stream.into_split();
    let mut legacy = Conn {
        reader: BufReader::new(read),
        writer,
        next_id: 0,
    };
    legacy
        .send_raw(
            &json!({"type":"hello","protocol":1,"token":endpoint.token,
                "client":{"name":"codex","version":"1"}})
            .to_string(),
        )
        .await;
    assert!(legacy.read_raw().await.expect("hello").contains("hello_ok"));
    let reply = legacy
        .call("set_room_state", world.set(OTHER, KIND, "k", json!({})))
        .await;
    assert_eq!(
        refusal(&reply).1.as_deref(),
        Some("state_write_not_granted"),
        "{reply}"
    );
    assert!(world.homeserver_state_writes().await.is_empty());
    world.shutdown().await;
}
