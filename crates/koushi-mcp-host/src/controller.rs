//! The controller credential (#2157): what the host daemon holds to narrow a
//! profile's allowed rooms for one job.
//!
//! The owner creates it (`ConsentBroker::create_controller`, never an IPC
//! method), so the secret reaches the daemon through a file and nothing else.
//! A connection that presents it is a *controller*: it never serves a tool, and
//! its two methods are dispatched here, not in the dispatcher an agent's
//! connection uses, so an agent has no route to them. A controller can only
//! narrow: the verdict always intersects its rooms with the owner's list, so it
//! can neither add a room the owner did not allow nor lift an owner
//! restriction, and every narrowing has an expiry.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use koushi_mcp::wire::{ErrorCode, ServerMessage, WireError, decode_line};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::watch;

use crate::allowed_rooms::{AllowedRooms, MAX_NARROWING};
use crate::consent::ProfileId;
use crate::endpoint;
use crate::server::Shared;

const FILE_NAME: &str = "controller.json";
const SECRET_NAME: &str = "controller.secret";
const PREFIX: &str = "ctrl_";

/// The methods a controller connection serves. An agent connection serves none
/// of them (`server::METHODS` does not list them).
pub const CONTROLLER_METHODS: &[&str] = &["status", "controller/narrow", "controller/clear"];

/// A created controller credential. The secret is in the file at `secret_path`,
/// which the daemon reads; it is shown nowhere else.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedController {
    pub controller_id: String,
    pub secret_path: PathBuf,
}

fn file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join(FILE_NAME)
}

fn secret_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join(SECRET_NAME)
}

fn digest_hex(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    // `tempfile` creates the file 0600 on Unix.
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Creates a controller credential, replacing any earlier one (rotation): the
/// old secret stops authenticating at once.
pub(crate) fn create(data_dir: &Path) -> std::io::Result<CreatedController> {
    let mut id_bytes = [0u8; 16];
    let mut secret_bytes = [0u8; 32];
    endpoint::fill_random(&mut id_bytes)?;
    endpoint::fill_random(&mut secret_bytes)?;
    let id = format!(
        "{PREFIX}{}",
        id_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let secret = endpoint::base64url(&secret_bytes);
    endpoint::ensure_dir(data_dir)?;
    // The secret file first, then the verifier row that makes it count.
    write_private(&secret_path(data_dir), format!("{secret}\n").as_bytes())?;
    let row = json!({"schema": 1, "controller_id": id, "secret_verifier": digest_hex(&secret)});
    write_private(
        &file_path(data_dir),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&row).unwrap_or_default()
        )
        .as_bytes(),
    )?;
    Ok(CreatedController {
        controller_id: id,
        secret_path: secret_path(data_dir),
    })
}

/// Removes the credential; its connections end at their next request.
pub(crate) fn revoke(data_dir: &Path) -> std::io::Result<bool> {
    let existed = file_path(data_dir).exists();
    match std::fs::remove_file(file_path(data_dir)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let _ = std::fs::remove_file(secret_path(data_dir));
    Ok(existed)
}

fn stored(data_dir: &Path) -> Option<(String, String)> {
    let Ok(Value::Object(mut root)) =
        serde_json::from_slice::<Value>(&std::fs::read(file_path(data_dir)).ok()?)
    else {
        return None;
    };
    Some((
        root.remove("controller_id")?.as_str()?.to_owned(),
        root.remove("secret_verifier")?.as_str()?.to_owned(),
    ))
}

/// Verifies a presented id and secret in constant time against the stored
/// verifier (a fixed dummy when there is none), so neither the result nor its
/// timing says whether a controller exists.
pub(crate) fn authenticate(data_dir: &Path, id: &str, secret: &str) -> bool {
    let dummy = digest_hex("koushi controller verifier: no such controller");
    let row = stored(data_dir);
    let expected = row.as_ref().map_or(dummy.as_str(), |(_, v)| v.as_str());
    let matched = endpoint::constant_time_eq(digest_hex(secret).as_bytes(), expected.as_bytes());
    let id_matches = row.as_ref().is_some_and(|(stored_id, _)| {
        endpoint::constant_time_eq(stored_id.as_bytes(), id.as_bytes())
    });
    matched && id_matches
}

/// Whether the credential this connection authenticated with still exists.
fn still_current(data_dir: &Path, id: &str) -> bool {
    stored(data_dir).is_some_and(|(stored_id, _)| stored_id == id)
}

fn unsupported(reason: &'static str, message: &str) -> WireError {
    WireError::with_reason(ErrorCode::Unsupported, reason, message)
}

fn string_list(params: &Value, key: &str) -> Result<Vec<String>, WireError> {
    match params.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| unsupported("invalid_rooms", "room ids must be strings")),
        Some(_) => Err(unsupported("invalid_rooms", "room ids must be a list")),
    }
}

fn profile_of(shared: &Shared, params: &Value) -> Result<ProfileId, WireError> {
    let id = params
        .get("profile_id")
        .and_then(Value::as_str)
        .and_then(ProfileId::parse)
        .ok_or_else(|| unsupported("unknown_profile", "profile_id is required"))?;
    match crate::profiles::lookup(shared.broker.data_dir(), &id) {
        Some(_) => Ok(id),
        None => Err(unsupported("unknown_profile", "no such agent profile")),
    }
}

/// One controller request.
fn handle(shared: &Shared, method: &str, params: &Value) -> Result<Value, WireError> {
    match method {
        "status" => Ok(json!({"role": "controller", "app_version": env!("CARGO_PKG_VERSION")})),
        "controller/narrow" => {
            let id = profile_of(shared, params)?;
            let rooms = AllowedRooms {
                rooms: string_list(params, "rooms")?,
                spaces: string_list(params, "spaces")?,
            };
            if rooms.is_empty() || !rooms.is_valid() {
                return Err(unsupported(
                    "invalid_rooms",
                    "name at least one room or Space id; to lift a narrowing call controller/clear",
                ));
            }
            let millis = params
                .get("expires_in_ms")
                .and_then(Value::as_u64)
                .filter(|millis| *millis > 0)
                .ok_or_else(|| unsupported("invalid_expiry", "expires_in_ms is required"))?;
            let duration = Duration::from_millis(millis);
            if duration > MAX_NARROWING {
                return Err(unsupported(
                    "invalid_expiry",
                    "expires_in_ms is longer than a narrowing may last",
                ));
            }
            shared
                .broker
                .controller_narrow(&id, rooms, Instant::now() + duration);
            Ok(json!({"profile_id": id.as_str(), "narrowed": true}))
        }
        "controller/clear" => {
            let id = profile_of(shared, params)?;
            let had = shared.broker.controller_clear(&id);
            Ok(json!({"profile_id": id.as_str(), "cleared": had}))
        }
        other => Err(WireError::new(
            ErrorCode::Unsupported,
            format!("unsupported controller method: {other}"),
        )),
    }
}

/// Serves an authenticated controller connection until it closes, the bridge
/// stops, or the credential is revoked or rotated.
pub(crate) async fn serve<R, W>(
    shared: &Shared,
    controller_id: &str,
    reader: &mut BufReader<R>,
    writer: &mut W,
    shutdown: &mut watch::Receiver<bool>,
) where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    loop {
        let line = tokio::select! {
            _ = shutdown.changed() => return,
            line = koushi_mcp::ipc::read_frame(reader) => match line {
                Ok(line) if !line.is_empty() => line,
                _ => return,
            },
        };
        let response = match decode_line::<koushi_mcp::wire::ClientMessage>(&line) {
            Ok(koushi_mcp::wire::ClientMessage::Request { id, method, params }) => {
                if !still_current(shared.broker.data_dir(), controller_id) {
                    return;
                }
                match handle(shared, &method, &params) {
                    Ok(value) => ServerMessage::success(id, value),
                    Err(error) => ServerMessage::failure(id, error),
                }
            }
            _ => {
                ServerMessage::failure(0, WireError::new(ErrorCode::Internal, "malformed request"))
            }
        };
        let Ok(encoded) = koushi_mcp::wire::encode_line(&response) else {
            return;
        };
        if writer.write_all(encoded.as_bytes()).await.is_err() || writer.flush().await.is_err() {
            return;
        }
    }
}
