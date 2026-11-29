//! Local socket client used by the launcher.
//!
//! One connection per client session. The launcher re-reads `endpoint.json` on
//! every reconnect, so a Koushi restart with a fresh token needs no client
//! restart: the next call reconnects and presents the new token.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::endpoint;
use crate::wire::{
    ClientInfo, ClientMessage, EndpointFile, ErrorCode, LEGACY_PROTOCOL, MAX_FRAME_BYTES,
    PROTOCOL_VERSION, ProfileHello, ServerMessage, WireError, decode_line, encode_line,
};

#[cfg(unix)]
type Stream = tokio::net::UnixStream;
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;

/// `tokio::io::split` halves: the platform stream types have no portable owned
/// split (named pipes have none at all).
type ReadHalf = tokio::io::ReadHalf<Stream>;
type WriteHalf = tokio::io::WriteHalf<Stream>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Covers the app's 50 s maximum long poll plus settlement overhead.
const CALL_TIMEOUT: Duration = Duration::from_secs(70);

/// A live IPC connection. Owned by the single stdio loop, so never shared.
pub struct Client {
    reader: BufReader<ReadHalf>,
    writer: WriteHalf,
    next_id: u64,
    /// Push frames that arrived while a response was awaited, in order. Only
    /// a subscribed connection ever receives any.
    pending: std::collections::VecDeque<ServerMessage>,
}

async fn open(endpoint_path: &EndpointFile) -> Result<Stream, WireError> {
    open_transport(&endpoint_path.endpoint, true).await
}

/// Opens the transport. `owner_only` is the shared socket's rule: the token is
/// never sent to another OS user or a non-socket. A per-profile socket
/// (`owner_only = false`) is a bind-mounted file whose owner and group the host
/// chose; inside a container its uid is whatever the mapping makes it, and the
/// only thing worth checking is that it is a socket.
async fn open_transport(path: &str, owner_only: bool) -> Result<Stream, WireError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let unavailable = || WireError::new_without_detail(ErrorCode::KoushiUnavailable);
        let metadata = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
        // SAFETY: geteuid has no preconditions and returns this process's UID.
        let uid = unsafe { libc::geteuid() };
        if !metadata.file_type().is_socket()
            || (owner_only && (metadata.uid() != uid || metadata.mode() & 0o022 != 0))
        {
            return Err(unavailable());
        }
        let stream = tokio::net::UnixStream::connect(path)
            .await
            .map_err(|_| unavailable())?;
        if owner_only && stream.peer_cred().map_err(|_| unavailable())?.uid() != uid {
            return Err(unavailable());
        }
        Ok(stream)
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;
        let _ = owner_only;
        let stream = loop {
            match ClientOptions::new().open(path) {
                Ok(stream) => break stream,
                // A connected instance can be busy while the host creates
                // the next one. The outer CONNECT_TIMEOUT bounds this wait.
                Err(error)
                    if error.raw_os_error()
                        == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) =>
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(_) => return Err(WireError::new_without_detail(ErrorCode::KoushiUnavailable)),
            }
        };
        crate::windows_security::validate_pipe(&stream)
            .map_err(|_| WireError::new_without_detail(ErrorCode::Unauthorized))?;
        Ok(stream)
    }
}

/// Connects and completes the `hello` handshake as an unprofiled launcher,
/// which speaks protocol 1 so it still works against an older host.
pub async fn connect(path: &Path, client: ClientInfo) -> Result<Client, WireError> {
    connect_with_profile(path, client, None).await
}

/// Connects and completes the `hello` handshake. A profile needs protocol 2;
/// without one the launcher keeps sending protocol 1.
pub async fn connect_with_profile(
    path: &Path,
    client: ClientInfo,
    profile: Option<ProfileHello>,
) -> Result<Client, WireError> {
    connect_with_credentials(path, client, profile, None).await
}

/// Connects as a host controller (#2157): the daemon that starts and stops
/// agent containers narrows a profile's allowed rooms for a job with it.
pub async fn connect_as_controller(
    path: &Path,
    client: ClientInfo,
    controller: ProfileHello,
) -> Result<Client, WireError> {
    connect_with_credentials(path, client, None, Some(controller)).await
}

async fn connect_with_credentials(
    path: &Path,
    client: ClientInfo,
    profile: Option<ProfileHello>,
    controller: Option<ProfileHello>,
) -> Result<Client, WireError> {
    let requested = if profile.is_some() || controller.is_some() {
        PROTOCOL_VERSION
    } else {
        LEGACY_PROTOCOL
    };
    let endpoint_file = endpoint::read(path)
        .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;

    let stream = tokio::time::timeout(CONNECT_TIMEOUT, open(&endpoint_file))
        .await
        .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))??;
    handshake(
        stream,
        requested,
        endpoint_file.token,
        client,
        profile,
        controller,
    )
    .await
}

/// Connects to one profile's own socket (#2156), the file the host bind-mounts
/// into the agent's container. The socket is the credential: the host serves
/// exactly one profile on it, so the hello carries no token (the container has
/// no `endpoint.json`) and no secret. Protocol 2 only.
pub async fn connect_profile_socket(
    socket_path: &Path,
    client: ClientInfo,
) -> Result<Client, WireError> {
    let path = socket_path.to_string_lossy().into_owned();
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, open_transport(&path, false))
        .await
        .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))??;
    handshake(stream, PROTOCOL_VERSION, String::new(), client, None, None).await
}

async fn handshake(
    stream: Stream,
    requested: u32,
    token: String,
    client: ClientInfo,
    profile: Option<ProfileHello>,
    controller: Option<ProfileHello>,
) -> Result<Client, WireError> {
    let (read_half, writer) = tokio::io::split(stream);
    let mut client_socket = Client {
        reader: BufReader::new(read_half),
        writer,
        next_id: 1,
        pending: std::collections::VecDeque::new(),
    };

    let hello = ClientMessage::Hello {
        protocol: requested,
        token,
        client,
        profile,
        controller,
    };
    let line =
        encode_line(&hello).map_err(|_| WireError::new_without_detail(ErrorCode::Internal))?;
    client_socket
        .writer
        .write_all(line.as_bytes())
        .await
        .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;
    client_socket
        .writer
        .flush()
        .await
        .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;

    match client_socket.read_message().await? {
        ServerMessage::HelloOk { protocol, .. } if protocol == requested => {}
        ServerMessage::HelloOk { .. } => {
            return Err(WireError::with_reason(
                ErrorCode::Unsupported,
                "protocol_version",
                "the running Koushi speaks an unsupported bridge protocol",
            ));
        }
        // A host from before protocol 2 answers a protocol 2 hello with a bare
        // `unsupported`; that is "host older than the protocol I need".
        ServerMessage::Error {
            code: ErrorCode::Unsupported,
            reason: None,
            ..
        } if requested > LEGACY_PROTOCOL => {
            return Err(WireError::with_reason(
                ErrorCode::Unsupported,
                "protocol_version",
                "the running Koushi is older than this launcher needs; update Koushi",
            ));
        }
        ServerMessage::Error {
            code,
            message,
            reason,
            ..
        } => {
            return Err(WireError {
                code,
                message,
                reason,
            });
        }
        other => {
            return Err(WireError::new(
                ErrorCode::Internal,
                format!("unexpected handshake reply: {other:?}"),
            ));
        }
    }

    Ok(client_socket)
}

impl Client {
    async fn read_message(&mut self) -> Result<ServerMessage, WireError> {
        let line = tokio::time::timeout(CALL_TIMEOUT, read_frame(&mut self.reader))
            .await
            .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?
            .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;
        if line.is_empty() {
            return Err(WireError::new_without_detail(ErrorCode::KoushiUnavailable));
        }
        decode_line(&line).map_err(|_| WireError::new_without_detail(ErrorCode::Internal))
    }

    /// Sends one request and waits for its response.
    pub async fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, WireError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let line = encode_line(&ClientMessage::Request {
            id,
            method: method.to_owned(),
            params,
        })
        .map_err(|_| WireError::new_without_detail(ErrorCode::Internal))?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(WireError::new_without_detail(ErrorCode::Unsupported));
        }
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;
        self.writer
            .flush()
            .await
            .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;

        loop {
            match self.read_message().await? {
                ServerMessage::Response {
                    id: got,
                    ok,
                    result,
                    error,
                } if got == id => {
                    return if ok {
                        Ok(result.unwrap_or(serde_json::Value::Null))
                    } else {
                        Err(error
                            .unwrap_or_else(|| WireError::new_without_detail(ErrorCode::Internal)))
                    };
                }
                // One request is in flight at a time, so a mismatched id is a
                // protocol violation rather than something to resynchronize.
                ServerMessage::Response { .. } => {
                    return Err(WireError::new_without_detail(ErrorCode::Internal));
                }
                ServerMessage::Error {
                    code,
                    message,
                    reason,
                    ..
                } => {
                    return Err(WireError {
                        code,
                        message,
                        reason,
                    });
                }
                // A subscribed connection can be pushed to between a request
                // and its response; keep the frame for `next_frame`.
                frame @ (ServerMessage::Push { .. }
                | ServerMessage::SubEnd { .. }
                | ServerMessage::WakeBudgetExceeded { .. }) => self.pending.push_back(frame),
                ServerMessage::HelloOk { .. } => {
                    return Err(WireError::new_without_detail(ErrorCode::Internal));
                }
            }
        }
    }

    /// The next push-side frame of a subscribed connection, waiting as long as
    /// the stream is idle. A closed socket is `koushi_unavailable`.
    pub async fn next_frame(&mut self) -> Result<ServerMessage, WireError> {
        if let Some(frame) = self.pending.pop_front() {
            return Ok(frame);
        }
        let line = read_frame(&mut self.reader)
            .await
            .map_err(|_| WireError::new_without_detail(ErrorCode::KoushiUnavailable))?;
        if line.is_empty() {
            return Err(WireError::new_without_detail(ErrorCode::KoushiUnavailable));
        }
        decode_line(&line).map_err(|_| WireError::new_without_detail(ErrorCode::Internal))
    }
}

/// Read one frame with the limit applied before allocation, even without LF.
/// Reused by both local bridge peers; a rejected stream must be closed.
pub async fn read_frame<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_FRAME_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid frame"))
}
