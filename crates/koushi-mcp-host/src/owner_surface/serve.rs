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
use super::ops::Ops;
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

/// The closed request set of this stage.
enum Request {
    Status,
    ProfileList,
}

impl Request {
    fn parse(method: &str) -> Option<Self> {
        match method {
            "status" => Some(Self::Status),
            "profile/list" => Some(Self::ProfileList),
            _ => None,
        }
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
    Line {
        caller: caller.clone(),
        method: method.to_owned(),
        outcome: Outcome::Refused,
        reason,
        mutation: false,
    }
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
        let reply = respond(&ctx, &caller, &line).await;
        if !send(&mut writer, &reply).await {
            return;
        }
    }
}

/// Serves one frame: parse, audit, answer. (Every refusal is audited before its
/// reply is sent, so a peer that has the reply can rely on the line existing.)
/// A request that cannot be audited is
/// refused, so nothing is answered that the owner cannot later see.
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
    let Some(request) = Request::parse(&frame.method).filter(|_| frame.r#type == "request") else {
        audit(ctx, refused(caller, &frame.method, "not_in_owner_surface")).await;
        return refuse(
            "not_in_owner_surface",
            "this request is not in the owner surface",
        );
    };
    // Neither request takes a parameter; a listed field is not a way in.
    if !(frame.params.is_null() || frame.params.as_object().is_some_and(|o| o.is_empty())) {
        audit(ctx, refused(caller, &frame.method, "unknown_field")).await;
        return refuse("unknown_field", "this request takes no parameters");
    }
    let ops = Arc::clone(&ctx.ops);
    let answered = tokio::task::spawn_blocking(move || match request {
        Request::Status => Ok(ops.status()),
        Request::ProfileList => ops.profile_list(),
    })
    .await
    .unwrap_or_else(|_| Err(WireError::new_without_detail(ErrorCode::Internal)));
    let line = match &answered {
        Ok(_) => Line {
            caller: caller.clone(),
            method: frame.method.clone(),
            outcome: Outcome::Granted,
            reason: "ok",
            mutation: false,
        },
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
