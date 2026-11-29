//! The owner surface's perimeter (owner-surface design, stage 2): a second
//! socket with its own hello, a closed two-request set, a delegate credential,
//! an audit of every request, and off by default.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode};
use koushi_mcp_host::{
    BridgeAccount, BridgeAccounts, CreatedOwnerSurface, OwnerSurfaceConfig, OwnerSurfaceError,
    ProfileGrants, ProfileSocket,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const OWNER: &str = "account:@owner:example.invalid";
const AGENT_A: &str = "account:@agent-a:example.invalid";
const ROOM: &str = "!room:example.invalid";

struct Accounts {
    cores: Vec<(String, Arc<CoreRuntime>)>,
    media: PathBuf,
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
}

struct World {
    dir: tempfile::TempDir,
    data: PathBuf,
    accounts: Arc<Accounts>,
    broker: Arc<ConsentBroker>,
    bridge: koushi_mcp_host::BridgeHandle,
}

impl World {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        // Short, so `owner.sock` fits `sun_path` on macOS.
        let data = dir.path().join("app");
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let mut cores = Vec::new();
        for (index, (id, agent)) in [(OWNER, false), (AGENT_A, true)].into_iter().enumerate() {
            let core = Arc::new(CoreRuntime::start_with_data_dir(
                dir.path().join(format!("core-{index}")),
            ));
            let user = id.strip_prefix("account:").expect("account id");
            support::sign_in_as(&core, user).await;
            if agent {
                support::mark_agent_account(&core, user).await;
                support::apply_actions(
                    &core,
                    vec![koushi_state::AppAction::RoomListUpdated {
                        spaces: Vec::new(),
                        rooms: vec![support::room(ROOM)],
                    }],
                )
                .await;
                support::wait_for_room(&core, ROOM).await;
            }
            cores.push((id.to_owned(), core));
        }
        let accounts = Arc::new(Accounts { cores, media });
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

    fn owner_dir(&self) -> PathBuf {
        self.data.join("mcp").join("owner")
    }

    fn config(&self) -> OwnerSurfaceConfig {
        OwnerSurfaceConfig {
            pool: BTreeMap::from([(AGENT_A.to_owned(), vec![ROOM.to_owned()])]),
            ..OwnerSurfaceConfig::default()
        }
    }

    async fn enable(&self) -> CreatedOwnerSurface {
        self.broker
            .enable_owner_surface(self.config())
            .await
            .expect("enable")
    }

    fn audit(&self) -> Vec<Value> {
        read_lines(&self.owner_dir().join("audit.jsonl"))
    }

    fn mutation_audit(&self) -> Vec<Value> {
        read_lines(&self.owner_dir().join("audit-mutations.jsonl"))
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
        let read = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut line))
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

#[tokio::test(flavor = "multi_thread")]
async fn off_by_default_nothing_exists_and_nothing_listens() {
    let world = World::start().await;
    assert!(
        !world.owner_dir().exists(),
        "a bridge that never enabled the surface creates no owner directory"
    );
    assert!(
        UnixStream::connect(world.owner_dir().join("owner.sock"))
            .await
            .is_err()
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_the_pool_its_joined_rooms_and_nothing_secret() {
    let world = World::start().await;
    let created = world.enable().await;
    let mode = |path: &Path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&created.socket_path), 0o600);
    assert_eq!(mode(&created.secret_path), 0o600);
    assert!(
        !world.data.join("mcp").join("profiles.json").exists(),
        "enabling creates no profile"
    );

    let mut conn = dispatcher(&created).await;
    let reply = conn.request("status", json!({})).await;
    let result = &reply["result"];
    assert_eq!(result["enabled"], true, "{reply}");
    assert_eq!(result["pool"][0]["account_id"], AGENT_A);
    assert_eq!(result["pool"][0]["joined_rooms"], json!([ROOM]));
    assert!(result["templates"]["worker"]["read"].as_bool().unwrap());
    let text = reply.to_string();
    assert!(
        !text.contains(&secret_of(&created)),
        "no secret in a status"
    );

    let audit = world.audit();
    let granted = audit
        .iter()
        .find(|line| line["method"] == "status")
        .expect("status audited");
    assert_eq!(granted["outcome"], "granted");
    assert_eq!(granted["credential_id"], created.credential_id);
    assert!(granted["peer"]["uid"].is_u64());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_profile_cannot_reach_the_owner_surface() {
    let world = World::start().await;
    let created = world.enable().await;
    let agents = world.dir.path().join("a");
    world
        .broker
        .create_profile_with_socket(
            &*world.accounts,
            "Container",
            AGENT_A,
            ProfileGrants {
                read: true,
                ..ProfileGrants::default()
            },
            ProfileSocket {
                path: agents.join("p.sock"),
                group: None,
            },
        )
        .await
        .expect("profile");

    // The owner path with an agent's hello (a profile id and secret): refused.
    let mut conn = Conn::open(&created.socket_path).await;
    conn.send_raw(
        &json!({"type": "hello", "protocol": 2, "token": "",
            "client": {"name": "container-plugin", "version": "1.0.0"},
            "profile": {"id": "prof_x", "secret": "s"}})
        .to_string(),
    )
    .await;
    let reply = conn.read_json().await.expect("a refusal");
    assert_eq!(reply["code"], "unauthorized", "{reply}");

    // The owner method names on the profile's own socket: unsupported.
    let mut profile = Conn::open(&agents.join("p.sock")).await;
    profile
        .send_raw(
            &json!({"type": "hello", "protocol": 2, "token": "",
                "client": {"name": "container-plugin", "version": "1.0.0"}})
            .to_string(),
        )
        .await;
    assert_eq!(
        profile.read_json().await.expect("hello")["type"],
        "hello_ok"
    );
    for method in ["profile/list", "profile/create", "owner/status"] {
        let reply = profile.request(method, json!({})).await;
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("unsupported bridge method"),
            "{method}: {reply}"
        );
    }
    // The delegate credential in an agent hello is not a credential there.
    let mut conn = Conn::open(&agents.join("p.sock")).await;
    let reply = conn
        .hello(&created.credential_id, &secret_of(&created))
        .await;
    assert_eq!(reply["type"], "error", "{reply}");

    assert!(
        world
            .audit()
            .iter()
            .any(|line| line["outcome"] == "refused"),
        "the refused hello on the owner path is audited"
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_secret_is_refused_audited_and_looks_like_an_unknown_id() {
    let world = World::start().await;
    let created = world.enable().await;
    let mut wrong_secret = Conn::open(&created.socket_path).await;
    let first = wrong_secret
        .hello(&created.credential_id, "not-the-secret")
        .await;
    let mut unknown_id = Conn::open(&created.socket_path).await;
    let second = unknown_id.hello("dlg_unknown", &secret_of(&created)).await;
    assert_eq!(first["code"], "unauthorized");
    assert_eq!(first, second, "one outcome, whichever half was wrong");
    assert!(
        wrong_secret.read_json().await.is_none(),
        "the connection is closed"
    );

    let refused: Vec<_> = world
        .audit()
        .into_iter()
        .filter(|l| l["outcome"] == "refused")
        .collect();
    assert_eq!(refused.len(), 2, "{refused:?}");
    assert!(refused.iter().all(|line| line["credential_id"].is_null()));
    assert!(
        refused
            .iter()
            .all(|line| line["reason"] == "bad_credential")
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_request_name_is_refused_by_name_and_changes_nothing() {
    let world = World::start().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    for method in [
        "profile/set_grants",
        "profile/set_budget",
        "settings/update",
        "tools/call",
        "controller/narrow",
    ] {
        let reply = conn.request(method, json!({})).await;
        assert_eq!(
            reply["error"]["reason"], "not_in_owner_surface",
            "{method}: {reply}"
        );
        let line = world
            .audit()
            .into_iter()
            .rev()
            .find(|l| l["method"] == method)
            .expect("audited");
        assert_eq!(line["outcome"], "refused");
        assert_eq!(line["reason"], "not_in_owner_surface");
    }
    // A frame that is not a request at all closes nothing and is audited.
    conn.send_raw(r#"{"type":"subscribe"}"#).await;
    let reply = conn.read_json().await.expect("a refusal");
    assert_eq!(reply["error"]["reason"], "unparseable_frame", "{reply}");
    // A field the request does not list.
    let reply = conn.request("status", json!({"account_id": OWNER})).await;
    assert_eq!(reply["error"]["reason"], "unknown_field", "{reply}");
    assert!(!world.data.join("mcp").join("profiles.json").exists());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_list_names_only_what_the_dispatcher_created() {
    let world = World::start().await;
    let created = world.enable().await;
    world
        .broker
        .create_profile_with_socket(
            &*world.accounts,
            "Owner made",
            AGENT_A,
            ProfileGrants {
                read: true,
                ..ProfileGrants::default()
            },
            ProfileSocket {
                path: world.dir.path().join("a").join("o.sock"),
                group: None,
            },
        )
        .await
        .expect("owner profile");
    let mut conn = dispatcher(&created).await;
    let reply = conn.request("profile/list", json!({})).await;
    assert_eq!(reply["result"]["profiles"], json!([]), "{reply}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disabling_unbinds_the_socket_and_a_running_client_gets_a_closed_error() {
    let world = World::start().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    assert!(world.broker.disable_owner_surface().await.expect("disable"));

    let reply = conn.read_json().await.expect("a final error, not a hang");
    assert_eq!(reply["code"], "unauthorized");
    assert_eq!(reply["reason"], "surface_off", "{reply}");
    assert!(conn.read_json().await.is_none(), "then the connection ends");
    assert!(!created.socket_path.exists());
    assert!(UnixStream::connect(&created.socket_path).await.is_err());
    assert!(
        created.secret_path.exists(),
        "the credential is kept so that on is one step"
    );

    let methods: Vec<_> = world
        .mutation_audit()
        .iter()
        .map(|l| l["method"].clone())
        .collect();
    assert!(
        methods.contains(&json!("owner/enable")) && methods.contains(&json!("owner/disable")),
        "{methods:?}"
    );

    let again = world.enable().await;
    assert_eq!(again.credential_id, created.credential_id);
    assert_eq!(
        dispatcher(&again).await.request("status", json!({})).await["result"]["enabled"],
        true
    );
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_overlong_socket_path_is_refused_at_enable_with_nothing_created() {
    let world = World::start().await;
    let long = world.dir.path().join("d".repeat(120));
    let mut config = world.config();
    config.owner_dir = Some(long.clone());
    let error = world
        .broker
        .enable_owner_surface(config)
        .await
        .expect_err("too long");
    assert!(
        matches!(error, OwnerSurfaceError::SocketPathTooLong { .. }),
        "{error:?}"
    );
    assert!(!long.exists() && !world.owner_dir().exists());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_cannot_be_audited_is_refused() {
    let world = World::start().await;
    let created = world.enable().await;
    let mut conn = dispatcher(&created).await;
    // The audit path is a directory: nothing can be appended to it.
    let path = world.owner_dir().join("audit.jsonl");
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir(&path).expect("block the audit file");
    let reply = conn.request("status", json!({})).await;
    assert_eq!(reply["error"]["reason"], "audit_unavailable", "{reply}");
    assert!(reply.get("result").is_none());
    world.shutdown().await;
}
