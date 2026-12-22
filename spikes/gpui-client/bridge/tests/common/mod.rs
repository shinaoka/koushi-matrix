//! Shared harness for the tests against the disposable local homeserver.
//!
//! Every test signs in a fresh viewer account created by
//! `node scripts/sandbox.mjs viewer NAME --root=ROOT`, so tests never see each
//! other's rooms or messages. `KOUSHI_GPUI_SANDBOX` names ROOT (the directory
//! `sandbox.mjs serve --root=ROOT` runs in).
#![allow(dead_code)]

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use futures_channel::mpsc::UnboundedReceiver;
use koushi_gpui_bridge::{
    Bridge, BridgeMsg, account_key,
    protocol::{
        CoreCommand, RequestId, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::{
        AppState, ComposerDocument, SecureBackupSetupState, SessionState, VerificationAccountKind,
    },
    timeline::{ListOp, TimelineModel},
};

pub const WAIT: Duration = Duration::from_secs(60);

pub struct Login {
    pub homeserver: String,
    pub username: String,
    pub password: String,
}

/// A recovery key. It never reaches a log or an assertion message.
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

pub fn sandbox_root() -> PathBuf {
    std::env::var_os("KOUSHI_GPUI_SANDBOX")
        .map(PathBuf::from)
        .or_else(|| {
            let login = std::env::var_os("KOUSHI_GPUI_LOGIN")?;
            Path::new(&login).parent().map(Path::to_path_buf)
        })
        .expect("set KOUSHI_GPUI_SANDBOX to the root of `sandbox.mjs serve --root=ROOT`")
}

fn read_login(path: &Path) -> Login {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let field = |name: &str| value[name].as_str().unwrap().to_owned();
    Login {
        homeserver: field("homeserver"),
        username: field("username"),
        password: field("password"),
    }
}

/// Registers a new viewer who is in every seeded room. `viewer` rewrites the
/// sandbox state file, so concurrent callers are serialised.
pub fn fresh_viewer(tag: &str) -> Login {
    static SERIAL: Mutex<()> = Mutex::new(());
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let root = sandbox_root();
    let name = format!(
        "{tag}-{}-{}",
        std::process::id() % 100_000,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let output = Command::new("node")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .args(["scripts/sandbox.mjs", "viewer", &name])
        .arg(format!("--root={}", root.display()))
        .output()
        .expect("node is needed to create a viewer");
    assert!(
        output.status.success(),
        "sandbox viewer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    read_login(&root.join(format!("{name}.json")))
}

/// The user ids of the sandbox's seeded members, in order.
pub fn member_ids() -> Vec<String> {
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox_root().join("state.json")).unwrap())
            .unwrap();
    state["userIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_owned())
        .collect()
}

/// A scratch data directory removed when dropped.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "koushi-gpui-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One timeline the client follows, and a shadow of the renderer's list length
/// driven only by the list operations.
pub struct View {
    pub model: TimelineModel,
    pub rows: usize,
}

pub struct Client {
    pub bridge: Bridge,
    rx: UnboundedReceiver<BridgeMsg>,
    pub views: HashMap<TimelineKey, View>,
    /// Timeline events that arrived, by variant name, with their arrival time.
    pub trace: Vec<(Instant, String)>,
    /// Failures a test expects (a wrong passphrase, say); they are kept here
    /// instead of ending the test.
    pub expect_failures: bool,
    pub failures: Vec<String>,
}

impl Client {
    pub fn start(dir: &Path) -> Self {
        let (bridge, rx) = Bridge::start(dir.to_owned()).unwrap();
        Self::over(bridge, rx)
    }

    pub fn over(bridge: Bridge, rx: UnboundedReceiver<BridgeMsg>) -> Self {
        Self {
            bridge,
            rx,
            views: HashMap::new(),
            trace: Vec::new(),
            expect_failures: false,
            failures: Vec::new(),
        }
    }

    pub fn pump(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                BridgeMsg::Timeline(event) => {
                    let text = format!("{event:?}");
                    if std::env::var_os("TRACE").is_some() {
                        eprintln!("  {text}");
                    }
                    let name = text
                        .split(|c: char| !c.is_alphanumeric())
                        .next()
                        .unwrap_or_default();
                    self.trace.push((Instant::now(), name.to_owned()));
                    for view in self.views.values_mut() {
                        for op in view.model.apply(&event) {
                            match op {
                                ListOp::Reset(n) => view.rows = n,
                                ListOp::Splice { old, new } => {
                                    view.rows = view.rows - old.len() + new
                                }
                                ListOp::Remeasure(range) => assert!(range.end <= view.rows),
                            }
                        }
                        assert_eq!(
                            view.rows,
                            view.model.items.len(),
                            "list ops drifted from the items"
                        );
                        assert!(!view.model.needs_replay);
                    }
                }
                BridgeMsg::Failed { failure, .. } if self.expect_failures => {
                    self.failures.push(format!("{failure:?}"))
                }
                BridgeMsg::Failed { failure, .. } => panic!("operation failed: {failure:?}"),
                _ => {}
            }
        }
    }

    pub fn until(
        &mut self,
        what: &str,
        done: impl FnMut(&mut Self, &AppState) -> bool,
    ) -> AppState {
        self.try_until(what, WAIT, done)
            .unwrap_or_else(|| panic!("timed out waiting for {what}"))
    }

    /// `until` that gives up quietly, so the caller can explain the failure.
    pub fn try_until(
        &mut self,
        what: &str,
        timeout: Duration,
        mut done: impl FnMut(&mut Self, &AppState) -> bool,
    ) -> Option<AppState> {
        let start = Instant::now();
        loop {
            self.pump();
            let state = self.bridge.snapshot();
            if done(self, &state) {
                eprintln!("{what}: {} ms", start.elapsed().as_millis());
                return Some(state);
            }
            if start.elapsed() >= timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Signs in an account without an identity, creates it, and waits for a
    /// usable session. Returns the state and the account's recovery key.
    pub fn sign_in_new(&mut self, login: &Login) -> (AppState, Secret) {
        self.bridge
            .login(
                login.homeserver.clone(),
                login.username.clone(),
                login.password.clone(),
                None,
            )
            .unwrap();
        self.until("identity gate", |_, state| {
            matches!(&state.session, SessionState::AwaitingVerification { gate, .. }
                if gate.account_kind == VerificationAccountKind::NewIdentity)
        });
        self.bridge
            .bootstrap_identity(Some(login.password.clone()), None);
        let mut key = None;
        let state = self.until("recovery key", |_, state| {
            if let SecureBackupSetupState::RecoveryKeyReady { recovery_key, .. } =
                &state.e2ee_trust.key_management.secure_backup_setup
                && matches!(
                    state.session,
                    SessionState::AwaitingBootstrapConfirmation { .. }
                )
            {
                key = Some(Secret(recovery_key.expose_secret().to_owned()));
                return true;
            }
            false
        });
        let SessionState::AwaitingBootstrapConfirmation { flow_id, .. } = state.session else {
            unreachable!()
        };
        self.bridge.confirm_recovery_key_saved(flow_id);
        let state = self.until("rooms and sending", |_, state| {
            matches!(state.session, SessionState::Ready(_))
                && state.rooms.len() >= 4
                && state.conversation_access().send_admitted
        });
        (state, key.unwrap())
    }

    /// Signs in an account that already has an identity from a device that
    /// does not trust it yet, and verifies with its recovery key.
    pub fn sign_in_recovering(&mut self, login: &Login, recovery_key: &Secret) -> AppState {
        self.bridge
            .login(
                login.homeserver.clone(),
                login.username.clone(),
                login.password.clone(),
                None,
            )
            .unwrap();
        self.until("existing identity gate", |_, state| {
            matches!(&state.session, SessionState::AwaitingVerification { gate, .. }
                if gate.account_kind == VerificationAccountKind::ExistingIdentity)
        });
        self.bridge.recover(recovery_key.0.clone());
        self.until("rooms after recovery", |_, state| {
            matches!(state.session, SessionState::Ready(_))
                && state.rooms.len() >= 4
                && state.conversation_access().send_admitted
        })
    }

    /// Follows the timeline `key`; events that arrived before this call are
    /// not seen, so call it before the command that starts the timeline.
    pub fn follow(&mut self, key: &TimelineKey) {
        self.views.insert(
            key.clone(),
            View {
                model: TimelineModel::new(key.clone()),
                rows: 0,
            },
        );
    }

    pub fn room_key(&self, state: &AppState, room_id: &str) -> TimelineKey {
        TimelineKey::room(account_key(state).unwrap(), room_id)
    }

    pub fn room_id(state: &AppState, name: &str) -> String {
        state
            .rooms
            .iter()
            .find(|room| room.display_label == name)
            .unwrap_or_else(|| panic!("no room named {name}"))
            .room_id
            .clone()
    }

    /// Selects and subscribes to the room called `name`.
    pub fn open(&mut self, state: &AppState, name: &str) -> TimelineKey {
        let room_id = Self::room_id(state, name);
        self.open_id(state, &room_id)
    }

    pub fn open_id(&mut self, state: &AppState, room_id: &str) -> TimelineKey {
        let key = self.room_key(state, room_id);
        self.follow(&key);
        self.bridge.select_room(room_id.to_owned());
        self.bridge.subscribe(key.clone());
        key
    }

    pub fn items(&self, key: &TimelineKey) -> &[TimelineItem] {
        &self.views[key].model.items
    }

    /// The item with exactly this body.
    pub fn by_body(&self, key: &TimelineKey, body: &str) -> Option<&TimelineItem> {
        self.items(key)
            .iter()
            .find(|item| item.body.as_deref() == Some(body))
    }

    /// The item with this body once the server has an event id for it.
    pub fn sent(&self, key: &TimelineKey, body: &str) -> Option<(&TimelineItem, String)> {
        let item = self.by_body(key, body)?;
        match &item.id {
            TimelineItemId::Event { event_id } => Some((item, event_id.clone())),
            _ => None,
        }
    }

    pub fn item_by_event(&self, key: &TimelineKey, event_id: &str) -> Option<&TimelineItem> {
        self.items(key).iter().find(
            |item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id),
        )
    }

    pub fn has(&self, key: &TimelineKey, text: &str) -> bool {
        self.by_body(key, text).is_some()
    }

    pub fn timeline_command(&self, build: impl FnOnce(RequestId) -> TimelineCommand) -> RequestId {
        self.bridge.send(|id| CoreCommand::Timeline(build(id)))
    }

    pub fn say(&self, key: &TimelineKey, text: &str) {
        self.bridge
            .send_message(key.clone(), ComposerDocument::from_plain_text(text), None);
    }
}

pub fn login_for(tag: &str) -> Login {
    match std::env::var_os("KOUSHI_GPUI_LOGIN") {
        Some(path) => read_login(Path::new(&path)),
        None => fresh_viewer(tag),
    }
}

/// A draft lease on a room or thread composer with its own revision counter,
/// as the real composer keeps one.
pub struct Draft {
    pub lease: koushi_gpui_bridge::drafts::DraftLease,
    pub key: TimelineKey,
    target: koushi_gpui_bridge::state::ComposerTarget,
    revision: koushi_gpui_bridge::state::ComposerDraftRevision,
}

impl Draft {
    /// Leases the composer of `key`, once Core has opened that timeline.
    pub fn open(client: &mut Client, key: &TimelineKey) -> Self {
        use koushi_gpui_bridge::drafts::composer_target;
        let drafts = client.bridge.drafts().expect("renderer generation");
        let target = composer_target(key).unwrap();
        let mut lease = None;
        client.until("composer lease", |_, _| {
            lease = drafts.acquire(target.clone());
            lease.is_some()
        });
        Self {
            lease: lease.unwrap(),
            key: key.clone(),
            target,
            revision: koushi_gpui_bridge::state::ComposerDraftRevision::ZERO,
        }
    }

    pub fn stored(&self, state: &AppState) -> Option<String> {
        use koushi_gpui_bridge::state::ComposerTarget::{Main, Thread};
        let drafts = &state.composer_drafts;
        match &self.target {
            Main { room_id } => drafts.rooms.get(room_id),
            Thread {
                room_id,
                root_event_id,
            } => drafts.threads.get(room_id)?.get(root_event_id),
        }
        .map(|document| document.plain_body())
    }

    fn next_revision(
        &mut self,
        client: &Client,
    ) -> koushi_gpui_bridge::state::ComposerDraftRevision {
        use koushi_gpui_bridge::state::{
            ComposerDraftRevision as Rev,
            ComposerTarget::{Main, Thread},
        };
        let state = client.bridge.snapshot();
        let stored = match &self.target {
            Main { room_id } => state.composer_drafts.room_revision(room_id),
            Thread {
                room_id,
                root_event_id,
            } => state
                .composer_drafts
                .thread_revision(room_id, root_event_id),
        };
        self.revision = Rev::checked_successor(stored, self.revision).unwrap();
        self.revision
    }

    pub fn write(&mut self, client: &Client, text: &str) {
        let revision = self.next_revision(client);
        self.lease
            .write(ComposerDocument::from_plain_text(text), revision);
    }

    /// Sends `text` through the composer's submit path.
    pub fn submit(
        &mut self,
        client: &Client,
        text: &str,
        in_reply_to: Option<String>,
    ) -> futures_channel::oneshot::Receiver<Result<(), koushi_gpui_bridge::drafts::SendFailure>>
    {
        let revision = self.next_revision(client);
        self.lease
            .submit(
                self.key.clone(),
                ComposerDocument::from_plain_text(text),
                revision,
                in_reply_to,
            )
            .1
    }
}

/// A valid RGB PNG of a gradient, written without compression.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let mut raw = Vec::new();
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend([(x * 255 / width) as u8, (y * 255 / height) as u8, 128]);
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (ix, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(ix + 1 == blocks.len()));
        zlib.extend((block.len() as u16).to_le_bytes());
        zlib.extend((!(block.len() as u16)).to_le_bytes());
        zlib.extend(*block);
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}
