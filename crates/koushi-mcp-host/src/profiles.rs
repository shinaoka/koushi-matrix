//! The profile store: `mcp/profiles.json` in the app data directory (#2132, D3).
//!
//! A profile is an owner-created identity bound to exactly one account. Its row
//! carries the binding (immutable), its grants, and the SHA-256 verifier of its
//! secret. The secret itself is written once to an `O_EXCL` `0600` file the
//! plugin reads and is never stored, logged, or returned.
//!
//! Only the low-frequency owner path writes this file: [`create`], [`revoke`]
//! and [`set_grant`], each a read-modify-write under an exclusive file lock that
//! re-reads inside the lock, so a stale writer in another process cannot
//! resurrect a revoked profile. No IPC method, the acknowledged cursor, and the
//! request path never write it.
//!
//! Like the grant store it fails closed: a missing, unreadable, malformed, or
//! newer file authorises nothing, and the app never writes over a file it could
//! not parse. Every request re-reads it, so a revocation applies to the next
//! request.

use std::path::{Path, PathBuf};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::allowed_rooms::AllowedRooms;
use crate::endpoint;
use crate::grants::{Need, StoreStatus};
use crate::profile_state::{self, Baseline, ProfileState};
use crate::subject::ProfileId;
use crate::wake_budget::WakeBudget;

pub(crate) const FILE_NAME: &str = "profiles.json";
const LOCK_NAME: &str = "profiles.json.lock";
const SECRET_DIR: &str = "profiles";
const SCHEMA: u64 = 1;
/// Characters of owner text kept for a profile label.
const LABEL_CHARS: usize = 80;

/// The five permissions a profile can hold for its bound account.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProfileGrants {
    pub read: bool,
    pub send: bool,
    pub attachments: bool,
    pub message_actions: bool,
    pub draft: bool,
}

impl ProfileGrants {
    pub fn allows(&self, need: Need) -> bool {
        match need {
            Need::Read => self.read,
            Need::Send => self.send,
            Need::Attachments => self.attachments,
            Need::MessageActions => self.message_actions,
            Need::Draft => self.draft,
        }
    }

    pub fn set(&mut self, need: Need, allowed: bool) {
        match need {
            Need::Read => self.read = allowed,
            Need::Send => self.send = allowed,
            Need::Attachments => self.attachments = allowed,
            Need::MessageActions => self.message_actions = allowed,
            Need::Draft => self.draft = allowed,
        }
    }

    pub fn any(&self) -> bool {
        Need::ALL.iter().any(|need| self.allows(*need))
    }
}

/// Where a profile's own socket is (#2156) and who may open it.
///
/// The host binds exactly this one path for the profile and serves only that
/// profile on it, so bind-mounting the file gives a container that profile and
/// nothing else. The file is created `0600`, or `0660` owned by `group` when
/// the owner names one (a numeric gid; the host does not resolve names).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileSocket {
    pub path: PathBuf,
    pub group: Option<u32>,
}

impl ProfileSocket {
    /// The permission bits the socket file is created with.
    pub fn mode(&self) -> u32 {
        if self.group.is_some() { 0o660 } else { 0o600 }
    }

    fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("path".to_owned(), json!(self.path.to_string_lossy()));
        if let Some(group) = self.group {
            object.insert("group".to_owned(), json!(group));
        }
        Value::Object(object)
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let path = PathBuf::from(object.get("path")?.as_str()?);
        let group = match object.get("group") {
            None | Some(Value::Null) => None,
            Some(value) => Some(u32::try_from(value.as_u64()?).ok()?),
        };
        path.is_absolute().then_some(Self { path, group })
    }
}

/// One stored profile. The verifier is not secret-equivalent but is still kept
/// out of `Debug`.
#[derive(Clone, PartialEq)]
pub(crate) struct Profile {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    pub(crate) account_id: String,
    pub(crate) grants: ProfileGrants,
    verifier: [u8; 32],
    pub(crate) created_at_ms: u64,
    /// The owner's wake budget (#2155); the default when the row has none.
    pub(crate) wake_budget: WakeBudget,
    /// Where the profile may write (#2157); empty means no restriction.
    pub(crate) allowed_rooms: AllowedRooms,
    /// The profile's own socket (#2156). A profile that has one is reached
    /// through it only: it has no secret, and the shared socket refuses it.
    pub(crate) socket: Option<ProfileSocket>,
    /// The custom event-type namespaces the profile may write as room state
    /// (#2160). Empty means the profile has no state-write grant at all. Owner
    /// path only; Core decides what each entry may cover.
    pub(crate) state_namespaces: Vec<String>,
    /// The rooms the owner surface's dispatcher chose for a `delegate` row
    /// (owner-surface design, D6/D16). It is intersected with `allowed_rooms`
    /// for writes **and** reads. `None` on an owner row, which has no such
    /// restriction; on a delegate row an absent or empty list refuses
    /// everything ([`Profile::delegate_gate`]).
    pub(crate) delegate_rooms: Option<AllowedRooms>,
    extra: Map<String, Value>,
}

impl Profile {
    /// Who made the profile: `delegate` for a row the owner surface created,
    /// `owner` for everything else, including rows written before the field
    /// existed. The field lives in the row's preserved extra keys, so the file
    /// format is unchanged and an owner row is byte-identical to before.
    ///
    /// Unix only, like the owner surface that is its only reader (a profile
    /// socket needs Unix-domain sockets). Gated here so the Windows build does
    /// not carry an accessor nothing can call.
    #[cfg(unix)]
    pub(crate) fn created_by(&self) -> &str {
        self.extra
            .get("created_by")
            .and_then(Value::as_str)
            .unwrap_or("owner")
    }

    /// Whether the owner surface's dispatcher made this row. Not Unix-gated:
    /// the read and write gates consult it on every platform, and a delegate
    /// row cannot exist where the surface does not.
    pub(crate) fn is_delegate(&self) -> bool {
        self.extra.get("created_by").and_then(Value::as_str) == Some(DELEGATE)
    }

    /// The grant template a delegate row was made from.
    // Unix only, like every other part of the owner surface contract: its only
    // reader is the delegate path, which needs Unix-domain sockets.
    #[cfg(unix)]
    pub(crate) fn delegate_template(&self) -> Option<&str> {
        self.extra.get("delegate_template").and_then(Value::as_str)
    }

    /// `delegate_template` on every platform, for the settings page's badge.
    pub(crate) fn delegate_template_name(&self) -> Option<String> {
        self.is_delegate()
            .then(|| {
                self.extra
                    .get("delegate_template")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten()
    }

    /// The restriction a `delegate` row carries, or `None` for any other row.
    /// A delegate row with no list, or an empty one, is `Some(empty)`: the
    /// verdict then refuses every room, never "no restriction".
    pub(crate) fn delegate_gate(&self) -> Option<AllowedRooms> {
        self.is_delegate()
            .then(|| self.delegate_rooms.clone().unwrap_or_default())
    }
}

/// `created_by` of a row the owner surface made.
pub(crate) const DELEGATE: &str = "delegate";

impl std::fmt::Debug for Profile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Profile")
            .field("id", &self.id)
            .field("grants", &self.grants)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Profile(Box<Profile>),
    /// A row with no usable profile id. It authorises nothing and is written
    /// back unchanged.
    Raw(Value),
}

/// The parsed file.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Store {
    entries: Vec<Entry>,
    extra: Map<String, Value>,
}

impl Store {
    pub(crate) fn profiles(&self) -> impl Iterator<Item = &Profile> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Profile(profile) => Some(&**profile),
            Entry::Raw(_) => None,
        })
    }

    pub(crate) fn find(&self, id: &ProfileId) -> Option<&Profile> {
        self.profiles().find(|profile| &profile.id == id)
    }

    fn to_json(&self) -> Value {
        let mut root = self.extra.clone();
        root.insert("schema".to_owned(), json!(SCHEMA));
        let rows = self
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Raw(value) => value.clone(),
                Entry::Profile(profile) => {
                    let mut row = profile.extra.clone();
                    row.insert("profile_id".to_owned(), json!(profile.id.as_str()));
                    row.insert("label".to_owned(), json!(profile.label));
                    row.insert("account_id".to_owned(), json!(profile.account_id));
                    row.insert(
                        "grants".to_owned(),
                        json!({
                            "read": profile.grants.read,
                            "send": profile.grants.send,
                            "attachments": profile.grants.attachments,
                            "message_actions": profile.grants.message_actions,
                            "draft": profile.grants.draft,
                        }),
                    );
                    row.insert("secret_verifier".to_owned(), json!(hex(&profile.verifier)));
                    row.insert("created_at_ms".to_owned(), json!(profile.created_at_ms));
                    row.insert("wake_budget".to_owned(), profile.wake_budget.to_json());
                    row.insert("allowed_rooms".to_owned(), profile.allowed_rooms.to_json());
                    match &profile.delegate_rooms {
                        Some(rooms) => row.insert("delegate_rooms".to_owned(), rooms.to_json()),
                        None => row.remove("delegate_rooms"),
                    };
                    match &profile.socket {
                        Some(socket) => row.insert("socket".to_owned(), socket.to_json()),
                        None => row.remove("socket"),
                    };
                    if profile.state_namespaces.is_empty() {
                        row.remove("state_namespaces");
                    } else {
                        row.insert(
                            "state_namespaces".to_owned(),
                            json!(profile.state_namespaces),
                        );
                    }
                    Value::Object(row)
                }
            })
            .collect();
        root.insert("profiles".to_owned(), Value::Array(rows));
        Value::Object(root)
    }
}

/// The result of reading the file.
#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    pub(crate) status: StoreStatus,
    pub(crate) store: Store,
}

impl Loaded {
    pub(crate) fn writable(&self) -> bool {
        matches!(self.status, StoreStatus::Ok | StoreStatus::Missing)
    }
}

fn record(reason: &'static str) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Warn, "mcp.profiles", "configuration")
            .field(DiagnosticField::token("reason", reason)),
    );
}

pub(crate) fn profiles_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join(FILE_NAME)
}

pub(crate) fn secret_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join(SECRET_DIR)
}

/// Where a profile's secret file is.
pub(crate) fn secret_path(data_dir: &Path, id: &ProfileId) -> PathBuf {
    secret_dir(data_dir).join(format!("{}.secret", id.as_str()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn digest(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// Reads the store. Anything but a readable file of the known schema yields an
/// empty store and a status saying why.
pub(crate) fn load(data_dir: &Path) -> Loaded {
    let failed = |status: StoreStatus, reason: &'static str| {
        record(reason);
        Loaded {
            status,
            store: Store::default(),
        }
    };
    let bytes = match std::fs::read(profiles_path(data_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Loaded {
                status: StoreStatus::Missing,
                store: Store::default(),
            };
        }
        Err(_) => return failed(StoreStatus::Unreadable, "profiles_read_failed"),
    };
    let Ok(Value::Object(mut root)) = serde_json::from_slice::<Value>(&bytes) else {
        return failed(StoreStatus::Malformed, "profiles_parse_failed");
    };
    match root.remove("schema").and_then(|value| value.as_u64()) {
        Some(schema) if (1..=SCHEMA).contains(&schema) => {}
        Some(_) => {
            return failed(
                StoreStatus::UnsupportedSchema,
                "profiles_schema_unsupported",
            );
        }
        None => return failed(StoreStatus::Malformed, "profiles_parse_failed"),
    }
    let rows = match root.remove("profiles") {
        None => Vec::new(),
        Some(Value::Array(rows)) => rows,
        Some(_) => return failed(StoreStatus::Malformed, "profiles_parse_failed"),
    };
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        match parse_row(row) {
            Ok(entry) => entries.push(entry),
            Err(()) => return failed(StoreStatus::Malformed, "profiles_parse_failed"),
        }
    }
    Loaded {
        status: StoreStatus::Ok,
        store: Store {
            entries,
            extra: root,
        },
    }
}

fn take_flag(object: &mut Map<String, Value>, key: &str) -> Result<bool, ()> {
    match object.remove(key) {
        None => Ok(false),
        Some(Value::Bool(flag)) => Ok(flag),
        Some(_) => Err(()),
    }
}

fn parse_row(value: Value) -> Result<Entry, ()> {
    let Value::Object(mut row) = value else {
        return Err(());
    };
    let Some(id) = row
        .get("profile_id")
        .and_then(Value::as_str)
        .and_then(ProfileId::parse)
    else {
        record("profiles_entry_ignored");
        return Ok(Entry::Raw(Value::Object(row)));
    };
    row.remove("profile_id");
    let Some(Value::String(label)) = row.remove("label") else {
        return Err(());
    };
    let Some(Value::String(account_id)) = row.remove("account_id") else {
        return Err(());
    };
    if account_id.trim().is_empty() {
        return Err(());
    }
    let Some(Value::Object(mut flags)) = row.remove("grants") else {
        return Err(());
    };
    let grants = ProfileGrants {
        read: take_flag(&mut flags, "read")?,
        send: take_flag(&mut flags, "send")?,
        attachments: take_flag(&mut flags, "attachments")?,
        message_actions: take_flag(&mut flags, "message_actions")?,
        draft: take_flag(&mut flags, "draft")?,
    };
    let Some(verifier) = row
        .remove("secret_verifier")
        .and_then(|value| value.as_str().and_then(unhex_32))
    else {
        return Err(());
    };
    let Some(created_at_ms) = row.remove("created_at_ms").and_then(|value| value.as_u64()) else {
        return Err(());
    };
    let wake_budget = row
        .remove("wake_budget")
        .map(|value| WakeBudget::from_json(&value))
        .unwrap_or_default();
    // A damaged list is a damaged store, never "no restriction".
    let allowed_rooms = match row.remove("allowed_rooms") {
        None => AllowedRooms::default(),
        Some(value) => AllowedRooms::from_json(&value).ok_or(())?,
    };
    // A damaged delegate list is a damaged store, never "no restriction".
    let delegate_rooms = match row.remove("delegate_rooms") {
        None | Some(Value::Null) => None,
        Some(value) => Some(AllowedRooms::from_json(&value).ok_or(())?),
    };
    // A damaged socket is a damaged store: it must not turn a socket-only
    // profile into one the shared socket can reach.
    let socket = match row.remove("socket") {
        None | Some(Value::Null) => None,
        Some(value) => Some(ProfileSocket::from_json(&value).ok_or(())?),
    };
    // A damaged list is a damaged store: never "no namespaces", and never a
    // namespace Core would refuse to grant.
    let state_namespaces = match row.remove("state_namespaces") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|text| koushi_core::room_state::valid_namespace(text))
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(())?,
        Some(_) => return Err(()),
    };
    Ok(Entry::Profile(Box::new(Profile {
        id,
        label,
        account_id,
        grants,
        verifier,
        created_at_ms,
        wake_budget,
        allowed_rooms,
        socket,
        state_namespaces,
        delegate_rooms,
        extra: row,
    })))
}

/// Flushes a directory's entries (a rename, a create, an unlink) to disk, so a
/// power loss cannot roll back a revocation while keeping its secret file's
/// removal, or the reverse. A no-op where a directory cannot be opened.
fn sync_dir(directory: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = std::fs::File::open(directory) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = directory;
}

/// Writes the store: a private temporary file in the same directory, then an
/// atomic rename over the old file.
fn save(data_dir: &Path, store: &Store) -> std::io::Result<()> {
    use std::io::Write;
    let dir = endpoint::ensure_dir(data_dir)?;
    let bytes = serde_json::to_vec_pretty(&store.to_json())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    // `tempfile` creates the file 0600 on Unix.
    let mut temporary = tempfile::NamedTempFile::new_in(&dir)?;
    temporary.write_all(&bytes)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    replace_with_retry(temporary, &profiles_path(data_dir))?;
    sync_dir(&dir);
    Ok(())
}

/// Renames `temporary` over `target`, retrying a transient refusal. Windows
/// rejects a replace with `PermissionDenied` (a sharing violation) while any
/// other handle on the target is open, which a scanner or indexer briefly
/// holds on a file just written. The store lock already serialises every
/// writer, so a refusal is never a real conflict and the wait is short and
/// bounded; any other error, or the last refusal, is returned.
fn replace_with_retry(
    mut temporary: tempfile::NamedTempFile,
    target: &Path,
) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 100;
    for attempt in 1..=ATTEMPTS {
        match temporary.persist(target) {
            Ok(_) => return Ok(()),
            Err(error)
                if attempt < ATTEMPTS
                    && error.error.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                temporary = error.file;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(error.error),
        }
    }
    unreachable!("the last attempt returns")
}

/// Why an owner action on the store did not happen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    /// The file exists but could not be understood, so it is left untouched.
    StoreUnusable(StoreStatus),
    /// No profile has that id.
    NotFound,
    /// The grant named an account the profile is not bound to.
    AccountMismatch,
    /// The label is empty once cleaned.
    InvalidLabel,
    /// The account is not an agent account.
    NotAgentAccount,
    /// The account is not exposed by this host.
    AccountUnavailable,
    /// A wake budget with a zero limit or window.
    InvalidBudget,
    /// Allowed rooms with an id that is not a room id, or too many.
    InvalidAllowedRooms,
    /// The socket path is not absolute, or is the shared socket.
    InvalidSocketPath,
    /// Another profile already has that socket path.
    SocketPathInUse,
    /// The host could not bind the socket, so the profile was not created.
    SocketUnavailable,
    /// A state namespace Core would not grant (a reserved prefix, a bad
    /// shape), or too many.
    InvalidNamespaces,
    /// The owner surface's `create` found a live profile for the account, made
    /// by anyone (D5, I5): one live profile per pool account.
    SlotInUse,
    /// A file could not be written.
    Io,
}

/// A created profile. The secret is not here: it is in the file at
/// `secret_path`, which the plugin reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedProfile {
    pub profile_id: ProfileId,
    /// For a profile on its own socket (`socket_path` is set) no secret exists
    /// and this path names a file that does not exist.
    pub secret_path: PathBuf,
    /// The profile's own socket, when it has one (#2156).
    pub socket_path: Option<PathBuf>,
}

/// How long an owner action waits for the store lock before giving up.
const LOCK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Runs `change` holding the exclusive profile-store lock. The lock is a
/// separate file so the atomic rename of `profiles.json` never moves it. The
/// wait is bounded: another process holding the lock for longer than
/// [`LOCK_DEADLINE`] fails the action with `TimedOut` rather than hanging the
/// caller. The wait blocks the calling thread, so async callers run this in
/// `spawn_blocking`.
fn with_lock<T>(data_dir: &Path, change: impl FnOnce() -> T) -> std::io::Result<T> {
    let dir = endpoint::ensure_dir(data_dir)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_NAME))?;
    let started = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                if started.elapsed() >= LOCK_DEADLINE {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
    let result = change();
    // Dropping the handle releases the lock; unlock first so it is explicit.
    let _ = lock.unlock();
    Ok(result)
}

/// A fresh secret file: `O_CREAT|O_EXCL` with mode `0600` at open time, in a
/// `0700` directory, written and synced. An existing path is refused.
fn write_secret_file(path: &Path, secret: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let written = file
        .write_all(secret.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    } else if let Some(parent) = path.parent() {
        sync_dir(parent);
    }
    written
}

/// Creates a profile bound to `account_id`.
///
/// Everything after choosing the id runs under the store lock, so a sweep in
/// another process cannot remove the secret file between its write and the
/// row. The order inside is fixed: the secret file first (so no row can exist
/// without a secret the plugin can read), then the baseline, then the verifier
/// row. A crash after the file leaves an orphan that authenticates nothing and
/// [`sweep_orphans`] removes. A failure after the file removes it again.
#[cfg(test)]
pub(crate) fn create(
    data_dir: &Path,
    label: &str,
    account_id: &str,
    grants: ProfileGrants,
    baseline: Option<Baseline>,
    now_ms: u64,
) -> Result<CreatedProfile, ProfileError> {
    create_with(data_dir, label, account_id, grants, baseline, now_ms, None)
}

/// [`create`], optionally on a profile socket (#2156). A socket profile gets
/// no secret file: the verifier row holds the digest of a secret that was
/// never written anywhere, so nothing can authenticate it on the shared socket.
pub(crate) fn create_with(
    data_dir: &Path,
    label: &str,
    account_id: &str,
    grants: ProfileGrants,
    baseline: Option<Baseline>,
    now_ms: u64,
    socket: Option<ProfileSocket>,
) -> Result<CreatedProfile, ProfileError> {
    if let Some(socket) = &socket
        && (!socket.path.is_absolute()
            || socket.path.as_os_str() == endpoint::transport_path(data_dir).as_str())
    {
        return Err(ProfileError::InvalidSocketPath);
    }
    // Something that is not a socket is never replaced; refuse before a row exists.
    #[cfg(unix)]
    if let Some(socket) = &socket {
        use std::os::unix::fs::FileTypeExt;
        if std::fs::symlink_metadata(&socket.path).is_ok_and(|meta| !meta.file_type().is_socket()) {
            return Err(ProfileError::InvalidSocketPath);
        }
    }
    let label = crate::consent::sanitize(label.trim(), LABEL_CHARS);
    if label.trim().is_empty() {
        return Err(ProfileError::InvalidLabel);
    }
    let mut id_bytes = [0u8; 16];
    let mut secret_bytes = [0u8; 32];
    endpoint::fill_random(&mut id_bytes).map_err(|_| ProfileError::Io)?;
    endpoint::fill_random(&mut secret_bytes).map_err(|_| ProfileError::Io)?;
    let id = ProfileId::from_random(id_bytes);
    let secret = endpoint::base64url(&secret_bytes);

    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        if let Some(socket) = &socket
            && loaded
                .store
                .profiles()
                .any(|other| other.socket.as_ref().is_some_and(|s| s.path == socket.path))
        {
            return Err(ProfileError::SocketPathInUse);
        }
        let secret_file = secret_path(data_dir, &id);
        if socket.is_none() {
            endpoint::ensure_private_dir(&secret_dir(data_dir)).map_err(|_| ProfileError::Io)?;
            write_secret_file(&secret_file, &secret).map_err(|_| ProfileError::Io)?;
        }

        let cleanup = || {
            let _ = std::fs::remove_file(secret_path(data_dir, &id));
            profile_state::remove(data_dir, &id);
        };
        if let Some(baseline) = baseline {
            let state = ProfileState {
                baseline: Some(baseline),
                ..ProfileState::default()
            };
            if profile_state::save(data_dir, &id, &state).is_err() {
                cleanup();
                return Err(ProfileError::Io);
            }
        }
        loaded.store.entries.push(Entry::Profile(Box::new(Profile {
            id: id.clone(),
            label,
            account_id: account_id.to_owned(),
            grants,
            verifier: digest(&secret),
            created_at_ms: now_ms,
            wake_budget: WakeBudget::default(),
            allowed_rooms: AllowedRooms::default(),
            socket: socket.clone(),
            state_namespaces: Vec::new(),
            delegate_rooms: None,
            extra: Map::new(),
        })));
        if save(data_dir, &loaded.store).is_err() {
            cleanup();
            return Err(ProfileError::Io);
        }
        Ok(CreatedProfile {
            profile_id: id.clone(),
            secret_path: secret_file,
            socket_path: socket.map(|socket| socket.path),
        })
    })
    .map_err(|_| ProfileError::Io)?
}

/// What the owner surface's `create` asks the store for.
/// Unix only, with the surface that is its only constructor.
#[cfg(unix)]
pub(crate) struct DelegateSpec<'a> {
    pub(crate) label: &'a str,
    pub(crate) account_id: &'a str,
    pub(crate) grants: ProfileGrants,
    pub(crate) template: &'a str,
    pub(crate) rooms: AllowedRooms,
    pub(crate) socket: ProfileSocket,
}

/// Canonicalizes a delegate profile label so repeated applications are strictly
/// idempotent: trims whitespace, sanitizes control/formatting characters and
/// caps length, and trims again until stable.
#[cfg(unix)]
pub(crate) fn canonical_label(raw: &str) -> String {
    let mut current = crate::consent::sanitize(raw.trim(), LABEL_CHARS)
        .trim()
        .to_owned();
    loop {
        let next = crate::consent::sanitize(current.trim(), LABEL_CHARS)
            .trim()
            .to_owned();
        if next == current {
            return current;
        }
        current = next;
    }
}

/// Creates a `created_by: "delegate"` profile on its own socket, already
/// restricted: the row carries `delegate_rooms` from its first write, so there
/// is no moment at which it exists unrestricted. It is the commit point of the
/// owner surface's `create` (§5.3). The check that the account has **no live
/// profile of any creator** runs here, inside the store lock, so two
/// concurrent creates cannot both pass (I5).
#[cfg(unix)]
pub(crate) fn create_delegate(
    data_dir: &Path,
    spec: DelegateSpec<'_>,
    baseline: Option<Baseline>,
    now_ms: u64,
) -> Result<CreatedProfile, ProfileError> {
    if spec.rooms.is_empty() || !spec.rooms.is_valid() {
        return Err(ProfileError::InvalidAllowedRooms);
    }
    let socket = spec.socket;
    if !socket.path.is_absolute()
        || socket.path.as_os_str() == endpoint::transport_path(data_dir).as_str()
    {
        return Err(ProfileError::InvalidSocketPath);
    }
    let label = canonical_label(spec.label);
    if label.is_empty() {
        return Err(ProfileError::InvalidLabel);
    }
    let mut id_bytes = [0u8; 16];
    let mut secret_bytes = [0u8; 32];
    endpoint::fill_random(&mut id_bytes).map_err(|_| ProfileError::Io)?;
    endpoint::fill_random(&mut secret_bytes).map_err(|_| ProfileError::Io)?;
    let id = ProfileId::from_random(id_bytes);
    let secret = endpoint::base64url(&secret_bytes);
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        if loaded
            .store
            .profiles()
            .any(|other| other.account_id == spec.account_id)
        {
            return Err(ProfileError::SlotInUse);
        }
        if loaded
            .store
            .profiles()
            .any(|other| other.socket.as_ref().is_some_and(|s| s.path == socket.path))
        {
            return Err(ProfileError::SocketPathInUse);
        }
        if let Some(baseline) = baseline {
            let state = ProfileState {
                baseline: Some(baseline),
                ..ProfileState::default()
            };
            profile_state::save(data_dir, &id, &state).map_err(|_| ProfileError::Io)?;
        }
        let mut extra = Map::new();
        extra.insert("created_by".to_owned(), json!(DELEGATE));
        extra.insert("delegate_template".to_owned(), json!(spec.template));
        loaded.store.entries.push(Entry::Profile(Box::new(Profile {
            id: id.clone(),
            label,
            account_id: spec.account_id.to_owned(),
            grants: spec.grants,
            verifier: digest(&secret),
            created_at_ms: now_ms,
            wake_budget: WakeBudget::default(),
            allowed_rooms: AllowedRooms::default(),
            socket: Some(socket.clone()),
            state_namespaces: Vec::new(),
            delegate_rooms: Some(spec.rooms.clone()),
            extra,
        })));
        if save(data_dir, &loaded.store).is_err() {
            profile_state::remove(data_dir, &id);
            return Err(ProfileError::Io);
        }
        Ok(CreatedProfile {
            profile_id: id.clone(),
            secret_path: secret_path(data_dir, &id),
            socket_path: Some(socket.path),
        })
    })
    .map_err(|_| ProfileError::Io)?
}

/// Replaces a **delegate** row's room list. Refuses any other row, so the
/// surface cannot reach an owner-created profile by id.
#[cfg(unix)]
pub(crate) fn set_delegate_rooms(
    data_dir: &Path,
    id: &ProfileId,
    rooms: &AllowedRooms,
) -> Result<(), ProfileError> {
    if rooms.is_empty() || !rooms.is_valid() {
        return Err(ProfileError::InvalidAllowedRooms);
    }
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(p) if &p.id == id && p.is_delegate()))
        else {
            return Err(ProfileError::NotFound);
        };
        profile.delegate_rooms = Some(rooms.clone());
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// Revokes a profile: the verifier row is deleted first, so authentication
/// stops, and the secret file and state are removed after. Returns whether a
/// row existed.
pub(crate) fn revoke(data_dir: &Path, id: &ProfileId) -> Result<bool, ProfileError> {
    let removed = with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let before = loaded.store.entries.len();
        let socket = loaded.store.find(id).and_then(|row| row.socket.clone());
        loaded
            .store
            .entries
            .retain(|entry| !matches!(entry, Entry::Profile(profile) if &profile.id == id));
        let removed = before != loaded.store.entries.len();
        if removed {
            save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)?;
        }
        Ok((removed, socket))
    })
    .map_err(|_| ProfileError::Io)??;
    let (removed, socket) = removed;
    // The row is gone, so no new connection authenticates. The socket file goes
    // next, so nothing new can even connect.
    if let Some(socket) = socket {
        remove_socket_file(&socket.path);
    }
    let _ = std::fs::remove_file(secret_path(data_dir, id));
    sync_dir(&secret_dir(data_dir));
    profile_state::remove(data_dir, id);
    Ok(removed)
}

/// Every profile that has its own socket, or `None` when the store cannot be
/// read: a caller keeps what it has rather than treat that as "all revoked".
pub(crate) fn socket_rows(data_dir: &Path) -> Option<Vec<(ProfileId, ProfileSocket)>> {
    let loaded = load(data_dir);
    (loaded.status == StoreStatus::Ok || loaded.status == StoreStatus::Missing).then(|| {
        loaded
            .store
            .profiles()
            .filter_map(|profile| Some((profile.id.clone(), profile.socket.clone()?)))
            .collect()
    })
}

/// Removes `path` only when it is a socket. A path the owner pointed at some
/// other file is never deleted.
pub(crate) fn remove_socket_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()) {
            let _ = std::fs::remove_file(path);
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Turns one permission of a profile on or off. The account must be the one
/// the profile is bound to: the binding never moves.
pub(crate) fn set_grant(
    data_dir: &Path,
    id: &ProfileId,
    account_id: &str,
    need: Need,
    allowed: bool,
) -> Result<(), ProfileError> {
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(profile) if &profile.id == id))
        else {
            return Err(ProfileError::NotFound);
        };
        if profile.account_id != account_id {
            return Err(ProfileError::AccountMismatch);
        }
        profile.grants.set(need, allowed);
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// Replaces all five permissions of a profile at once (owner path: the
/// owner's "apply template to dispatcher profiles"). The binding never moves.
#[cfg(unix)]
pub(crate) fn set_grants(
    data_dir: &Path,
    id: &ProfileId,
    grants: ProfileGrants,
) -> Result<(), ProfileError> {
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(profile) if &profile.id == id))
        else {
            return Err(ProfileError::NotFound);
        };
        profile.grants = grants;
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// Stores the profile's wake budget. Owner path only (#2155): nothing on the
/// IPC reaches it.
pub(crate) fn set_wake_budget(
    data_dir: &Path,
    id: &ProfileId,
    budget: &WakeBudget,
) -> Result<(), ProfileError> {
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(profile) if &profile.id == id))
        else {
            return Err(ProfileError::NotFound);
        };
        profile.wake_budget = budget.clone();
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// Stores the profile's allowed rooms. Owner path only (#2157): nothing on the
/// IPC reaches it.
pub(crate) fn set_allowed_rooms(
    data_dir: &Path,
    id: &ProfileId,
    allowed: &AllowedRooms,
) -> Result<(), ProfileError> {
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(profile) if &profile.id == id))
        else {
            return Err(ProfileError::NotFound);
        };
        profile.allowed_rooms = allowed.clone();
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// Stores the profile's state-write namespaces (#2160). Owner path only:
/// nothing on the IPC reaches it, so the grant is the owner's and the list is
/// never the caller's.
pub(crate) fn set_state_namespaces(
    data_dir: &Path,
    id: &ProfileId,
    namespaces: &[String],
) -> Result<(), ProfileError> {
    with_lock(data_dir, || {
        let mut loaded = load(data_dir);
        if !loaded.writable() {
            return Err(ProfileError::StoreUnusable(loaded.status));
        }
        let Some(Entry::Profile(profile)) = loaded
            .store
            .entries
            .iter_mut()
            .find(|entry| matches!(entry, Entry::Profile(profile) if &profile.id == id))
        else {
            return Err(ProfileError::NotFound);
        };
        profile.state_namespaces = namespaces.to_vec();
        save(data_dir, &loaded.store).map_err(|_| ProfileError::Io)
    })
    .map_err(|_| ProfileError::Io)?
}

/// What reading one profile found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Lookup {
    Found(Box<Profile>),
    /// The store is readable and has no such row: the profile was revoked.
    Gone,
    /// The store could not be read or understood. Nothing is authorised, but
    /// this is not a revocation.
    Unusable,
}

pub(crate) fn lookup_checked(data_dir: &Path, id: &ProfileId) -> Lookup {
    let loaded = load(data_dir);
    if loaded.status != StoreStatus::Ok {
        return Lookup::Unusable;
    }
    match loaded.store.find(id) {
        Some(profile) => Lookup::Found(Box::new(profile.clone())),
        None => Lookup::Gone,
    }
}

/// The stored profile, or `None` when it is gone or the file cannot be
/// trusted. Fails closed.
pub(crate) fn lookup(data_dir: &Path, id: &ProfileId) -> Option<Profile> {
    match lookup_checked(data_dir, id) {
        Lookup::Found(profile) => Some(*profile),
        Lookup::Gone | Lookup::Unusable => None,
    }
}

/// Verifies a presented id and secret. An unknown id, a malformed id, an
/// unreadable store and a wrong secret all take the same path (the presented
/// secret is hashed and compared in constant time against a verifier, a fixed
/// dummy when there is no row) and return `None`, so neither the result nor
/// its timing says which ids exist.
pub(crate) fn authenticate(data_dir: &Path, presented_id: &str, secret: &str) -> Option<Profile> {
    // The digest of a fixed text no secret can have been generated as.
    static DUMMY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let dummy = DUMMY.get_or_init(|| digest("koushi profile verifier: no such profile"));
    // The store is read for a malformed id too, so that read is not what
    // tells a well-formed id from a malformed one.
    let loaded = load(data_dir);
    let row = ProfileId::parse(presented_id).and_then(|id| {
        (loaded.status == StoreStatus::Ok)
            .then(|| loaded.store.find(&id).cloned())
            .flatten()
    });
    let expected = row.as_ref().map_or(dummy, |row| &row.verifier);
    let matched = endpoint::constant_time_eq(&digest(secret), expected);
    // A profile on its own socket is reached through that socket only (#2156);
    // the shared socket never serves it, whatever is presented.
    if matched && row.as_ref().is_some_and(|row| row.socket.is_none()) {
        row
    } else {
        None
    }
}

/// Records a rejected profile connection: a token-only diagnostic (never the
/// presented id or secret), and, for a profile that exists, the time in its
/// state file for the settings page. The caller runs it after the rejection
/// was written and the stream closed, off the connection task, so the peer
/// does not wait for it. No lockout: the real plugin always authenticates with
/// the right secret.
pub(crate) fn note_rejected(data_dir: &Path, presented_id: &str) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Warn, "mcp.profiles", "authentication")
            .field(DiagnosticField::token("reason", "profile_rejected")),
    );
    if let Some(id) = ProfileId::parse(presented_id)
        && lookup(data_dir, &id).is_some()
    {
        profile_state::note_rejected(data_dir, &id, now_ms());
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Removes secret files and state files that have no profile row: what a crash
/// between the secret file and the row leaves, and what a revoke from another
/// process may leave. It runs under the store lock, the same lock `create`
/// holds from the secret file to the row, so it never removes a file whose row
/// is about to be written. Only a store that parsed (`Ok`) names orphans: a
/// missing, unreadable or newer file removes nothing, since without rows every
/// secret would look orphaned.
pub(crate) fn sweep_orphans(data_dir: &Path) {
    let _ = with_lock(data_dir, || {
        let loaded = load(data_dir);
        if loaded.status != StoreStatus::Ok {
            return;
        }
        for (directory, extension) in [
            (secret_dir(data_dir), "secret"),
            (profile_state::dir(data_dir), "json"),
        ] {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some(extension) {
                    continue;
                }
                let Some(id) = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(ProfileId::parse)
                else {
                    continue;
                };
                if loaded.store.find(&id).is_none() {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    });
}

#[cfg(test)]
#[path = "profiles_tests.rs"]
mod tests;
