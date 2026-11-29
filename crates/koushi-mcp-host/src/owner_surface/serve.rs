//! The owner listener and its connections.
//!
//! This is its own accept loop and its own connection handler, copied in shape
//! from `server::accept_loop` but sharing none of its state: a connection here
//! never sees `Shared`, `ClientIdentity` or the agent dispatcher, and the agent
//! handlers hold no `Ops`. That separation is the structure; no method name is
//! compared to keep an agent out. The hello and the request frame are their own
//! types and refuse unknown fields, so an agent hello or a `tools/call` does
//! not parse into them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use koushi_mcp::wire::{ErrorCode, PROTOCOL_VERSION, ServerMessage, WireError, encode_line};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::sync::{Semaphore, watch};

use super::audit::{Audit, Caller, Line, Outcome};
use super::mutate::Journal;
use super::ops::Ops;
use super::request::{Rejected, Request};
use super::store;

type Stream = tokio::net::UnixStream;

const HANDSHAKE: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(60);
/// Authenticated connections at once.
const AUTHENTICATED_SLOTS: usize = 4;
/// Connections that have not yet presented a credential. Counted apart from
/// the authenticated ones so a process that only holds sockets open cannot
/// starve the real dispatcher.
const PREAUTH_SLOTS: usize = 8;

pub(super) struct Context {
    pub(super) ops: Arc<Ops>,
    pub(super) audit: Arc<Audit>,
    pub(super) owner_dir: PathBuf,
    /// The app's own uid and the owner's extra ones.
    pub(super) allowed_uids: Vec<u32>,
    authenticated: Arc<Semaphore>,
    preauth: Arc<Semaphore>,
}

impl Context {
    pub(super) fn new(
        ops: Arc<Ops>,
        audit: Arc<Audit>,
        owner_dir: PathBuf,
        allowed_uids: Vec<u32>,
    ) -> Self {
        Self {
            ops,
            audit,
            owner_dir,
            allowed_uids,
            authenticated: Arc::new(Semaphore::new(AUTHENTICATED_SLOTS)),
            preauth: Arc::new(Semaphore::new(PREAUTH_SLOTS)),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    kind: String,
    secret: String,
}

impl std::fmt::Debug for Proof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proof")
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// The owner's hello. Not a variant of the agent hello, and the agent readers
/// have no field for it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerHello {
    r#type: String,
    protocol: u32,
    credential_id: String,
    proof: Proof,
}

/// One request frame. The method is parsed afterwards, against the closed set.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestFrame {
    r#type: String,
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Requests one connection may make in any sliding minute. Counted per
/// connection, apart from the audit: a refusal costs no audit line past the
/// first, so a flood cannot push history out of either file.
const REQUESTS_PER_MINUTE: usize = 60;
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// The sliding window of one connection.
struct Rate {
    stamps: std::collections::VecDeque<std::time::Instant>,
    /// Refusals in the current run of refusals, coalesced into one audit line.
    refused: u32,
}

impl Rate {
    fn new() -> Self {
        Self {
            stamps: std::collections::VecDeque::new(),
            refused: 0,
        }
    }

    /// Counts a request; `false` when it is over the limit.
    fn admit(&mut self, now: std::time::Instant) -> bool {
        while self
            .stamps
            .front()
            .is_some_and(|first| now.duration_since(*first) >= RATE_WINDOW)
        {
            self.stamps.pop_front();
        }
        if self.stamps.len() >= REQUESTS_PER_MINUTE {
            return false;
        }
        self.stamps.push_back(now);
        true
    }
}

/// Whether `uid` may open the socket. Checked before a connection slot is
/// allocated, so a process of another user cannot occupy one.
pub(super) fn peer_allowed(uid: u32, allowed: &[u32]) -> bool {
    allowed.contains(&uid)
}

async fn audit(ctx: &Arc<Context>, line: Line) -> bool {
    let audit = Arc::clone(&ctx.audit);
    let written = tokio::task::spawn_blocking(move || audit.record(&line))
        .await
        .is_ok_and(|result| result.is_ok());
    if !written {
        koushi_diagnostics::record(
            koushi_diagnostics::DiagnosticEvent::new(
                koushi_diagnostics::DiagnosticLevel::Warn,
                "mcp.owner_surface",
                "audit",
            )
            .field(koushi_diagnostics::DiagnosticField::token(
                "reason",
                "audit_unavailable",
            )),
        );
    }
    written
}

fn refused(caller: &Caller, method: &str, reason: &'static str) -> Line {
    Line::new(caller.clone(), method, Outcome::Refused, reason, false)
}

async fn send(writer: &mut (impl AsyncWriteExt + Unpin), message: &ServerMessage) -> bool {
    let Ok(encoded) = encode_line(message) else {
        return false;
    };
    writer.write_all(encoded.as_bytes()).await.is_ok() && writer.flush().await.is_ok()
}

fn error(code: ErrorCode, reason: &str, message: &str) -> ServerMessage {
    ServerMessage::Error {
        code,
        message: message.to_owned(),
        reason: Some(reason.to_owned()),
        supported: None,
    }
}

/// Accepts until `stop` or shutdown, then waits for the connections, which
/// watch the same signals.
pub(super) async fn accept_loop(
    listener: tokio::net::UnixListener,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            stopped = stop.changed() => {
                if stopped.is_err() || *stop.borrow() {
                    break;
                }
            }
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                };
                let Ok(cred) = stream.peer_cred() else { continue };
                let caller = Caller {
                    uid: Some(cred.uid()),
                    gid: Some(cred.gid()),
                    pid: cred.pid(),
                    credential_id: None,
                };
                if !peer_allowed(cred.uid(), &ctx.allowed_uids) {
                    audit(&ctx, refused(&caller, "connect", "peer_rejected")).await;
                    continue;
                }
                let Ok(permit) = Arc::clone(&ctx.preauth).try_acquire_owned() else {
                    audit(&ctx, refused(&caller, "connect", "connection_limit")).await;
                    continue;
                };
                connections.spawn(connection(
                    stream,
                    caller,
                    permit,
                    Arc::clone(&ctx),
                    stop.clone(),
                    shutdown.clone(),
                ));
            }
        }
    }
    drop(listener);
    while connections.join_next().await.is_some() {}
}

async fn connection(
    stream: Stream,
    mut caller: Caller,
    preauth: tokio::sync::OwnedSemaphorePermit,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (read_half, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    // The hello. Every way of failing it gets the same reply, so the peer
    // cannot tell a wrong secret from an unknown id from a hello that is not
    // the owner's at all; only the audit line, which it cannot read, differs.
    let line = match tokio::time::timeout(HANDSHAKE, koushi_mcp::ipc::read_frame(&mut reader)).await
    {
        Ok(Ok(line)) if !line.is_empty() => line,
        Ok(_) => return,
        Err(_) => {
            audit(&ctx, refused(&caller, "hello", "handshake_timeout")).await;
            return;
        }
    };
    let rejected = error(
        ErrorCode::Unauthorized,
        "owner_credential",
        "the owner credential was refused",
    );
    let Ok(hello) = serde_json::from_str::<OwnerHello>(&line) else {
        audit(&ctx, refused(&caller, "hello", "not_owner_hello")).await;
        send(&mut writer, &rejected).await;
        return;
    };
    let owner_dir = ctx.owner_dir.clone();
    let (id, secret, kind_ok) = (
        hello.credential_id.clone(),
        hello.proof.secret.clone(),
        hello.r#type == "hello" && hello.proof.kind == "secret",
    );
    let authenticated =
        tokio::task::spawn_blocking(move || store::authenticate(&owner_dir, &id, &secret))
            .await
            .ok()
            .flatten();
    let Some(credential_id) = authenticated.filter(|_| kind_ok) else {
        audit(&ctx, refused(&caller, "hello", "bad_credential")).await;
        send(&mut writer, &rejected).await;
        return;
    };
    caller.credential_id = Some(credential_id);
    if hello.protocol != PROTOCOL_VERSION {
        send(
            &mut writer,
            &error(
                ErrorCode::Unsupported,
                "protocol_version",
                "unsupported protocol",
            ),
        )
        .await;
        audit(&ctx, refused(&caller, "hello", "protocol_version")).await;
        return;
    }
    drop(preauth);
    let Ok(_slot) = Arc::clone(&ctx.authenticated).try_acquire_owned() else {
        send(
            &mut writer,
            &error(
                ErrorCode::Busy,
                "connection_limit",
                "too many owner connections",
            ),
        )
        .await;
        audit(&ctx, refused(&caller, "hello", "connection_limit")).await;
        return;
    };
    if !send(
        &mut writer,
        &ServerMessage::HelloOk {
            protocol: PROTOCOL_VERSION,
            connection_id: format!("owner-{}", std::process::id()),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    )
    .await
    {
        return;
    }

    let mut rate = Rate::new();
    loop {
        let line = tokio::select! {
            _ = stop.changed() => {
                // Switched off: one closed error, then the end.
                send(&mut writer, &error(ErrorCode::Unauthorized, "surface_off", "the owner surface was switched off")).await;
                return;
            }
            _ = shutdown.changed() => return,
            line = tokio::time::timeout(IDLE, koushi_mcp::ipc::read_frame(&mut reader)) => match line {
                Ok(Ok(line)) if !line.is_empty() => line,
                _ => return,
            },
        };
        // A rotated credential ends the connection: its next request is refused
        // once, and then it is closed. A request already running when the
        // owner rotated has completed; none starts after it.
        let current = {
            let owner_dir = ctx.owner_dir.clone();
            tokio::task::spawn_blocking(move || store::current_id(&owner_dir))
                .await
                .ok()
                .flatten()
        };
        if current != caller.credential_id {
            audit(&ctx, refused(&caller, "request", "credential_rotated")).await;
            send(
                &mut writer,
                &error(
                    ErrorCode::Unauthorized,
                    "credential_rotated",
                    "the owner credential was replaced",
                ),
            )
            .await;
            return;
        }
        if !rate.admit(std::time::Instant::now()) {
            rate.refused += 1;
            // One line for the run, not one per refused request.
            if rate.refused == 1 {
                audit(&ctx, refused(&caller, "request", "rate_limited")).await;
            }
            let reply = ServerMessage::failure(
                request_id(&line),
                WireError::with_reason(
                    ErrorCode::Busy,
                    "rate_limited",
                    "too many requests; at most 60 a minute",
                ),
            );
            if !send(&mut writer, &reply).await {
                return;
            }
            continue;
        }
        if rate.refused > 1 {
            let mut summary = refused(&caller, "request", "rate_limited");
            summary.detail = Some(serde_json::json!({"coalesced": rate.refused}));
            audit(&ctx, summary).await;
        }
        rate.refused = 0;
        let reply = respond(&ctx, &caller, &line).await;
        if !send(&mut writer, &reply).await {
            return;
        }
    }
}

/// The id of a frame, for a reply to a request that is not served.
fn request_id(line: &str) -> u64 {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|value| value.get("id").and_then(Value::as_u64))
        .unwrap_or(0)
}

/// Serves one frame: parse, audit, answer. (Every refusal is audited before its
/// reply is sent, so a peer that has the reply can rely on the line existing.)
/// A read that cannot be audited is refused, and so is a mutation (except
/// `revoke`), so nothing is answered that the owner cannot later see.
async fn respond(ctx: &Arc<Context>, caller: &Caller, line: &str) -> ServerMessage {
    let Ok(frame) = serde_json::from_str::<RequestFrame>(line) else {
        audit(ctx, refused(caller, "?", "unparseable_frame")).await;
        return ServerMessage::failure(
            0,
            WireError::with_reason(
                ErrorCode::Unsupported,
                "unparseable_frame",
                "not a request of the owner surface",
            ),
        );
    };
    let id = frame.id;
    let refuse = |reason: &'static str, message: &str| {
        ServerMessage::failure(
            id,
            WireError::with_reason(ErrorCode::Unsupported, reason, message),
        )
    };
    let parsed = if frame.r#type == "request" {
        Request::parse(&frame.method, &frame.params)
    } else {
        Err(Rejected::NotListed)
    };
    let request = match parsed {
        Ok(request) => request,
        Err(Rejected::NotListed) => {
            audit(ctx, refused(caller, &frame.method, "not_in_owner_surface")).await;
            return refuse(
                "not_in_owner_surface",
                "this request is not in the owner surface",
            );
        }
        Err(Rejected::UnknownField) => {
            audit(ctx, refused(caller, &frame.method, "unknown_field")).await;
            return refuse("unknown_field", "a field this request does not list");
        }
        Err(Rejected::InvalidParams) => {
            audit(ctx, refused(caller, &frame.method, "invalid_params")).await;
            return refuse("invalid_params", "the parameters are not valid");
        }
    };
    if request.is_mutation() {
        return mutate(ctx, caller, id, &frame.method, request).await;
    }
    let ops = Arc::clone(&ctx.ops);
    let answered = tokio::task::spawn_blocking(move || match request {
        Request::Status => Ok(ops.status()),
        _ => ops.profile_list(),
    })
    .await
    .unwrap_or_else(|_| Err(WireError::new_without_detail(ErrorCode::Internal)));
    let line = match &answered {
        Ok(_) => Line::new(caller.clone(), &frame.method, Outcome::Granted, "ok", false),
        Err(_) => refused(caller, &frame.method, "unavailable"),
    };
    if !audit(ctx, line).await {
        return ServerMessage::failure(
            id,
            WireError::with_reason(
                ErrorCode::Internal,
                "audit_unavailable",
                "the request could not be audited",
            ),
        );
    }
    match answered {
        Ok(value) => ServerMessage::success(id, value),
        Err(error) => ServerMessage::failure(id, error),
    }
}

/// A mutation: `intent` line, effect, outcome line (see `mutate::Journal`).
async fn mutate(
    ctx: &Arc<Context>,
    caller: &Caller,
    id: u64,
    method: &str,
    request: Request,
) -> ServerMessage {
    let journal = Journal::new(Arc::clone(&ctx.audit), caller.clone(), method);
    let result = ctx.ops.mutate(request, &journal).await;
    let written = journal.finish(&result).await;
    match result {
        // The effect has happened; a missing outcome line is reported loudly by
        // the journal and does not turn a success into a failure.
        Ok(value) => {
            let _ = written;
            ServerMessage::success(id, value)
        }
        Err(refuse) => ServerMessage::failure(id, refuse.into_wire()),
    }
}
