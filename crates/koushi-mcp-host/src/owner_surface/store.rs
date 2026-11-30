//! What the owner stores for the surface: `scope.json` (the switch, the pool,
//! the templates) and the delegate credential (a SHA-256 verifier row, and the
//! secret written once to a `0600` file).
//!
//! `scope.json` fails closed like `profiles.json`: missing, malformed or from a
//! newer schema grants nothing, and is never overwritten by an enable.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::ProfileGrants;
use crate::endpoint;

const SCHEMA: u64 = 1;
const SCOPE_NAME: &str = "scope.json";
const CREDENTIAL_NAME: &str = "delegate.json";
const SECRET_NAME: &str = "delegate.secret";
const ID_PREFIX: &str = "dlg_";
pub(super) const SOCKET_NAME: &str = "owner.sock";

/// What the owner decides before the surface may be switched on.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OwnerSurfaceConfig {
    /// The agent accounts the dispatcher may use, and per account the rooms
    /// the owner says it is joined to. `status` reports both this and what
    /// the account actually has joined.
    pub pool: BTreeMap<String, Vec<String>>,
    /// Grant templates by name. Empty means `worker` and `advisor`, `read` only.
    pub templates: BTreeMap<String, ProfileGrants>,
    /// Where `owner.sock`, the secret and the audit live. Default
    /// `<data_dir>/mcp/owner`.
    pub owner_dir: Option<PathBuf>,
    /// Uids other than the app's own that may connect.
    pub allowed_peer_uids: Vec<u32>,
    /// Who may wake a created profile, **per template** (`worker`, `advisor`):
    /// user ids. The check is made live at every `create` and `set_senders`
    /// (signed in, not in the owner's `removed`); this is only the ceiling.
    pub sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Where the sockets of created profiles are made (default
    /// `<owner_dir>/sockets`) and the group that may open them.
    pub socket_root: Option<PathBuf>,
    pub socket_group: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct GrantsFile {
    #[serde(default)]
    read: bool,
    #[serde(default)]
    send: bool,
    #[serde(default)]
    attachments: bool,
    #[serde(default)]
    message_actions: bool,
    #[serde(default)]
    draft: bool,
}

impl From<ProfileGrants> for GrantsFile {
    fn from(grants: ProfileGrants) -> Self {
        Self {
            read: grants.read,
            send: grants.send,
            attachments: grants.attachments,
            message_actions: grants.message_actions,
            draft: grants.draft,
        }
    }
}

impl From<&GrantsFile> for ProfileGrants {
    fn from(grants: &GrantsFile) -> Self {
        Self {
            read: grants.read,
            send: grants.send,
            attachments: grants.attachments,
            message_actions: grants.message_actions,
            draft: grants.draft,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct ScopeFile {
    schema: u64,
    enabled: bool,
    pool: BTreeMap<String, Vec<String>>,
    templates: BTreeMap<String, GrantsFile>,
    owner_dir: PathBuf,
    allowed_peer_uids: Vec<u32>,
    #[serde(default)]
    sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Slots held after an owner revoke (D17).
    #[serde(default)]
    held: BTreeSet<String>,
    #[serde(default)]
    socket_root: Option<PathBuf>,
    #[serde(default)]
    socket_group: Option<u32>,
}

/// The stored scope.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Scope {
    pub(crate) enabled: bool,
    pub(crate) pool: BTreeMap<String, Vec<String>>,
    pub(crate) templates: BTreeMap<String, ProfileGrants>,
    pub(crate) owner_dir: PathBuf,
    pub(crate) allowed_peer_uids: Vec<u32>,
    pub(crate) sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Pool accounts the owner revoked a dispatcher profile of: `create` is
    /// refused for them until the owner releases the slot.
    pub(crate) held: BTreeSet<String>,
    pub(crate) socket_root: Option<PathBuf>,
    pub(crate) socket_group: Option<u32>,
}

impl Scope {
    /// Where created profiles' sockets are made.
    pub(crate) fn socket_dir(&self) -> PathBuf {
        self.socket_root
            .clone()
            .unwrap_or_else(|| self.owner_dir.join("sockets"))
    }
}

pub(crate) enum ScopeLoad {
    Missing,
    Ok(Scope),
    /// Unreadable, malformed or newer than this build: grants nothing and is
    /// not overwritten.
    Unusable,
}

/// `read`-only `worker` and `advisor`: until the owner raises them an agent
/// can read and wake but not send.
pub(crate) fn default_templates() -> BTreeMap<String, ProfileGrants> {
    ["worker", "advisor"]
        .into_iter()
        .map(|name| {
            (
                name.to_owned(),
                ProfileGrants {
                    read: true,
                    ..ProfileGrants::default()
                },
            )
        })
        .collect()
}

pub(crate) fn scope_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join("owner")
}

fn scope_path(data_dir: &Path) -> PathBuf {
    scope_dir(data_dir).join(SCOPE_NAME)
}

pub(crate) fn load_scope(data_dir: &Path) -> ScopeLoad {
    let bytes = match std::fs::read(scope_path(data_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ScopeLoad::Missing,
        Err(_) => return ScopeLoad::Unusable,
    };
    match serde_json::from_slice::<ScopeFile>(&bytes) {
        Ok(file) if file.schema == SCHEMA && file.owner_dir.is_absolute() => ScopeLoad::Ok(Scope {
            enabled: file.enabled,
            pool: file.pool,
            templates: file
                .templates
                .iter()
                .map(|(name, grants)| (name.clone(), grants.into()))
                .collect(),
            owner_dir: file.owner_dir,
            allowed_peer_uids: file.allowed_peer_uids,
            sender_ceiling: file.sender_ceiling,
            held: file.held,
            socket_root: file.socket_root,
            socket_group: file.socket_group,
        }),
        _ => ScopeLoad::Unusable,
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    // `tempfile` creates the file 0600.
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn write_scope(data_dir: &Path, scope: &Scope) -> std::io::Result<()> {
    let file = ScopeFile {
        schema: SCHEMA,
        enabled: scope.enabled,
        pool: scope.pool.clone(),
        templates: scope
            .templates
            .iter()
            .map(|(name, grants)| (name.clone(), (*grants).into()))
            .collect(),
        owner_dir: scope.owner_dir.clone(),
        allowed_peer_uids: scope.allowed_peer_uids.clone(),
        sender_ceiling: scope.sender_ceiling.clone(),
        held: scope.held.clone(),
        socket_root: scope.socket_root.clone(),
        socket_group: scope.socket_group,
    };
    let mut bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    write_private(&scope_path(data_dir), &bytes)
}

/// Creates a directory the owner alone can enter.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

pub(super) fn digest_hex(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn credential_path(owner_dir: &Path) -> PathBuf {
    owner_dir.join(CREDENTIAL_NAME)
}

pub(crate) fn secret_path(owner_dir: &Path) -> PathBuf {
    owner_dir.join(SECRET_NAME)
}

fn stored(owner_dir: &Path) -> Option<(String, String)> {
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(credential_path(owner_dir)).ok()?).ok()?;
    Some((
        value.get("credential_id")?.as_str()?.to_owned(),
        value.get("secret_verifier")?.as_str()?.to_owned(),
    ))
}

/// The credential's id, creating it when there is none. The secret is written
/// once, to a `0600` file made with `O_EXCL`; a credential that already exists
/// is kept (the owner re-enabling is not a rotation).
pub(crate) fn ensure_credential(owner_dir: &Path) -> std::io::Result<String> {
    if let Some((id, _)) = stored(owner_dir) {
        return Ok(id);
    }
    let mut id_bytes = [0u8; 16];
    let mut secret_bytes = [0u8; 32];
    endpoint::fill_random(&mut id_bytes)?;
    endpoint::fill_random(&mut secret_bytes)?;
    let id = format!(
        "{ID_PREFIX}{}",
        id_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let secret = endpoint::base64url(&secret_bytes);
    // A secret file with no verifier row authenticates nothing; replace it.
    let _ = std::fs::remove_file(secret_path(owner_dir));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(secret_path(owner_dir))?;
    file.write_all(format!("{secret}\n").as_bytes())?;
    file.sync_all()?;
    let row =
        json!({"schema": SCHEMA, "credential_id": id, "secret_verifier": digest_hex(&secret)});
    write_private(
        &credential_path(owner_dir),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&row).unwrap_or_default()
        )
        .as_bytes(),
    )?;
    Ok(id)
}

/// The credential id in force, for the connection's `still current` check.
pub(crate) fn current_id(owner_dir: &Path) -> Option<String> {
    stored(owner_dir).map(|(id, _)| id)
}

/// Replaces the credential (owner path): a new id and a new secret, written to
/// the same `0600` file, and the old verifier gone. A live connection holds the
/// old id, so its next request finds it no longer current and is closed with
/// `credential_rotated`. There is **no overlap window**: the dispatcher is
/// refused until it re-reads the file. Returns `(old_id, new_id)`.
pub(crate) fn rotate_credential(owner_dir: &Path) -> std::io::Result<(Option<String>, String)> {
    let old = current_id(owner_dir);
    // `ensure_credential` keeps a credential that exists, so the old row goes
    // first; between the two there is no credential, which authenticates
    // nothing, and a crash there leaves "no credential" (closed).
    let _ = std::fs::remove_file(credential_path(owner_dir));
    let new = ensure_credential(owner_dir)?;
    Ok((old, new))
}

/// Deletes the credential row and the secret file (owner path). The caller
/// has switched the surface off.
pub(crate) fn remove_credential(owner_dir: &Path) -> std::io::Result<()> {
    for path in [credential_path(owner_dir), secret_path(owner_dir)] {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Holds or releases a slot in `scope.json` (owner path, under the broker's
/// writer lock). A missing or unusable scope is not written.
pub(crate) fn set_held(data_dir: &Path, account_id: &str, held: bool) -> std::io::Result<bool> {
    let ScopeLoad::Ok(mut scope) = load_scope(data_dir) else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    };
    let changed = if held {
        scope.held.insert(account_id.to_owned())
    } else {
        scope.held.remove(account_id)
    };
    if changed {
        write_scope(data_dir, &scope)?;
    }
    Ok(changed)
}

/// Verifies a presented id and secret in constant time against the stored
/// verifier (a fixed dummy when there is none), so neither the result nor its
/// timing says which half was wrong or whether a credential exists. Returns the
/// credential id on success.
pub(crate) fn authenticate(owner_dir: &Path, id: &str, secret: &str) -> Option<String> {
    let dummy = digest_hex("koushi owner surface verifier: no such credential");
    let row = stored(owner_dir);
    let expected = row.as_ref().map_or(dummy.as_str(), |(_, v)| v.as_str());
    let matched = endpoint::constant_time_eq(digest_hex(secret).as_bytes(), expected.as_bytes());
    let id_matches = row.as_ref().is_some_and(|(stored_id, _)| {
        endpoint::constant_time_eq(stored_id.as_bytes(), id.as_bytes())
    });
    (matched && id_matches).then(|| id.to_owned())
}
