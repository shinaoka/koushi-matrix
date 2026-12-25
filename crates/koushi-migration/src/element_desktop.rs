//! Element Desktop's own room-key export over the Chrome DevTools Protocol.
//!
//! Element Desktop keeps its E2EE room keys in Chromium's IndexedDB, which
//! cannot be read from outside the app. Its webapp can export them, so Koushi
//! relaunches Element with a loopback debugging port, calls the export over
//! CDP, and closes that port again. Nothing here writes key material to disk,
//! and no error carries a path, a token, or a key.
//!
//! Residual risk: the loopback port is unowned between allocation and Chromium
//! binding it. The page URL allowlist and the account check are not proof of
//! process identity. A missing `mxMatrixClientPeg` fails closed, but a local
//! process that binds the port first can impersonate the expected CDP target.

use super::MigrationElementDesktop;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{
    future::Future,
    net::Ipv4Addr,
    path::Path,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

const BUNDLE: &str = "/Applications/Element.app/Contents/MacOS/Element";
/// `CFBundleIdentifier` of Element Desktop (`/Applications/Element.app`).
const ELEMENT_BUNDLE_ID: &str = "im.riot.app";
/// Part of the bundle executable's argv, as `pgrep -f` sees it.
const PROCESS_MATCH: &str = "Element.app/Contents/MacOS/Element";
/// The Linux package's executable name, as `pgrep -f` sees it.
const LINUX_PROCESS_MATCH: &str = "element-desktop";
/// Where the Linux packages install the executable, in package order.
const LINUX_BUNDLES: [&str; 4] = [
    "/usr/bin/element-desktop",
    "/usr/local/bin/element-desktop",
    "/opt/Element/element-desktop",
    "/snap/bin/element-desktop",
];
/// Opt-in of a client that offers the import as [`ElementImport::OptIn`]. The
/// detection answers with `import_enabled` so the UI hides the route, and
/// `stage_element_desktop` refuses on its own.
pub(crate) const IMPORT_FLAG_ENV: &str = "KOUSHI_ENABLE_ELEMENT_DESKTOP_IMPORT";
/// Page URLs that mean "the Element webapp is loaded".
const WEBAPP_URLS: [&str; 2] = ["vector://vector/webapp", "https://app.element.io/"];
/// Element's active Matrix user id, read in the same CDP session before
/// exporting room keys (#1879 P0-3). A missing `mxMatrixClientPeg` or signed-out
/// Element fails closed; the reported account must match before export.
const USER_ID_EXPRESSION: &str = "mxMatrixClientPeg.get().getUserId()";
/// Element's export entry points, current SDK first.
const EXPRESSIONS: [&str; 2] = [
    "mxMatrixClientPeg.get().getCrypto().exportRoomKeys().then(k => JSON.stringify(k))",
    "mxMatrixClientPeg.get().exportRoomKeys().then(k => JSON.stringify(k))",
];
const EXPORT_DEADLINE: Duration = Duration::from_secs(90);
const QUIT_DEADLINE: Duration = Duration::from_secs(10);
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// One quit/export/launch sequence at a time. Two windows importing at once
/// would interleave them — one relaunching Element while the other has just
/// asked it to quit — and can leave the user's app closed (#1879).
static EXPORT_IN_FLIGHT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Bounded polling for the process to appear or disappear. Element is never
/// force-killed, so every wait is a deadline plus an interval; both are
/// parameters so a test does not sleep for ten seconds.
#[derive(Clone, Copy, Debug)]
pub(super) struct Wait {
    deadline: Duration,
    interval: Duration,
}

const QUIT_WAIT: Wait = Wait {
    deadline: QUIT_DEADLINE,
    interval: POLL_INTERVAL,
};

#[cfg(test)]
impl Wait {
    /// The same polling shape without the ten-second deadline.
    pub(super) const fn short() -> Self {
        Self {
            deadline: Duration::from_millis(50),
            interval: Duration::from_millis(1),
        }
    }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementDesktopError {
    NotInstalled,
    ExportUnavailable,
    /// Element Desktop is signed in to a different Matrix account than the
    /// Koushi session receiving the keys (#1879 P0-3).
    AccountMismatch,
    AlreadyRunning,
    QuitFailed,
    LaunchFailed,
    InvalidEndpoint,
    /// No page target with the Element webapp URL appeared before the deadline.
    NoWebappTarget,
    Timeout,
}

impl ElementDesktopError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotInstalled => "migration_element_desktop_not_installed",
            Self::ExportUnavailable => "migration_element_desktop_export_unavailable",
            Self::AccountMismatch => "migration_element_desktop_account_mismatch",
            Self::AlreadyRunning => "migration_element_desktop_already_running",
            Self::QuitFailed => "migration_element_desktop_quit_failed",
            Self::LaunchFailed => "migration_element_desktop_launch_failed",
            Self::InvalidEndpoint => "migration_element_desktop_invalid_endpoint",
            Self::NoWebappTarget => "migration_element_desktop_no_webapp_target",
            Self::Timeout => "migration_element_desktop_timeout",
        }
    }
}

/// Result of comparing Element Desktop's active Matrix user id against the
/// signed-in Koushi session user id (#1879 P0-3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AccountMatch {
    /// Both sides name the same Matrix user id.
    Matched,
    /// Element reported a valid Matrix user id belonging to a different account.
    Mismatch,
    /// Element did not report a usable Matrix user id (`mxMatrixClientPeg`
    /// missing, signed out, null, blank, or malformed), or the Koushi session
    /// user id was invalid. Fails closed.
    Unavailable,
}

/// Decides whether Element Desktop's signed-in account matches the Koushi
/// session receiving the keys (#1879 P0-3).
///
/// Comparison is exact (Matrix localparts are case-sensitive in the spec, and
/// surrounding whitespace is trimmed only so stray padding cannot cause false
/// negatives without folding distinct accounts). Missing, blank, or malformed
/// values fail closed as [`AccountMatch::Unavailable`].
pub(super) fn check_account_match(
    element_user_id: Option<&str>,
    session_user_id: &str,
) -> AccountMatch {
    let session = session_user_id.trim();
    if !is_matrix_user_id(session) {
        return AccountMatch::Unavailable;
    }
    let Some(element) = element_user_id
        .map(str::trim)
        .filter(|id| is_matrix_user_id(id))
    else {
        return AccountMatch::Unavailable;
    };
    if element == session {
        AccountMatch::Matched
    } else {
        AccountMatch::Mismatch
    }
}

/// Minimal structural check for a Matrix user id (`@localpart:server`).
fn is_matrix_user_id(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('@') else {
        return false;
    };
    let Some((localpart, server)) = rest.split_once(':') else {
        return false;
    };
    !localpart.is_empty() && !server.is_empty() && !value.chars().any(char::is_whitespace)
}

/// What detection found, before it is turned into the DTO. Split out so the
/// installed/running/unavailable combinations are testable off the platform.
#[derive(Clone, Copy, Debug)]
pub(super) struct DetectionFacts {
    pub(super) installed: bool,
    pub(super) running: bool,
    pub(super) import_supported: bool,
    pub(super) import_enabled: bool,
}

pub(super) fn describe(facts: DetectionFacts) -> MigrationElementDesktop {
    let installed = facts.installed;
    let importable = installed && facts.import_supported && facts.import_enabled;
    MigrationElementDesktop {
        installed,
        // A process without the application is not a source to offer.
        running: installed && facts.running,
        import_supported: facts.import_supported,
        import_enabled: facts.import_enabled,
        unavailable_reason: if importable || !installed {
            None
        } else if !facts.import_supported {
            Some("migration_element_desktop_platform_unsupported")
        } else {
            Some("migration_element_desktop_import_disabled")
        },
    }
}

/// Whether a client offers the Element Desktop import.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElementImport {
    /// Only where the user has set the import flag.
    OptIn,
    /// To everyone. The user is still asked before each import.
    Offered,
}

impl ElementImport {
    pub(super) fn enabled(self) -> bool {
        match self {
            Self::OptIn => import_flag_enabled(std::env::var(IMPORT_FLAG_ENV).ok().as_deref()),
            Self::Offered => true,
        }
    }
}

pub(super) fn detect(import: ElementImport) -> MigrationElementDesktop {
    let installed = install_path().is_some_and(|path| path.exists());
    describe(DetectionFacts {
        installed,
        running: installed && is_running(),
        import_supported: cfg!(target_os = "macos"),
        import_enabled: import.enabled(),
    })
}

pub(super) fn import_flag_enabled(value: Option<&str>) -> bool {
    matches!(value, Some("1"))
}

/// The executable this platform would launch, whether or not it exists.
fn install_path() -> Option<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        return Some(std::path::PathBuf::from(BUNDLE));
    }
    if cfg!(target_os = "windows") {
        return windows_install_candidates(std::env::var("LOCALAPPDATA").ok().as_deref())
            .into_iter()
            .find(|path| path.exists());
    }
    linux_install_path(|path| path.exists())
}

/// `Element.exe` under the per-user install root. Split from `install_path` so
/// the Windows layout is checked from any host.
pub(super) fn windows_install_candidates(local_appdata: Option<&str>) -> Vec<std::path::PathBuf> {
    let mut candidates = vec![std::path::PathBuf::from(
        r"C:\Program Files\Element\Element.exe",
    )];
    if let Some(root) = local_appdata {
        candidates.push(
            std::path::Path::new(root)
                .join("Programs")
                .join("element-desktop")
                .join("Element.exe"),
        );
    }
    candidates
}

/// First Linux bundle that exists, in package-manager order.
pub(super) fn linux_install_path(exists: impl Fn(&Path) -> bool) -> Option<std::path::PathBuf> {
    LINUX_BUNDLES
        .iter()
        .map(Path::new)
        .find(|path| exists(path))
        .map(Path::to_path_buf)
}

/// `tasklist` prints one line per process; anything naming `Element.exe` is the
/// desktop app. Matched case-insensitively because Windows report the name as
/// the image was launched.
pub(super) fn tasklist_lists_element(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.to_ascii_lowercase().contains("element.exe"))
}

/// `pgrep` answers in milliseconds, so this stays one synchronous path instead
/// of a second async copy for the polling loops.
fn is_running() -> bool {
    if cfg!(target_os = "windows") {
        return std::process::Command::new("tasklist")
            .output()
            .is_ok_and(|output| tasklist_lists_element(&String::from_utf8_lossy(&output.stdout)));
    }
    let pattern = if cfg!(target_os = "macos") {
        PROCESS_MATCH
    } else {
        LINUX_PROCESS_MATCH
    };
    std::process::Command::new("pgrep")
        .args(["-f", pattern])
        .output()
        .is_ok_and(|output| output.status.success())
}

pub(super) async fn export_room_keys(
    expected_user_id: &str,
) -> Result<Vec<Value>, ElementDesktopError> {
    with_relaunched_element(&MacElement, QUIT_WAIT, &EXPORT_IN_FLIGHT, |port| {
        export_from_devtools(port, expected_user_id, EXPORT_DEADLINE)
    })
    .await
}

/// What the quit/launch sequence needs from Element itself. Split from the CDP
/// conversation so the bookkeeping around the export — quit, restore, relaunch
/// — is testable without an Element installation (#1879).
pub(super) trait ElementHost {
    fn installed(&self) -> bool;
    fn is_running(&self) -> bool;
    /// Asks the running app to quit; `false` when the request could not be issued
    /// at all.
    async fn request_quit(&self) -> bool;
    /// Starts the app the way the user had it; `false` when the launcher
    /// reported failure.
    async fn open(&self) -> bool;
    /// Starts the app with a DevTools port; `false` when the spawn failed.
    async fn launch_with_devtools(&self, port: u16) -> bool;
    async fn free_port(&self) -> Option<u16>;
}

pub(super) struct MacElement;

impl MacElement {
    /// Quit request for the app with this bundle id (a parameter so a test never
    /// quits the Element the user has open).
    ///
    /// `NSRunningApplication::terminate` asks the app to quit without Koushi
    /// sending it an Apple Event, so it needs no TCC Automation consent, no
    /// `com.apple.security.automation.apple-events` entitlement and no
    /// `NSAppleEventsUsageDescription`: the `osascript` request this replaces is
    /// refused under the hardened runtime with empty entitlements (#1879).
    /// Nothing running is not a failure: the bounded `is_running` wait that
    /// follows decides.
    #[cfg(target_os = "macos")]
    pub(super) async fn request_quit_for(&self, bundle_id: &str) -> bool {
        use objc2_app_kit::NSRunningApplication;
        use objc2_foundation::NSString;

        let instances = NSRunningApplication::runningApplicationsWithBundleIdentifier(
            &NSString::from_str(bundle_id),
        );
        // `terminate` reports whether the request was delivered, not whether the
        // app has quit yet; the first refusal stops the walk and is reported.
        instances.iter().all(|app| app.terminate())
    }

    /// Import is macOS-only (`installed` is false elsewhere), so no quit is ever
    /// requested; the AppKit crates are macOS-only dependencies.
    #[cfg(not(target_os = "macos"))]
    pub(super) async fn request_quit_for(&self, _bundle_id: &str) -> bool {
        false
    }
}

impl ElementHost for MacElement {
    fn installed(&self) -> bool {
        cfg!(target_os = "macos") && Path::new(BUNDLE).is_file()
    }

    fn is_running(&self) -> bool {
        is_running()
    }

    async fn request_quit(&self) -> bool {
        self.request_quit_for(ELEMENT_BUNDLE_ID).await
    }

    async fn open(&self) -> bool {
        tokio::process::Command::new("open")
            .args(["-a", "Element"])
            .status()
            .await
            .is_ok_and(|status| status.success())
    }

    async fn launch_with_devtools(&self, port: u16) -> bool {
        tokio::process::Command::new(BUNDLE)
            .arg(format!("--remote-debugging-port={port}"))
            .spawn()
            .is_ok()
    }

    async fn free_port(&self) -> Option<u16> {
        free_port().await
    }
}

/// Runs `export` against an Element that holds a debugging port, and puts the
/// app back exactly as it was found — on every path that already returns an
/// error too (#1879).
pub(super) async fn with_relaunched_element<H, F, Fut>(
    host: &H,
    wait: Wait,
    in_flight: &tokio::sync::Mutex<()>,
    export: F,
) -> Result<Vec<Value>, ElementDesktopError>
where
    H: ElementHost + ?Sized,
    F: FnOnce(u16) -> Fut,
    Fut: Future<Output = Result<Vec<Value>, ElementDesktopError>>,
{
    let _single_flight = in_flight
        .try_lock()
        .map_err(|_| ElementDesktopError::AlreadyRunning)?;
    if !host.installed() {
        return Err(ElementDesktopError::NotInstalled);
    }
    // The debugging port only exists on a started instance, so a running
    // Element has to go first; it comes back open once the export is done.
    let was_running = host.is_running();
    if was_running {
        quit(host, wait).await?;
    }
    let Some(port) = host.free_port().await else {
        // Element was quit to free the port and no port could be taken.
        restore(host, wait, was_running).await;
        return Err(ElementDesktopError::LaunchFailed);
    };
    if !host.launch_with_devtools(port).await {
        restore(host, wait, was_running).await;
        return Err(ElementDesktopError::LaunchFailed);
    }
    let keys = export(port).await;
    // Close the port again even when the export failed.
    let quit_result = quit(host, wait).await;
    // #1879: this result used to be dropped, so an Element that ignored the quit
    // request read as a successful import. A quit that did not complete leaves
    // Element running on the debugging port, and relaunching would only start a
    // second instance: report it and stop.
    quit_result?;
    if was_running {
        // Reopening the user's Element is part of the job: an export cannot be
        // handed over from a window that closed their app. This failure wins over
        // an export error because it is the one the user has to act on.
        relaunch(host, wait).await?;
    }
    keys
}

async fn quit<H: ElementHost + ?Sized>(host: &H, wait: Wait) -> Result<(), ElementDesktopError> {
    // TODO(#1879): closing a page is not closing the app, and an app that keeps
    // running is only reported, never escalated. Whether `terminate()` is honoured
    // by a real Element with a DevTools page open is unverified.
    if !host.request_quit().await {
        return Err(ElementDesktopError::QuitFailed);
    }
    if !wait_until(wait, || !host.is_running()).await {
        // Never force-kill: an unanswered quit is reported, not escalated.
        return Err(ElementDesktopError::QuitFailed);
    }
    Ok(())
}

async fn relaunch<H: ElementHost + ?Sized>(
    host: &H,
    wait: Wait,
) -> Result<(), ElementDesktopError> {
    // Both launcher failures are reported: a non-zero `open` status, and a
    // process that never appears afterwards (#1879).
    if !host.open().await {
        return Err(ElementDesktopError::LaunchFailed);
    }
    if !wait_until(wait, || host.is_running()).await {
        return Err(ElementDesktopError::LaunchFailed);
    }
    Ok(())
}

/// Best-effort restore on a path that already returns an error of its own: that
/// error says why, and Element was only quit to free the port.
async fn restore<H: ElementHost + ?Sized>(host: &H, wait: Wait, was_running: bool) {
    if was_running {
        let _ = relaunch(host, wait).await;
    }
}

/// Polls `condition` until it holds; `false` means the deadline passed first.
async fn wait_until(wait: Wait, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + wait.deadline;
    while !condition() {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(wait.interval).await;
    }
    true
}

/// Binds port 0 for the debugging port: the OS hands out an ephemeral port from
/// 49152 upwards, and the listener is dropped so Element can take it.
async fn free_port() -> Option<u16> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .ok()?;
    listener.local_addr().ok().map(|address| address.port())
}

pub(super) async fn export_from_devtools(
    port: u16,
    expected_user_id: &str,
    timeout: Duration,
) -> Result<Vec<Value>, ElementDesktopError> {
    let deadline = Instant::now() + timeout;
    let url = webapp_socket_url(port, deadline).await?;
    let mut socket = connect(check_endpoint(&url, port)?, deadline).await?;
    let mut next_id = 1_u64;

    // #1879 P0-3 & P1: read Element's signed-in account in the same CDP session
    // before reading any keys. A missing `mxMatrixClientPeg` or signed-out
    // Element fails closed as `ExportUnavailable`; a different account fails as
    // `AccountMismatch`, and `exportRoomKeys()` is never evaluated.
    let element_user_id =
        evaluate_string(&mut socket, next_id, USER_ID_EXPRESSION, deadline).await?;
    next_id += 1;
    match check_account_match(element_user_id.as_deref(), expected_user_id) {
        AccountMatch::Matched => {}
        AccountMatch::Mismatch => return Err(ElementDesktopError::AccountMismatch),
        AccountMatch::Unavailable => return Err(ElementDesktopError::ExportUnavailable),
    }

    for expression in EXPRESSIONS {
        let raw = evaluate_string(&mut socket, next_id, expression, deadline).await?;
        next_id += 1;
        if let Some(keys) = parse_keys(raw) {
            return Ok(keys);
        }
    }
    Err(ElementDesktopError::ExportUnavailable)
}

async fn evaluate_string(
    socket: &mut Socket,
    id: u64,
    expression: &str,
    deadline: Instant,
) -> Result<Option<String>, ElementDesktopError> {
    let request = evaluate_request(id, expression);
    socket
        .send(request)
        .await
        .map_err(|_| ElementDesktopError::ExportUnavailable)?;
    reply(socket, id, deadline).await
}

/// The target URL comes from Element's own HTTP surface, so only the loopback
/// endpoint Koushi launched may be dialled.
fn check_endpoint(url: &str, port: u16) -> Result<&str, ElementDesktopError> {
    let authority = url
        .strip_prefix("ws://")
        .and_then(|rest| rest.split('/').next())
        .ok_or(ElementDesktopError::InvalidEndpoint)?;
    let (host, socket_port) = authority
        .rsplit_once(':')
        .ok_or(ElementDesktopError::InvalidEndpoint)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = matches!(host, "127.0.0.1" | "::1" | "localhost");
    let same_port = socket_port.parse::<u16>().ok() == Some(port);
    if !loopback || !same_port {
        return Err(ElementDesktopError::InvalidEndpoint);
    }
    Ok(url)
}

async fn connect(url: &str, deadline: Instant) -> Result<Socket, ElementDesktopError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ElementDesktopError::Timeout);
    }
    tokio::time::timeout(remaining, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| ElementDesktopError::Timeout)?
        .map(|(socket, _)| socket)
        .map_err(|_| ElementDesktopError::ExportUnavailable)
}

fn evaluate_request(id: u64, expression: &str) -> Message {
    let request = serde_json::json!({
        "id": id,
        "method": "Runtime.evaluate",
        "params": {
            "expression": expression,
            "awaitPromise": true,
            "returnByValue": true,
        },
    });
    Message::Text(request.to_string().into())
}

/// Reads frames until the response to our own request: CDP events on the same
/// socket carry no `id`, and responses to earlier requests carry a different `id`.
async fn reply(
    socket: &mut Socket,
    id: u64,
    deadline: Instant,
) -> Result<Option<String>, ElementDesktopError> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ElementDesktopError::Timeout);
        }
        let frame = match tokio::time::timeout(remaining, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => text.to_string(),
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => return Ok(None),
            Ok(Some(Ok(_))) => continue,
            Err(_) => return Err(ElementDesktopError::Timeout),
        };
        let Ok(message) = serde_json::from_str::<Value>(&frame) else {
            continue;
        };
        if message.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        let Some(result) = message.get("result") else {
            return Ok(None);
        };
        if result.get("exceptionDetails").is_some() {
            return Ok(None);
        }
        return Ok(result
            .get("result")
            .and_then(|value| value.get("value"))
            .and_then(Value::as_str)
            .map(str::to_owned));
    }
}

/// An empty or partial export is never a success: staging nothing must not look
/// like a completed import.
fn parse_keys(raw: Option<String>) -> Option<Vec<Value>> {
    let keys = serde_json::from_str::<Vec<Value>>(&raw?).ok()?;
    (!keys.is_empty() && keys.iter().all(Value::is_object)).then_some(keys)
}

async fn webapp_socket_url(port: u16, deadline: Instant) -> Result<String, ElementDesktopError> {
    loop {
        let targets = http_get(port, "/json/list")
            .await
            .and_then(|body| serde_json::from_str::<Value>(&body).ok());
        if let Some(url) = targets.as_ref().and_then(webapp_target) {
            return Ok(url);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // Element is still booting when the port is up but no page is.
            return Err(ElementDesktopError::NoWebappTarget);
        }
        tokio::time::sleep(remaining.min(POLL_INTERVAL)).await;
    }
}

fn webapp_target(targets: &Value) -> Option<String> {
    targets.as_array()?.iter().find_map(|target| {
        let kind = target.get("type")?.as_str()?;
        let url = target.get("url")?.as_str()?;
        let socket = target.get("webSocketDebuggerUrl")?.as_str()?;
        let webapp = WEBAPP_URLS.iter().any(|prefix| url.starts_with(prefix));
        (kind == "page" && webapp && !socket.is_empty()).then(|| socket.to_owned())
    })
}

/// One `GET`, `Connection: close`, body read to EOF: the single endpoint CDP
/// exposes does not justify an HTTP dependency.
async fn http_get(port: u16, path: &str) -> Option<String> {
    tokio::time::timeout(HTTP_TIMEOUT, async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok()?;
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.ok()?;
        let response = String::from_utf8(response).ok()?;
        let (head, body) = response.split_once("\r\n\r\n")?;
        head.lines()
            .next()?
            .contains(" 200 ")
            .then(|| body.to_owned())
    })
    .await
    .ok()?
}
