//! The owner surface's mutating requests and the room read gate (owner-surface
//! design, stage 3): `profile/create`, `set_senders`, `set_rooms`, `set_wake`
//! and `revoke`, validated against the owner's scope, born restricted, audited
//! before and after, and bounded by a request rate.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koushi_core::mention_feed::{MentionCandidate, MentionFeed, MentionKind};
use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode, ProfileId};
use koushi_mcp_host::{
    BridgeAccount, BridgeAccounts, CreatedOwnerSurface, OwnerSurfaceConfig, ProfileGrants,
    ProfileSocket,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const OWNER: &str = "account:@owner:example.invalid";
const OWNER2: &str = "account:@owner2:example.invalid";
const AGENT_A: &str = "account:@agent-a:example.invalid";
const AGENT_B: &str = "account:@agent-b:example.invalid";
const USER_OWNER: &str = "@owner:example.invalid";
const USER_OWNER2: &str = "@owner2:example.invalid";
const USER_A: &str = "@agent-a:example.invalid";
const USER_B: &str = "@agent-b:example.invalid";
const GHOST: &str = "@ghost:example.invalid";
const ROOM: &str = "!room:example.invalid";
const ROOM2: &str = "!room2:example.invalid";
const NOT_JOINED: &str = "!away:example.invalid";
const OUTSIDE: &str = "!outside:example.invalid";

struct Accounts {
    cores: Vec<(String, Arc<CoreRuntime>)>,
    media: PathBuf,
    feeds: BTreeMap<String, MentionFeed>,
}

impl BridgeAccounts for Accounts {
    fn accounts(&self) -> Vec<BridgeAccount> {
        self.cores
            .iter()
            .map(|(id, core)| BridgeAccount {
                id: id.clone(),
                homeserver: None,
                connection: core.attach(),
                media_cache_dir: self.media.clone(),
            })
            .collect()
    }

    fn mention_feed(&self, account_id: &str) -> Option<MentionFeed> {
        self.feeds.get(account_id).cloned()
    }
}

struct World {
    dir: tempfile::TempDir,
    data: PathBuf,
    accounts: Arc<Accounts>,
    broker: Arc<ConsentBroker>,
    bridge: koushi_mcp_host::BridgeHandle,
}

impl World {
    /// `a_rooms`: what the slot account A has joined.
    async fn start(a_rooms: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("app");
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let mut cores = Vec::new();
        let plan: [(&str, bool, Vec<&str>); 4] = [
            (OWNER, false, vec![]),
            (OWNER2, false, vec![]),
            (AGENT_A, true, a_rooms.to_vec()),
            (AGENT_B, true, vec![ROOM]),
        ];
        for (index, (id, agent, rooms)) in plan.into_iter().enumerate() {
            let core = Arc::new(CoreRuntime::start_with_data_dir(
                dir.path().join(format!("core-{index}")),
            ));
            let user = id.strip_prefix("account:").expect("account id");
            support::sign_in_as(&core, user).await;
            if agent {
                support::mark_agent_account(&core, user).await;
            }
            if !rooms.is_empty() {
                support::apply_actions(
                    &core,
                    vec![koushi_state::AppAction::RoomListUpdated {
                        spaces: Vec::new(),
                        rooms: rooms.iter().map(|r| support::room(r)).collect(),
                    }],
                )
                .await;
                support::wait_for_room(&core, rooms[0]).await;
            }
            cores.push((id.to_owned(), core));
        }
        let mut feeds = BTreeMap::new();
        for id in [AGENT_A, AGENT_B] {
            feeds.insert(
                id.to_owned(),
                MentionFeed::open(None, 0, |_| true).expect("mention feed"),
            );
        }
        let accounts = Arc::new(Accounts {
            cores,
            media,
            feeds,
        });
        let broker = ConsentBroker::new(data.clone(), ConsentMode::FailClosed);
        let bridge = koushi_mcp_host::start(
            Arc::clone(&accounts) as Arc<dyn BridgeAccounts>,
            data.clone(),
            Arc::clone(&broker),
        )
        .expect("bridge");
        Self {
            dir,
            data,
            accounts,
            broker,
            bridge,
        }
    }

    async fn standard() -> Self {
        Self::start(&[ROOM, ROOM2]).await
    }

    fn owner_dir(&self) -> PathBuf {
        self.data.join("mcp").join("owner")
    }

    fn core(&self, id: &str) -> &Arc<CoreRuntime> {
        &self
            .accounts
            .cores
            .iter()
            .find(|(account, _)| account == id)
            .expect("account")
            .1
    }

    fn feed(&self, id: &str) -> MentionFeed {
        self.accounts.feeds.get(id).expect("mention feed").clone()
    }

    fn config(&self) -> OwnerSurfaceConfig {
        OwnerSurfaceConfig {
            pool: BTreeMap::from([
                (
                    AGENT_A.to_owned(),
                    vec![ROOM.to_owned(), ROOM2.to_owned(), NOT_JOINED.to_owned()],
                ),
                (AGENT_B.to_owned(), vec![ROOM.to_owned()]),
            ]),
            templates: BTreeMap::from([
                (
                    "worker".to_owned(),
                    ProfileGrants {
                        read: true,
                        send: true,
                        ..ProfileGrants::default()
                    },
                ),
                (
                    "advisor".to_owned(),
                    ProfileGrants {
                        read: true,
                        ..ProfileGrants::default()
                    },
                ),
            ]),
            sender_ceiling: BTreeMap::from([
                (
                    "worker".to_owned(),
                    vec![
                        USER_OWNER.to_owned(),
                        USER_OWNER2.to_owned(),
                        GHOST.to_owned(),
                        USER_B.to_owned(),
                        USER_A.to_owned(),
                    ],
                ),
                ("advisor".to_owned(), vec![USER_OWNER.to_owned()]),
            ]),
            socket_root: Some(self.dir.path().join("s")),
            ..OwnerSurfaceConfig::default()
        }
    }

    async fn enable(&self) -> CreatedOwnerSurface {
        self.broker
            .enable_owner_surface(self.config())
            .await
            .expect("enable")
    }

    fn mutation_audit(&self) -> Vec<Value> {
        read_lines(&self.owner_dir().join("audit-mutations.jsonl"))
    }

    fn audit(&self) -> Vec<Value> {
        read_lines(&self.owner_dir().join("audit.jsonl"))
    }

    /// The slot account's per-account lists as Core holds them.
    fn lists(&self, core: &str, user: &str) -> (Option<Vec<String>>, Option<Value>) {
        let state = self.core(core).attach().snapshot();
        let agent = &state.settings.values.agent_accounts;
        (
            agent.wake_senders_for(user).map(<[String]>::to_vec),
            agent
                .room_wake
                .get(user)
                .map(|rooms| serde_json::to_value(rooms).expect("rooms")),
        )
    }

    fn rows(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.data.join("mcp").join("profiles.json"))
            .unwrap_or_default();
        serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["profiles"].as_array().cloned())
            .unwrap_or_default()
    }

    async fn shutdown(self) {
        self.bridge.shutdown().await;
    }
}

fn read_lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is json"))
        .collect()
}

struct Conn {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
    next_id: u64,
}

impl Conn {
    async fn open(path: &Path) -> Self {
        let stream = UnixStream::connect(path).await.expect("connect");
        let (read, writer) = stream.into_split();
        Self {
            reader: BufReader::new(read),
            writer,
            next_id: 0,
        }
    }

    async fn send_raw(&mut self, line: &str) {
        self.writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write");
    }

    async fn read_json(&mut self) -> Option<Value> {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(20), self.reader.read_line(&mut line))
            .await
            .expect("a bounded read, not a hang")
            .unwrap_or(0);
        (read > 0).then(|| serde_json::from_str(line.trim_end()).expect("json"))
    }

    async fn hello(&mut self, id: &str, secret: &str) -> Value {
        self.send_raw(
            &json!({"type": "hello", "protocol": 2, "credential_id": id,
                "proof": {"kind": "secret", "secret": secret}})
            .to_string(),
        )
        .await;
        self.read_json().await.expect("a hello reply")
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.send_raw(
            &json!({"type": "request", "id": self.next_id, "method": method, "params": params})
                .to_string(),
        )
        .await;
        self.read_json().await.expect("a response")
    }

    /// An agent on its profile socket.
    async fn agent(path: &Path) -> Self {
        let mut conn = Self::open(path).await;
        conn.send_raw(
            &json!({"type": "hello", "protocol": 2, "token": "",
                "client": {"name": "worker-agent", "version": "1.0.0"}})
            .to_string(),
        )
        .await;
        assert_eq!(conn.read_json().await.expect("hello")["type"], "hello_ok");
        conn
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }
}

fn secret_of(created: &CreatedOwnerSurface) -> String {
    std::fs::read_to_string(&created.secret_path)
        .expect("secret file")
        .trim()
        .to_owned()
}

async fn dispatcher(created: &CreatedOwnerSurface) -> Conn {
    let mut conn = Conn::open(&created.socket_path).await;
    let reply = conn
        .hello(&created.credential_id, &secret_of(created))
        .await;
    assert_eq!(reply["type"], "hello_ok", "{reply}");
    conn
}

/// Writes app settings into one agent account's Core, keeping its agent role.
async fn sync_app_settings(
    core: &Arc<CoreRuntime>,
    user: &str,
    change: impl FnOnce(&mut koushi_state::AppSettingsValues),
) {
    let mut values = koushi_state::AppSettingsValues::default();
    values
        .agent_accounts
        .apply(&koushi_state::AgentAccountPatch {
            user_id: user.to_owned(),
            role: Some(koushi_state::AgentAccountRole::default()),
        });
    change(&mut values);
    let wanted_removed = values.mcp.allowed_senders.removed.clone();
    let wanted_wake = values.agent_accounts.wake_senders.clone();
    support::apply_actions(
        core,
        vec![koushi_state::AppAction::AppSettingsSynchronized { values }],
    )
    .await;
    // Injected actions are only queued: wait until the Core has reduced them,
    // or the next request reads a snapshot from before the change.
    let connection = core.attach();
    for _ in 0..500 {
        let settings = connection.snapshot().settings.values;
        if settings.mcp.allowed_senders.removed == wanted_removed
            && settings.agent_accounts.wake_senders == wanted_wake
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the app settings did not settle in time");
}

fn create_params(label: &str) -> Value {
    json!({"slot_account": AGENT_A, "template": "worker", "label": label,
        "senders": [USER_OWNER], "rooms": [ROOM]})
}

fn reason(reply: &Value) -> &str {
    reply["error"]["reason"].as_str().unwrap_or_default()
}

fn tool_reason(reply: &Value) -> &str {
    reply["result"]["structuredContent"]["error"]["reason"]
        .as_str()
        .unwrap_or_default()
}

fn profile_id(reply: &Value) -> ProfileId {
    ProfileId::parse(reply["result"]["profile_id"].as_str().expect("profile id"))
        .expect("a profile id")
}

fn socket_of(reply: &Value) -> PathBuf {
    PathBuf::from(
        reply["result"]["socket_path"]
            .as_str()
            .expect("socket path"),
    )
}

// ---- born restricted, and the write gate ------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_created_profile_is_already_restricted_in_senders_and_rooms() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    assert!(reply.get("result").is_some(), "{reply}");
    assert_eq!(reply["result"]["account_id"], AGENT_A);

    // The sender list is in Core, and the row carries the delegate rooms; the
    // owner's own list is empty, so the row is restricted by the delegate list alone.
    assert_eq!(
        world.lists(AGENT_A, USER_A).0,
        Some(vec![USER_OWNER.to_owned()])
    );
    let rows = world.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["created_by"], "delegate");
    assert_eq!(rows[0]["delegate_rooms"]["rooms"], json!([ROOM]));
    assert_eq!(rows[0]["allowed_rooms"]["rooms"], json!([]));
    // Grants are the template's; nothing else was granted.
    assert_eq!(rows[0]["grants"]["send"], true);
    assert_eq!(rows[0]["grants"]["attachments"], false);

    // The review's case: owner list empty, delegate list non-empty. A write in a
    // joined room outside the delegate list is refused before anything is sent.
    let mut agent = Conn::agent(&socket_of(&reply)).await;
    let write = agent
        .call(
            "send_message",
            json!({"account_id": AGENT_A, "room_id": ROOM2, "body": "x",
                "client_request_id": "k1"}),
        )
        .await;
    assert_eq!(tool_reason(&write), "room_not_allowed", "{write}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delegate_row_with_no_rooms_refuses_every_read_and_write() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    // A row damaged or edited to an empty list is closed, never open.
    let path = world.data.join("mcp").join("profiles.json");
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    file["profiles"][0]["delegate_rooms"] = json!({"rooms": [], "spaces": []});
    std::fs::write(&path, file.to_string()).unwrap();
    let mut agent = Conn::agent(&socket_of(&reply)).await;
    let write = agent
        .call(
            "send_message",
            json!({"account_id": AGENT_A, "room_id": ROOM, "body": "x", "client_request_id": "k"}),
        )
        .await;
    assert_eq!(tool_reason(&write), "room_not_allowed", "{write}");
    let read = agent
        .call(
            "read_room_messages",
            json!({"account_id": AGENT_A, "room_id": ROOM}),
        )
        .await;
    assert_eq!(tool_reason(&read), "room_not_allowed", "{read}");
    world.shutdown().await;
}

// ---- the room read gate (D16) ------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_delegate_profile_reads_only_owner_and_delegate_rooms() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    let mut agent = Conn::agent(&socket_of(&reply)).await;
    let outside = |tool: &'static str, extra: Value| {
        let mut args = json!({"account_id": AGENT_A, "room_id": ROOM2});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        (tool, args)
    };
    for (tool, args) in [
        outside("read_room_messages", json!({})),
        outside("get_message", json!({"event_id": "$e:example.invalid"})),
        outside("get_attachment", json!({"event_id": "$e:example.invalid"})),
        outside(
            "search_messages",
            json!({"query": "x", "room_ids": [ROOM2]}),
        ),
    ] {
        let reply = agent.call(tool, args).await;
        assert_eq!(tool_reason(&reply), "room_not_allowed", "{tool}: {reply}");
    }
    // A room inside the gate is not refused by it (it may fail for another reason).
    let inside = agent
        .call(
            "read_room_messages",
            json!({"account_id": AGENT_A, "room_id": ROOM}),
        )
        .await;
    assert_ne!(tool_reason(&inside), "room_not_allowed", "{inside}");
    // The agent is told the delegate list applies to reads.
    let rooms = agent.request("allowed_rooms", json!({})).await;
    assert!(rooms.to_string().contains("applies_to_reads"), "{rooms}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_made_profile_keeps_reading_every_joined_room() {
    let world = World::standard().await;
    let created = world.enable().await;
    let socket = world.dir.path().join("o.sock");
    world
        .broker
        .create_profile_with_socket(
            &*world.accounts,
            "Owner made",
            AGENT_B,
            ProfileGrants {
                read: true,
                ..ProfileGrants::default()
            },
            ProfileSocket {
                path: socket.clone(),
                group: None,
            },
        )
        .await
        .expect("owner profile");
    let _ = created;
    let mut agent = Conn::agent(&socket).await;
    let read = agent
        .call(
            "read_room_messages",
            json!({"account_id": AGENT_B, "room_id": ROOM}),
        )
        .await;
    assert_ne!(tool_reason(&read), "room_not_allowed", "{read}");
    world.shutdown().await;
}

// ---- scope arithmetic ---------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn create_is_refused_when_the_slot_is_joined_outside_its_scope_and_nothing_is_written() {
    let world = World::start(&[ROOM, OUTSIDE]).await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(reason(&reply), "joined_outside_scope", "{reply}");
    assert!(world.rows().is_empty());
    assert_eq!(world.lists(AGENT_A, USER_A), (None, None));
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn create_refuses_what_the_scope_does_not_cover_with_a_closed_token_each() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let with = |key: &str, value: Value| {
        let mut params = create_params("job-1");
        params[key] = value;
        params
    };
    let cases = [
        (with("slot_account", json!(OWNER)), "account_outside_pool"),
        (with("template", json!("root")), "unknown_template"),
        (with("senders", json!([])), "empty_list"),
        (with("rooms", json!([])), "empty_list"),
        (with("senders", json!([GHOST])), "sender_outside_ceiling"),
        (with("senders", json!([USER_A])), "sender_outside_ceiling"),
        (with("senders", json!([USER_B])), "sender_outside_ceiling"),
        (
            with("senders", json!(["@stranger:example.invalid"])),
            "sender_outside_ceiling",
        ),
        (with("rooms", json!([OUTSIDE])), "room_not_in_scope"),
        (with("rooms", json!([NOT_JOINED])), "room_not_joined"),
        (with("label", json!("  ")), "invalid_label"),
    ];
    for (params, expected) in cases {
        let reply = conn.request("profile/create", params.clone()).await;
        assert_eq!(reason(&reply), expected, "{params}: {reply}");
    }
    // A field the request does not list, such as a grant, is not ignored.
    let reply = conn
        .request("profile/create", with("grants", json!({"send": true})))
        .await;
    assert_eq!(reason(&reply), "unknown_field", "{reply}");
    assert!(world.rows().is_empty());
    assert_eq!(world.lists(AGENT_A, USER_A), (None, None));
    // The owner's own removal wins over the ceiling.
    sync_app_settings(world.core(AGENT_A), USER_A, |values| {
        values
            .mcp
            .allowed_senders
            .removed
            .push(USER_OWNER.to_owned());
    })
    .await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(reason(&reply), "sender_outside_ceiling", "{reply}");
    world.shutdown().await;
}

// ---- one live profile per slot, and the owner's hold ---------------------------

#[tokio::test(flavor = "multi_thread")]
async fn create_twice_is_a_replay_a_conflict_or_slot_in_use() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let first = conn.request("profile/create", create_params("job-1")).await;
    let again = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(first["result"]["profile_id"], again["result"]["profile_id"]);
    assert_eq!(world.rows().len(), 1);
    // Same key, different parameters: conflict, not the old profile.
    let mut other = create_params("job-1");
    other["rooms"] = json!([ROOM, ROOM2]);
    let reply = conn.request("profile/create", other).await;
    assert_eq!(reason(&reply), "conflict", "{reply}");
    assert_eq!(reply["error"]["code"], "conflict");
    // Another label on a slot that is in use.
    let reply = conn.request("profile/create", create_params("job-2")).await;
    assert_eq!(reason(&reply), "slot_in_use", "{reply}");
    assert_eq!(world.rows().len(), 1);
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_concurrent_creates_for_one_slot_make_exactly_one_profile() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut a = dispatcher(&created).await;
    let mut b = dispatcher(&created).await;
    let (first, second) = tokio::join!(
        a.request("profile/create", create_params("job-a")),
        b.request("profile/create", create_params("job-b")),
    );
    let granted = [&first, &second]
        .into_iter()
        .filter(|reply| reply.get("result").is_some())
        .count();
    assert_eq!(granted, 1, "{first} {second}");
    assert_eq!(world.rows().len(), 1);
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_revoke_holds_the_slot_until_the_owner_releases_it() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    let socket = socket_of(&made);

    assert!(
        world
            .broker
            .revoke_profile(&id)
            .await
            .expect("owner revoke")
    );
    assert!(!socket.exists(), "the socket went with the profile");
    let reply = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(reason(&reply), "slot_held", "{reply}");
    let listed = conn.request("profile/list", json!({})).await;
    assert_eq!(listed["result"]["held_slots"], json!([AGENT_A]), "{listed}");
    // The profile is gone: the dispatcher's calls on it are unknown_profile.
    let reply = conn
        .request(
            "profile/set_senders",
            json!({"profile_id": id.as_str(), "senders": [USER_OWNER]}),
        )
        .await;
    assert_eq!(reason(&reply), "unknown_profile", "{reply}");
    // The hold survives an owner re-enable.
    world.enable().await;
    let reply = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(reason(&reply), "slot_held", "{reply}");

    assert!(
        world
            .broker
            .release_owner_slot(AGENT_A)
            .await
            .expect("release")
    );
    // The slot is free, but the revoked label remains blocked by its tombstone (D17/#2191).
    let blocked = conn.request("profile/create", create_params("job-1")).await;
    assert_eq!(reason(&blocked), "label_revoked", "{blocked}");
    // A fresh label succeeds on the released slot.
    let reply = conn.request("profile/create", create_params("job-2")).await;
    assert!(reply.get("result").is_some(), "{reply}");
    let methods: Vec<_> = world
        .mutation_audit()
        .iter()
        .map(|l| l["method"].clone())
        .collect();
    assert!(methods.contains(&json!("owner/hold")), "{methods:?}");
    assert!(methods.contains(&json!("owner/release")), "{methods:?}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dispatcher_revoke_does_not_hold_and_resets_the_accounts_lists() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    // The owner widens the wake policy; it belongs to the account, not the job.
    world
        .broker
        .set_room_wake(
            &*world.accounts,
            &id,
            ROOM,
            koushi_state::RoomWakePolicy::All,
        )
        .await
        .expect("owner sets all");
    assert!(world.lists(AGENT_A, USER_A).1.is_some());

    let reply = conn
        .request("profile/revoke", json!({"profile_id": id.as_str()}))
        .await;
    assert_eq!(reply["result"]["revoked"], true, "{reply}");
    assert_eq!(world.lists(AGENT_A, USER_A), (None, None), "lists cleared");
    let again = conn
        .request("profile/revoke", json!({"profile_id": id.as_str()}))
        .await;
    assert_eq!(again["result"]["revoked"], false, "idempotent: {again}");

    // The next job on the slot starts from defaults.
    let reply = conn.request("profile/create", create_params("job-2")).await;
    assert!(reply.get("result").is_some(), "no hold: {reply}");
    assert_eq!(
        world.lists(AGENT_A, USER_A),
        (Some(vec![USER_OWNER.to_owned()]), None)
    );
    world.shutdown().await;
}

// ---- the other requests --------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn set_senders_narrows_inside_the_ceiling_and_never_widens() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    let set = |senders: Value| json!({"profile_id": id.as_str(), "senders": senders});
    for (senders, expected) in [
        (json!([USER_A]), "sender_outside_ceiling"),
        (json!([USER_B]), "sender_outside_ceiling"),
        (json!([GHOST]), "sender_outside_ceiling"),
        (
            json!(["@stranger:example.invalid"]),
            "sender_outside_ceiling",
        ),
        (json!([]), "empty_list"),
    ] {
        let reply = conn
            .request("profile/set_senders", set(senders.clone()))
            .await;
        assert_eq!(reason(&reply), expected, "{senders}: {reply}");
    }
    assert_eq!(
        world.lists(AGENT_A, USER_A).0,
        Some(vec![USER_OWNER.to_owned()]),
        "refusals changed nothing"
    );
    let reply = conn
        .request("profile/set_senders", set(json!([USER_OWNER2, USER_OWNER])))
        .await;
    assert!(reply.get("result").is_some(), "{reply}");
    assert_eq!(
        world.lists(AGENT_A, USER_A).0,
        Some(vec![USER_OWNER2.to_owned(), USER_OWNER.to_owned()]),
        "stored in canonical (sorted) order"
    );
    // A profile this surface did not create is unknown to it.
    let reply = conn
        .request(
            "profile/set_senders",
            json!({"profile_id": "prof_00000000000000000000000000000000", "senders": [USER_OWNER]}),
        )
        .await;
    assert_eq!(reason(&reply), "unknown_profile", "{reply}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn set_rooms_and_set_wake_stay_inside_the_scope_and_never_lift() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    let rooms = |rooms: Value| json!({"profile_id": id.as_str(), "rooms": rooms});
    for (list, expected) in [
        (json!([]), "empty_list"),
        (json!([OUTSIDE]), "room_not_in_scope"),
        (json!([NOT_JOINED]), "room_not_joined"),
    ] {
        let reply = conn.request("profile/set_rooms", rooms(list.clone())).await;
        assert_eq!(reason(&reply), expected, "{list}: {reply}");
    }
    let reply = conn
        .request("profile/set_rooms", rooms(json!([ROOM, ROOM2])))
        .await;
    assert!(reply.get("result").is_some(), "{reply}");
    assert_eq!(
        world.rows()[0]["delegate_rooms"]["rooms"],
        json!([ROOM2, ROOM]),
        "stored in canonical (sorted) order"
    );

    let wake = |room: &str, policy: &str| json!({"profile_id": id.as_str(), "room_id": room, "policy": policy});
    let reply = conn.request("profile/set_wake", wake(ROOM, "all")).await;
    assert_eq!(reason(&reply), "policy_not_allowed", "{reply}");
    let reply = conn
        .request("profile/set_wake", wake(OUTSIDE, "none"))
        .await;
    assert_eq!(reason(&reply), "room_not_in_scope", "{reply}");
    let reply = conn.request("profile/set_wake", wake(ROOM, "none")).await;
    assert!(reply.get("result").is_some(), "{reply}");
    assert!(world.lists(AGENT_A, USER_A).1.is_some());
    // The profile's grants never moved.
    assert_eq!(world.rows()[0]["grants"]["send"], true);
    assert_eq!(world.rows()[0]["grants"]["draft"], false);
    world.shutdown().await;
}

// ---- the sweep, the order and the audit -----------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_removes_a_pool_accounts_orphan_lists_and_nothing_outside_the_pool() {
    let world = World::standard().await;
    world.enable().await;
    // What a create that stopped after its first step leaves, and an owner's
    // list on an account that is not in the pool.
    for (core, user) in [(AGENT_A, USER_A), (AGENT_B, USER_B)] {
        sync_app_settings(world.core(core), user, |values| {
            values
                .agent_accounts
                .wake_senders
                .insert(user.to_owned(), vec![USER_OWNER.to_owned()]);
        })
        .await;
    }
    // Take B out of the pool, keep A in.
    let mut config = world.config();
    config.pool.remove(AGENT_B);
    world
        .broker
        .enable_owner_surface(config)
        .await
        .expect("re-enable");
    assert!(world.lists(AGENT_A, USER_A).0.is_some());
    world.broker.sweep_owner_surface().await;
    assert_eq!(
        world.lists(AGENT_A, USER_A).0,
        None,
        "the orphan is removed"
    );
    assert!(
        world.lists(AGENT_B, USER_B).0.is_some(),
        "an account outside the pool is never touched"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_mutation_is_audited_before_and_after_the_effect() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    conn.request(
        "profile/set_senders",
        json!({"profile_id": id.as_str(), "senders": [USER_OWNER]}),
    )
    .await;
    // A refusal before the effect has a refusal line only.
    conn.request("profile/create", create_params("job-2")).await;

    let lines: Vec<_> = world
        .mutation_audit()
        .into_iter()
        .filter(|l| l["method"] == "profile/create" || l["method"] == "profile/set_senders")
        .collect();
    let outcomes: Vec<(&str, &str)> = lines
        .iter()
        .map(|l| {
            (
                l["method"].as_str().unwrap(),
                l["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("profile/create", "intent"),
            ("profile/create", "granted"),
            ("profile/set_senders", "intent"),
            ("profile/set_senders", "granted"),
        ],
        "{lines:?}"
    );
    assert_eq!(lines[0]["op"], lines[1]["op"], "tied by one op");
    assert_eq!(lines[0]["detail"]["label"], "job-1");
    assert_eq!(lines[0]["credential_id"], created.credential_id);
    assert!(lines[0]["peer"]["uid"].is_u64());
    assert!(
        world
            .audit()
            .iter()
            .any(|l| l["method"] == "profile/create" && l["reason"] == "slot_in_use"),
        "the refusal is in the other file"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mutation_that_cannot_be_audited_does_not_happen_but_revoke_does() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn.request("profile/create", create_params("job-1")).await;
    let id = profile_id(&made);
    let path = world.owner_dir().join("audit-mutations.jsonl");
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir(&path).expect("block the mutation audit");
    let reply = conn
        .request(
            "profile/set_senders",
            json!({"profile_id": id.as_str(), "senders": [USER_OWNER2]}),
        )
        .await;
    assert_eq!(reason(&reply), "audit_unavailable", "{reply}");
    assert_eq!(
        world.lists(AGENT_A, USER_A).0,
        Some(vec![USER_OWNER.to_owned()]),
        "nothing changed"
    );
    // Revoke is the emergency action.
    let reply = conn
        .request("profile/revoke", json!({"profile_id": id.as_str()}))
        .await;
    assert_eq!(reply["result"]["revoked"], true, "{reply}");
    assert!(world.rows().is_empty());
    world.shutdown().await;
}

// ---- rotation and the rate limit -------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn rotation_replaces_the_secret_closes_a_live_connection_and_is_audited() {
    let world = World::standard().await;
    world.broker.set_owner_clock_ms(1_000_000);
    let created = world.enable().await;
    let old_secret = secret_of(&created);
    let mut live = dispatcher(&created).await;
    let made = live.request("profile/create", create_params("job-1")).await;

    let rotated = world
        .broker
        .rotate_owner_credential()
        .await
        .expect("rotate");
    assert_ne!(rotated.credential_id, created.credential_id);
    assert_ne!(secret_of(&rotated), old_secret);

    // Advance the fake clock past the 60 s overlap window: now the old secret
    // stops working and the old live connection is closed on its next request.
    world.broker.set_owner_clock_ms(1_060_000);

    let mut stale = Conn::open(&created.socket_path).await;
    let reply = stale.hello(&created.credential_id, &old_secret).await;
    assert_eq!(reply["code"], "unauthorized", "{reply}");
    let mut fresh = dispatcher(&rotated).await;
    assert!(
        fresh
            .request("status", json!({}))
            .await
            .get("result")
            .is_some()
    );
    // A connection that was open is refused at its next request, then closed.
    let reply = live.read_json_after_request("status").await;
    assert_eq!(reply["reason"], "credential_rotated", "{reply}");
    assert!(live.read_json().await.is_none());
    // The profile it created stays.
    assert_eq!(world.rows().len(), 1);
    let _ = made;

    let rotations: Vec<_> = world
        .mutation_audit()
        .into_iter()
        .filter(|l| l["method"] == "owner/rotate")
        .collect();
    assert_eq!(rotations.len(), 2, "intent then granted: {rotations:?}");
    assert_eq!(rotations[1]["reason"], "credential_rotated");
    assert_eq!(
        rotations[1]["detail"]["old_credential_id"],
        created.credential_id
    );
    assert!(
        world
            .audit()
            .iter()
            .any(|l| l["reason"] == "credential_rotated" && l["outcome"] == "refused"),
        "the refused request on the old credential is audited"
    );
    world.shutdown().await;
}

impl Conn {
    async fn read_json_after_request(&mut self, method: &str) -> Value {
        self.request(method, json!({})).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sixty_first_request_in_a_minute_is_refused_and_history_survives() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    conn.request("profile/create", create_params("job-1")).await;
    // One create and fifty-nine reads fill the minute; the next is refused.
    let mut last = Value::Null;
    for _ in 0..60 {
        last = conn.request("status", json!({})).await;
    }
    assert_eq!(reason(&last), "rate_limited", "{last}");
    assert_eq!(last["error"]["code"], "busy");
    let refused = world
        .audit()
        .into_iter()
        .filter(|l| l["reason"] == "rate_limited")
        .count();
    assert_eq!(refused, 1, "a run of refusals is one audit line");
    // The day's mutations are untouched by however many reads were made.
    let create_lines = world
        .mutation_audit()
        .into_iter()
        .filter(|l| l["method"] == "profile/create")
        .count();
    assert_eq!(create_lines, 2);
    world.shutdown().await;
}

// ---- #2191: deferred decisions settled ---------------------------------------

fn mention_in(room_id: &str, event_id: &str) -> MentionCandidate {
    MentionCandidate {
        room_id: room_id.to_owned(),
        event_id: Some(event_id.to_owned()),
        sender: USER_OWNER.to_owned(),
        timestamp_ms: koushi_core::mention_feed::now_ms(),
        thread_root: None,
        kind: MentionKind::Mention,
        message_kind: None,
        mime_type: None,
        size_bytes: None,
        sender_device_id: None,
        sender_trust: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delegate_profile_gates_list_rooms_and_wait_for_mentions_to_owner_and_delegate_rooms() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    // Delegate profile for AGENT_A (joined to ROOM and ROOM2), gated to ROOM only.
    let reply = conn
        .request("profile/create", create_params("job-gate"))
        .await;
    assert!(reply.get("result").is_some(), "{reply}");
    let mut delegate_agent = Conn::agent(&socket_of(&reply)).await;

    // Record one mention outside the gate (ROOM2) first, then one inside (ROOM).
    let feed_a = world.feed(AGENT_A);
    feed_a.record(mention_in(ROOM2, "$outside-a")).await;
    feed_a.record(mention_in(ROOM, "$inside-a")).await;

    // list_rooms returns only owner ∩ delegate rooms.
    let listed = delegate_agent
        .call("list_rooms", json!({"account_id": AGENT_A}))
        .await;
    let room_ids: Vec<&str> = listed["result"]["structuredContent"]["rooms"]
        .as_array()
        .expect("rooms array")
        .iter()
        .filter_map(|r| r["room_id"].as_str())
        .collect();
    assert_eq!(room_ids, vec![ROOM], "delegate list_rooms: {listed}");

    // wait_for_mentions never surfaces a mention from ROOM2, even with limit=1
    // when ROOM2 precedes ROOM in the feed.
    let mentions = delegate_agent
        .call(
            "wait_for_mentions",
            json!({"account_id": AGENT_A, "timeout_ms": 0, "limit": 1}),
        )
        .await;
    let rows = mentions["result"]["structuredContent"]["mentions"]
        .as_array()
        .expect("mentions array");
    assert_eq!(rows.len(), 1, "delegate wait_for_mentions: {mentions}");
    assert_eq!(rows[0]["room_id"], ROOM);
    assert_eq!(rows[0]["event_id"], "$inside-a");
    let after_inside = mentions["result"]["structuredContent"]["cursor"]
        .as_str()
        .expect("cursor")
        .to_owned();

    // Another outside-gate mention never surfaces when polling from that cursor.
    feed_a.record(mention_in(ROOM2, "$outside-a-2")).await;
    let empty = delegate_agent
        .call(
            "wait_for_mentions",
            json!({"account_id": AGENT_A, "cursor": after_inside, "timeout_ms": 0, "limit": 10}),
        )
        .await;
    assert_eq!(
        empty["result"]["structuredContent"]["mentions"],
        json!([]),
        "outside-gate mention hidden: {empty}"
    );
    let after_skipped = empty["result"]["structuredContent"]["cursor"]
        .as_str()
        .expect("cursor after skipped")
        .to_owned();
    let seq_of = |cursor: &str| -> u64 {
        cursor
            .rsplit('.')
            .next()
            .and_then(|s| s.parse().ok())
            .expect("numeric cursor seq")
    };
    assert_ne!(
        after_skipped, after_inside,
        "cursor must advance past skipped $outside-a-2 row: {empty}"
    );
    assert!(
        seq_of(&after_skipped) > seq_of(&after_inside),
        "cursor seq must strictly increase past skipped row: {after_inside} -> {after_skipped}"
    );
    let still_empty = delegate_agent
        .call(
            "wait_for_mentions",
            json!({"account_id": AGENT_A, "cursor": after_skipped, "timeout_ms": 0, "limit": 10}),
        )
        .await;
    assert_eq!(
        still_empty["result"]["structuredContent"]["mentions"],
        json!([]),
        "second poll from advanced cursor stays empty: {still_empty}"
    );
    assert_eq!(
        still_empty["result"]["structuredContent"]["cursor"],
        json!(after_skipped),
        "cursor stays stable when no new rows arrived: {still_empty}"
    );

    // Owner ∩ delegate intersection: widen delegate_rooms to [ROOM, ROOM2], then
    // narrow owner's allowed_rooms to [ROOM2] — now only ROOM2 is visible.
    let id = profile_id(&reply);
    let widened = conn
        .request(
            "profile/set_rooms",
            json!({"profile_id": id.as_str(), "rooms": [ROOM, ROOM2]}),
        )
        .await;
    assert!(widened.get("result").is_some(), "{widened}");
    world
        .broker
        .set_allowed_rooms(
            &id,
            koushi_mcp_host::AllowedRooms {
                rooms: vec![ROOM2.to_owned()],
                spaces: Vec::new(),
            },
        )
        .await
        .expect("owner narrows allowed_rooms");
    let intersected = delegate_agent
        .call("list_rooms", json!({"account_id": AGENT_A}))
        .await;
    let intersected_ids: Vec<&str> = intersected["result"]["structuredContent"]["rooms"]
        .as_array()
        .expect("rooms array")
        .iter()
        .filter_map(|r| r["room_id"].as_str())
        .collect();
    assert_eq!(
        intersected_ids,
        vec![ROOM2],
        "owner ∩ delegate list_rooms: {intersected}"
    );

    // Non-delegate (owner-created) profile sees every joined room and every mention.
    support::apply_actions(
        world.core(AGENT_B),
        vec![koushi_state::AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![support::room(ROOM), support::room(ROOM2)],
        }],
    )
    .await;
    support::wait_for_room(world.core(AGENT_B), ROOM2).await;
    let feed_b = world.feed(AGENT_B);
    feed_b.record(mention_in(ROOM2, "$outside-b")).await;
    feed_b.record(mention_in(ROOM, "$inside-b")).await;

    let owner_socket = world.dir.path().join("owner-gate.sock");
    world
        .broker
        .create_profile_with_socket(
            &*world.accounts,
            "Owner profile",
            AGENT_B,
            ProfileGrants {
                read: true,
                ..ProfileGrants::default()
            },
            ProfileSocket {
                path: owner_socket.clone(),
                group: None,
            },
        )
        .await
        .expect("owner profile");
    let mut owner_agent = Conn::agent(&owner_socket).await;

    let owner_listed = owner_agent
        .call("list_rooms", json!({"account_id": AGENT_B}))
        .await;
    let mut owner_room_ids: Vec<&str> = owner_listed["result"]["structuredContent"]["rooms"]
        .as_array()
        .expect("rooms array")
        .iter()
        .filter_map(|r| r["room_id"].as_str())
        .collect();
    owner_room_ids.sort_unstable();
    assert_eq!(
        owner_room_ids,
        vec![ROOM2, ROOM],
        "owner profile list_rooms unchanged: {owner_listed}"
    );

    let owner_mentions = owner_agent
        .call(
            "wait_for_mentions",
            json!({"account_id": AGENT_B, "timeout_ms": 0, "limit": 10}),
        )
        .await;
    let owner_events: Vec<&str> = owner_mentions["result"]["structuredContent"]["mentions"]
        .as_array()
        .expect("mentions array")
        .iter()
        .filter_map(|m| m["event_id"].as_str())
        .collect();
    assert_eq!(
        owner_events,
        vec!["$outside-b", "$inside-b"],
        "owner profile wait_for_mentions unchanged: {owner_mentions}"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rate_limit_is_shared_across_connections_for_one_credential() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn_a = dispatcher(&created).await;
    let mut conn_b = dispatcher(&created).await;
    for _ in 0..30 {
        let reply = conn_a.request("status", json!({})).await;
        assert!(reply.get("result").is_some(), "conn_a: {reply}");
    }
    for _ in 0..30 {
        let reply = conn_b.request("status", json!({})).await;
        assert!(reply.get("result").is_some(), "conn_b: {reply}");
    }
    // The 61st request across the same credential is refused even on a second connection.
    let over = conn_b.request("status", json!({})).await;
    assert_eq!(reason(&over), "rate_limited", "{over}");
    assert_eq!(over["error"]["code"], "busy");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_keeps_the_previous_secret_valid_during_the_overlap_window() {
    let world = World::standard().await;
    world.broker.set_owner_clock_ms(2_000_000);
    let created = world.enable().await;
    let old_secret = secret_of(&created);
    let mut live = dispatcher(&created).await;

    let rotated = world
        .broker
        .rotate_owner_credential()
        .await
        .expect("rotate");
    assert_ne!(rotated.credential_id, created.credential_id);

    // At +59.999 s (still inside the 60 s overlap), an existing connection on
    // the previous credential is not cut off, and a new connection with the old
    // secret still authenticates alongside the new secret.
    world.broker.set_owner_clock_ms(2_059_999);
    let reply = live.request("status", json!({})).await;
    assert!(
        reply.get("result").is_some(),
        "live connection stays valid during 60s overlap: {reply}"
    );
    let mut overlap = Conn::open(&created.socket_path).await;
    let hello = overlap.hello(&created.credential_id, &old_secret).await;
    assert_eq!(
        hello["type"], "hello_ok",
        "old secret stays valid during 60s overlap: {hello}"
    );
    let mut fresh = dispatcher(&rotated).await;
    assert!(
        fresh
            .request("status", json!({}))
            .await
            .get("result")
            .is_some()
    );

    // At +60.000 s the overlap has expired: old secret is refused on hello and
    // existing connections on it end with `credential_rotated`, while the new
    // credential keeps working.
    world.broker.set_owner_clock_ms(2_060_000);
    let mut expired = Conn::open(&created.socket_path).await;
    let refused = expired.hello(&created.credential_id, &old_secret).await;
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    let closed = live.request("status", json!({})).await;
    assert_eq!(closed["reason"], "credential_rotated", "{closed}");
    assert!(live.read_json().await.is_none());
    assert!(
        fresh
            .request("status", json!({}))
            .await
            .get("result")
            .is_some()
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_revoke_writes_a_tombstone_blocking_recreation_of_the_same_label() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn
        .request("profile/create", create_params("job-tomb"))
        .await;
    assert!(made.get("result").is_some(), "{made}");
    let id = profile_id(&made);

    let revoked = conn
        .request("profile/revoke", json!({"profile_id": id.as_str()}))
        .await;
    assert_eq!(revoked["result"]["revoked"], true, "{revoked}");
    assert_eq!(revoked["result"]["tombstone_written"], true, "{revoked}");

    // profile/list exposes the tombstone.
    let listed = conn.request("profile/list", json!({})).await;
    let tombstones = listed["result"]["tombstones"]
        .as_array()
        .expect("tombstones array");
    assert_eq!(tombstones.len(), 1, "{listed}");
    assert_eq!(listed["result"]["tombstones_total"], 1, "{listed}");
    assert_eq!(listed["result"]["tombstones_truncated"], false, "{listed}");
    assert_eq!(tombstones[0]["label"], "job-tomb");
    assert_eq!(tombstones[0]["revoked_by"], "delegate");

    // Recreating with the same label is refused by the revocation tombstone,
    // even after re-enabling the surface.
    let retry = conn
        .request("profile/create", create_params("job-tomb"))
        .await;
    assert_eq!(reason(&retry), "label_revoked", "{retry}");
    world.enable().await;
    let retry_after_reenable = conn
        .request("profile/create", create_params("job-tomb"))
        .await;
    assert_eq!(
        reason(&retry_after_reenable),
        "label_revoked",
        "{retry_after_reenable}"
    );

    // The dispatcher has no socket method to clear a tombstone.
    let denied = conn
        .request("profile/clear_tombstone", json!({"label": "job-tomb"}))
        .await;
    assert_eq!(reason(&denied), "not_in_owner_surface", "{denied}");

    // A fresh label on the same slot still succeeds.
    let fresh = conn
        .request("profile/create", create_params("job-fresh"))
        .await;
    assert!(fresh.get("result").is_some(), "{fresh}");
    let fresh_id = profile_id(&fresh);
    conn.request("profile/revoke", json!({"profile_id": fresh_id.as_str()}))
        .await;

    // Only the owner path clears a tombstone, audited as `owner/clear_tombstone`.
    assert!(
        world
            .broker
            .clear_owner_tombstone("job-tomb")
            .await
            .expect("clear tombstone")
    );
    assert!(
        !world
            .broker
            .clear_owner_tombstone("job-tomb")
            .await
            .expect("idempotent clear")
    );
    let recreated = conn
        .request("profile/create", create_params("job-tomb"))
        .await;
    assert!(recreated.get("result").is_some(), "{recreated}");
    let methods: Vec<_> = world
        .mutation_audit()
        .iter()
        .map(|l| l["method"].clone())
        .collect();
    assert!(
        methods.contains(&json!("owner/clear_tombstone")),
        "{methods:?}"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tombstone_blocks_recreation_when_label_has_trailing_control_or_zero_width_chars() {
    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;

    for raw_label in ["job\u{7}", "\u{200B} job-zw"] {
        let made = conn
            .request("profile/create", create_params(raw_label))
            .await;
        assert!(made.get("result").is_some(), "create {raw_label:?}: {made}");
        let id = profile_id(&made);

        let revoked = conn
            .request("profile/revoke", json!({"profile_id": id.as_str()}))
            .await;
        assert_eq!(
            revoked["result"]["revoked"], true,
            "revoke {raw_label:?}: {revoked}"
        );

        let retry = conn
            .request("profile/create", create_params(raw_label))
            .await;
        assert_eq!(
            reason(&retry),
            "label_revoked",
            "recreate {raw_label:?} must hit tombstone: {retry}"
        );

        assert!(
            world
                .broker
                .clear_owner_tombstone(raw_label)
                .await
                .expect("clear tombstone"),
            "owner clear must match canonical form of {raw_label:?}"
        );
        let recreated = conn
            .request("profile/create", create_params(raw_label))
            .await;
        assert!(
            recreated.get("result").is_some(),
            "recreate after owner clear {raw_label:?}: {recreated}"
        );
        let id2 = profile_id(&recreated);
        let _ = conn
            .request("profile/revoke", json!({"profile_id": id2.as_str()}))
            .await;
    }

    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_overlap_shares_one_rate_limit_budget() {
    let world = World::standard().await;
    world.broker.set_owner_clock_ms(3_000_000);
    let created = world.enable().await;
    let mut old_conn = dispatcher(&created).await;
    for _ in 0..30 {
        let reply = old_conn.request("status", json!({})).await;
        assert!(reply.get("result").is_some(), "before rotate: {reply}");
    }

    let rotated = world
        .broker
        .rotate_owner_credential()
        .await
        .expect("rotate");
    let mut new_conn = dispatcher(&rotated).await;

    // During the 60 s overlap, old and new credentials share the remaining 30
    // requests of the single 60 req/min budget (not 60 + 60 = 120).
    world.broker.set_owner_clock_ms(3_010_000);
    for _ in 0..15 {
        let reply = old_conn.request("status", json!({})).await;
        assert!(reply.get("result").is_some(), "old during overlap: {reply}");
    }
    for _ in 0..15 {
        let reply = new_conn.request("status", json!({})).await;
        assert!(reply.get("result").is_some(), "new during overlap: {reply}");
    }
    let over_new = new_conn.request("status", json!({})).await;
    assert_eq!(reason(&over_new), "rate_limited", "{over_new}");
    let over_old = old_conn.request("status", json!({})).await;
    assert_eq!(reason(&over_old), "rate_limited", "{over_old}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_revoke_reports_tombstone_write_failure_in_result_and_audit() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::standard().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    let made = conn
        .request("profile/create", create_params("job-unwritable-tomb"))
        .await;
    assert!(made.get("result").is_some(), "{made}");
    let id = profile_id(&made);

    // Make `<data_dir>/mcp/owner` read-only so `scope.json` can still be read
    // (`enabled_scope` succeeds) while `record_tombstone` cannot replace it,
    // leaving `owner_dir` (and its audit file) writable.
    let scope_dir = world.data.join("mcp").join("owner");
    std::fs::set_permissions(&scope_dir, std::fs::Permissions::from_mode(0o500))
        .expect("chmod scope_dir read-only");

    let revoked = conn
        .request("profile/revoke", json!({"profile_id": id.as_str()}))
        .await;

    // Restore permissions immediately so cleanup never fails even on panic.
    std::fs::set_permissions(&scope_dir, std::fs::Permissions::from_mode(0o700))
        .expect("restore scope_dir permissions");

    assert_eq!(revoked["result"]["revoked"], true, "{revoked}");
    assert_eq!(
        revoked["result"]["tombstone_written"], false,
        "partial tombstone failure must be reported in the reply: {revoked}"
    );
    assert!(
        world.rows().is_empty(),
        "emergency revoke still removed row"
    );
    assert!(
        world
            .mutation_audit()
            .iter()
            .any(|l| l["reason"] == "tombstone_unwritable" && l["outcome"] == "failed"),
        "tombstone write failure must be audited: {:?}",
        world.mutation_audit()
    );
    world.shutdown().await;
}
