//! One socket per profile (#2156): the file a host bind-mounts into an agent's
//! container. A connection on it is that profile, with no token and no secret,
//! and it reaches nothing else.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode, ProfileId};
use koushi_mcp_host::{
    BridgeAccount, BridgeAccounts, CreatedProfile, ProfileError, ProfileGrants, ProfileSocket,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const OWNER: &str = "account:@owner:example.invalid";
const AGENT_A: &str = "account:@agent-a:example.invalid";
const AGENT_B: &str = "account:@agent-b:example.invalid";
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
        let data = dir.path().join("app");
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let mut cores = Vec::new();
        for (index, (id, agent)) in [(OWNER, false), (AGENT_A, true), (AGENT_B, true)]
            .into_iter()
            .enumerate()
        {
            let core = Arc::new(CoreRuntime::start_with_data_dir(
                dir.path().join(format!("core-{index}")),
            ));
            let user = id.strip_prefix("account:").expect("account id");
            support::sign_in_as(&core, user).await;
            if agent {
                support::mark_agent_account(&core, user).await;
            }
            support::apply_actions(
                &core,
                vec![koushi_state::AppAction::RoomListUpdated {
                    spaces: Vec::new(),
                    rooms: vec![support::room(ROOM)],
                }],
            )
            .await;
            support::wait_for_room(&core, ROOM).await;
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

    fn socket(&self, name: &str) -> PathBuf {
        self.dir.path().join("agents").join(name)
    }

    async fn create_on(
        &self,
        account: &str,
        socket: ProfileSocket,
    ) -> Result<CreatedProfile, ProfileError> {
        self.broker
            .create_profile_with_socket(
                &*self.accounts,
                "Container",
                account,
                ProfileGrants {
                    read: true,
                    ..ProfileGrants::default()
                },
                socket,
            )
            .await
    }

    async fn shutdown(self) {
        self.bridge.shutdown().await;
    }
}

fn own(path: PathBuf) -> ProfileSocket {
    ProfileSocket { path, group: None }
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

    async fn read_raw(&mut self) -> Option<String> {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(10), self.reader.read_line(&mut line))
            .await
            .expect("bounded read")
            .expect("read");
        (read > 0).then(|| line.trim_end().to_owned())
    }

    /// The container's hello: protocol 2, no token, no secret.
    async fn hello(&mut self, extra: Value) -> Value {
        let mut hello = json!({
            "type": "hello", "protocol": 2, "token": "",
            "client": {"name": "container-plugin", "version": "1.0.0"},
        });
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            hello[key] = value;
        }
        self.send_raw(&hello.to_string()).await;
        let line = self.read_raw().await.expect("a reply");
        serde_json::from_str(&line).expect("json")
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.next_id += 1;
        self.send_raw(
            &json!({"type":"request","id":self.next_id,"method":"tools/call",
                "params":{"name": tool, "arguments": arguments}})
            .to_string(),
        )
        .await;
        let line = self.read_raw().await.expect("a response");
        serde_json::from_str(&line).expect("json")
    }
}

fn structured(reply: &Value) -> &Value {
    &reply["result"]["structuredContent"]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_profile_socket_is_that_profile_and_reaches_nothing_else() {
    let world = World::start().await;
    let path = world.socket("a.sock");
    let created = world
        .create_on(AGENT_A, own(path.clone()))
        .await
        .expect("created");
    assert_eq!(created.socket_path.as_deref(), Some(path.as_path()));
    assert!(
        path.exists(),
        "the host bound the socket before create returned"
    );
    // The shared socket's secret never existed for this profile.
    assert!(!created.secret_path.exists());

    let mut conn = Conn::open(&path).await;
    let reply = conn.hello(json!({})).await;
    assert_eq!(reply["type"], "hello_ok", "{reply}");

    // It is the bound account, with the profile's grants, and no other id.
    let listed = conn.call("list_accounts", json!({})).await;
    let accounts = structured(&listed)["accounts"]
        .as_array()
        .expect("accounts");
    assert_eq!(accounts.len(), 1, "{listed}");
    assert_eq!(accounts[0]["account_id"], AGENT_A);
    assert_eq!(accounts[0]["permissions"]["read"], true);
    assert_eq!(accounts[0]["permissions"]["send"], false);

    // Another agent and the owner's account are not reachable, and the answer
    // does not say whether they exist.
    for foreign in [AGENT_B, OWNER, "account:@nobody:example.invalid"] {
        let reply = conn
            .call("list_rooms", json!({"account_id": foreign}))
            .await;
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_eq!(
            structured(&reply)["error"]["reason"],
            "profile_account",
            "{foreign}"
        );
    }
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn naming_another_profile_in_hello_does_not_become_that_profile() {
    let world = World::start().await;
    let a = world
        .create_on(AGENT_A, own(world.socket("a.sock")))
        .await
        .expect("a");
    let b = world
        .create_on(AGENT_B, own(world.socket("b.sock")))
        .await
        .expect("b");
    let a_path = a.socket_path.clone().expect("path");

    // B's id on A's socket, with and without a secret, and a controller
    // credential: each is refused and the host closes.
    for extra in [
        json!({"profile": {"id": b.profile_id.as_str(), "secret": "x"}}),
        json!({"profile": {"id": b.profile_id.as_str(), "secret": ""}}),
        json!({"controller": {"id": "ctrl_x", "secret": "x"}}),
    ] {
        let mut conn = Conn::open(&a_path).await;
        let reply = conn.hello(extra.clone()).await;
        assert_eq!(reply["type"], "error", "{extra}: {reply}");
        assert_eq!(reply["code"], "unauthorized");
        assert_eq!(reply["reason"], "profile_socket");
        assert!(conn.read_raw().await.is_none(), "the host closes after it");
    }

    // The right id (its own) is accepted, and the connection is A's.
    let mut conn = Conn::open(&a_path).await;
    let reply = conn
        .hello(json!({"profile": {"id": a.profile_id.as_str(), "secret": "ignored"}}))
        .await;
    assert_eq!(reply["type"], "hello_ok", "{reply}");
    let listed = conn.call("list_accounts", json!({})).await;
    assert_eq!(structured(&listed)["accounts"][0]["account_id"], AGENT_A);

    // A protocol 1 hello is not served on a profile socket at all.
    let mut legacy = Conn::open(&a_path).await;
    legacy
        .send_raw(
            &json!({"type":"hello","protocol":1,"token":"",
                "client":{"name":"x","version":"1"}})
            .to_string(),
        )
        .await;
    let refusal: Value = serde_json::from_str(&legacy.read_raw().await.expect("reply")).unwrap();
    assert_eq!(refusal["type"], "error", "{refusal}");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_profile_cannot_be_reached_through_the_shared_socket() {
    let world = World::start().await;
    let created = world
        .create_on(AGENT_A, own(world.socket("a.sock")))
        .await
        .expect("created");
    // The shared socket still wants a token plus the secret, and there is no
    // secret to present: nothing was ever written for this profile.
    let endpoint =
        koushi_mcp::endpoint::read(&world.data.join("mcp/endpoint.json")).expect("endpoint file");
    let mut conn = Conn::open(Path::new(&endpoint.endpoint)).await;
    let reply = conn
        .hello(json!({
            "token": endpoint.token,
            "profile": {"id": created.profile_id.as_str(), "secret": ""},
        }))
        .await;
    assert_eq!(reply["type"], "error", "{reply}");
    assert_eq!(reply["reason"], "profile_secret");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_socket_file_mode_is_as_configured() {
    let world = World::start().await;
    let owner_only = world
        .create_on(AGENT_A, own(world.socket("owner.sock")))
        .await
        .expect("owner-only");
    let path = owner_only.socket_path.expect("path");
    let metadata = std::fs::symlink_metadata(&path).expect("metadata");
    assert!(metadata.file_type().is_socket());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

    // A group the owner names: 0660 and that group. The test uses the group
    // the directory already has, which any user may chown to.
    let gid = std::fs::metadata(world.dir.path()).expect("dir").gid();
    let grouped = world
        .create_on(
            AGENT_B,
            ProfileSocket {
                path: world.socket("group.sock"),
                group: Some(gid),
            },
        )
        .await
        .expect("grouped");
    let metadata = std::fs::symlink_metadata(grouped.socket_path.expect("path")).expect("meta");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o660);
    assert_eq!(metadata.gid(), gid);
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_a_profile_removes_its_socket_and_closes_open_connections() {
    let world = World::start().await;
    let created = world
        .create_on(AGENT_A, own(world.socket("a.sock")))
        .await
        .expect("created");
    let path = created.socket_path.clone().expect("path");
    let mut conn = Conn::open(&path).await;
    assert_eq!(conn.hello(json!({})).await["type"], "hello_ok");

    assert!(
        world
            .broker
            .revoke_profile(&created.profile_id)
            .await
            .expect("revoked")
    );
    assert!(
        !path.exists(),
        "the socket file is gone when revoke returns"
    );
    assert!(
        conn.read_raw().await.is_none(),
        "the open connection was closed"
    );
    assert!(UnixStream::connect(&path).await.is_err());
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_path_is_refused_when_it_is_unsafe_or_taken() {
    let world = World::start().await;
    world
        .create_on(AGENT_A, own(world.socket("a.sock")))
        .await
        .expect("first");
    // Taken by another profile.
    assert_eq!(
        world
            .create_on(AGENT_B, own(world.socket("a.sock")))
            .await
            .unwrap_err(),
        ProfileError::SocketPathInUse
    );
    // Relative, or the shared socket itself.
    for bad in [
        PathBuf::from("relative.sock"),
        world.data.join("mcp/mcp.sock"),
    ] {
        assert_eq!(
            world.create_on(AGENT_B, own(bad)).await.unwrap_err(),
            ProfileError::InvalidSocketPath
        );
    }
    // An existing file that is not a socket is never replaced.
    let file = world.socket("file");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "mine").unwrap();
    assert!(world.create_on(AGENT_B, own(file.clone())).await.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
    let _ = ProfileId::parse("prof_00000000000000000000000000000000");
    world.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_launcher_needs_only_the_socket_path() {
    let world = World::start().await;
    let created = world
        .create_on(AGENT_A, own(world.socket("a.sock")))
        .await
        .expect("created");
    let path = created.socket_path.expect("path");
    // No endpoint file, no token, no secret: this is all a container holds.
    let mut client = koushi_mcp::ipc::connect_profile_socket(
        &path,
        koushi_mcp::wire::ClientInfo {
            name: "container-plugin".to_owned(),
            version: "1.0.0".to_owned(),
        },
    )
    .await
    .expect("connects");
    let listed = client
        .call(
            "tools/call",
            json!({"name": "list_accounts", "arguments": {}}),
        )
        .await
        .expect("call");
    assert_eq!(
        listed["structuredContent"]["accounts"][0]["account_id"],
        AGENT_A
    );
    world.shutdown().await;
}
