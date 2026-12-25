//! The quit/launch sequence around the export, against a fake Element process.
//! No test starts an application or touches the real filesystem.

use super::element_desktop::{ElementDesktopError, ElementHost, Wait, with_relaunched_element};
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    FreePort,
    Quit,
    Open,
    Launch,
    Export,
}

struct FakeState {
    installed: bool,
    running: bool,
    /// One entry per quit request: how many `is_running` polls still answer
    /// `true` before the app exits. `None` means the app never exits.
    quit_response: VecDeque<Option<usize>>,
    /// Polls left before the pending quit takes effect.
    quit_polls: Option<usize>,
    open_ok: bool,
    /// Whether the app is running again after a successful `open`.
    open_starts: bool,
    port: Option<u16>,
    launch_ok: bool,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            installed: true,
            running: false,
            quit_response: VecDeque::new(),
            quit_polls: None,
            open_ok: true,
            open_starts: true,
            port: Some(9222),
            launch_ok: true,
        }
    }
}

struct FakeElement {
    state: Mutex<FakeState>,
    events: Mutex<Vec<Event>>,
}

impl FakeElement {
    fn new(configure: impl FnOnce(&mut FakeState)) -> Self {
        let mut state = FakeState::default();
        configure(&mut state);
        Self {
            state: Mutex::new(state),
            events: Mutex::new(Vec::new()),
        }
    }

    /// An Element the user had open, which closes on the first quit request.
    fn running() -> Self {
        Self::new(|state| {
            state.running = true;
            state.quit_response = VecDeque::from([Some(0), Some(0)]);
        })
    }

    fn events(&self) -> Vec<Event> {
        self.events
            .lock()
            .expect("event log")
            .iter()
            .copied()
            .collect()
    }

    fn record(&self, event: Event) {
        self.events.lock().expect("event log").push(event);
    }
}

impl ElementHost for FakeElement {
    fn installed(&self) -> bool {
        self.state.lock().expect("state").installed
    }

    fn is_running(&self) -> bool {
        let mut state = self.state.lock().expect("state");
        match state.quit_polls {
            Some(0) => {
                state.running = false;
                state.quit_polls = None;
            }
            Some(polls) => state.quit_polls = Some(polls - 1),
            None => {}
        }
        state.running
    }

    async fn request_quit(&self) -> bool {
        self.record(Event::Quit);
        let mut state = self.state.lock().expect("state");
        // A queued entry scripts this particular quit; a test that queues none
        // is describing an app that closes when asked. Only an explicit `None`
        // models an Element that ignores the request.
        state.quit_polls = match state.quit_response.pop_front() {
            Some(polls) => polls,
            None => Some(0),
        };
        true
    }

    async fn open(&self) -> bool {
        self.record(Event::Open);
        let mut state = self.state.lock().expect("state");
        let opened = state.open_ok;
        if opened && state.open_starts {
            state.running = true;
        }
        opened
    }

    async fn launch_with_devtools(&self, _port: u16) -> bool {
        self.record(Event::Launch);
        let mut state = self.state.lock().expect("state");
        let launched = state.launch_ok;
        // A successful spawn is a running app: `pgrep` sees the process the
        // launcher started, so the later quit has something to close.
        if launched {
            state.running = true;
        }
        launched
    }

    async fn free_port(&self) -> Option<u16> {
        self.record(Event::FreePort);
        self.state.lock().expect("state").port
    }
}

/// One exported key, shaped like Element's own export.
fn exported() -> Vec<Value> {
    vec![json!({
        "algorithm": "m.megolm.v1.aes-sha2",
        "room_id": "!fixture:example.invalid",
    })]
}

/// Runs one sequence whose export answers `result`, recording that it ran.
async fn run(
    host: &FakeElement,
    result: Result<Vec<Value>, ElementDesktopError>,
) -> Result<Vec<Value>, ElementDesktopError> {
    let guard = tokio::sync::Mutex::new(());
    with_relaunched_element(host, Wait::short(), &guard, |port| async move {
        assert!(port > 0, "the export always sees the port it was given");
        host.record(Event::Export);
        result
    })
    .await
}

#[tokio::test]
async fn an_installed_running_element_is_quit_exported_and_reopened() {
    let host = FakeElement::running();

    let keys = run(&host, Ok(exported())).await.expect("export");

    assert_eq!(keys, exported());
    assert_eq!(
        host.events(),
        [
            Event::Quit,
            Event::FreePort,
            Event::Launch,
            Event::Export,
            Event::Quit,
            Event::Open,
        ]
    );
}

#[tokio::test]
async fn a_missing_element_is_reported_without_touching_the_app() {
    let host = FakeElement::new(|state| state.installed = false);

    let error = run(&host, Ok(exported())).await.expect_err("not installed");

    assert_eq!(error, ElementDesktopError::NotInstalled);
    assert!(host.events().is_empty());
}

#[tokio::test]
async fn an_element_that_was_closed_stays_closed() {
    let host = FakeElement::new(|_| {});

    run(&host, Ok(exported())).await.expect("export");

    assert_eq!(
        host.events(),
        [Event::FreePort, Event::Launch, Event::Export, Event::Quit]
    );
}

/// #1879: the last `quit()` result used to be dropped, so an Element that ignored
/// the quit request read as a successful import.
#[tokio::test]
async fn a_final_quit_that_never_completes_is_reported_instead_of_success() {
    let host = FakeElement::new(|state| {
        state.running = true;
        // Closes for the export, ignores the quit that closes the port.
        state.quit_response = VecDeque::from([Some(0), None]);
    });

    let error = run(&host, Ok(exported()))
        .await
        .expect_err("Element is still open");

    assert_eq!(error, ElementDesktopError::QuitFailed);
    // No relaunch: Element is still running the debugging instance.
    assert_eq!(
        host.events(),
        [
            Event::Quit,
            Event::FreePort,
            Event::Launch,
            Event::Export,
            Event::Quit,
        ]
    );
}

/// #1879: Element was quit only to free the port, so failing before the export
/// has to give the user's app back.
#[tokio::test]
async fn a_failed_port_allocation_reopens_element() {
    let host = FakeElement::new(|state| {
        state.running = true;
        state.quit_response = VecDeque::from([Some(0)]);
        state.port = None;
    });

    let error = run(&host, Ok(exported())).await.expect_err("no port");

    assert_eq!(error, ElementDesktopError::LaunchFailed);
    assert_eq!(host.events(), [Event::Quit, Event::FreePort, Event::Open]);
}

#[tokio::test]
async fn a_failed_launch_reopens_element() {
    let host = FakeElement::new(|state| {
        state.running = true;
        state.quit_response = VecDeque::from([Some(0)]);
        state.launch_ok = false;
    });

    let error = run(&host, Ok(exported())).await.expect_err("launch failed");

    assert_eq!(error, ElementDesktopError::LaunchFailed);
    assert_eq!(
        host.events(),
        [Event::Quit, Event::FreePort, Event::Launch, Event::Open]
    );
}

/// #1879: `relaunch()` used to ignore both `open`'s exit status and the process
/// it never saw.
#[tokio::test]
async fn a_relaunch_the_launcher_refuses_is_reported() {
    let host = FakeElement::new(|state| {
        state.running = true;
        state.quit_response = VecDeque::from([Some(0), Some(0)]);
        state.open_ok = false;
    });

    let error = run(&host, Ok(exported())).await.expect_err("open failed");

    assert_eq!(error, ElementDesktopError::LaunchFailed);
    assert_eq!(
        host.events(),
        [
            Event::Quit,
            Event::FreePort,
            Event::Launch,
            Event::Export,
            Event::Quit,
            Event::Open,
        ]
    );
}

#[tokio::test]
async fn a_relaunch_that_never_starts_is_reported() {
    let host = FakeElement::new(|state| {
        state.running = true;
        state.quit_response = VecDeque::from([Some(0), Some(0)]);
        state.open_starts = false;
    });

    let error = run(&host, Ok(exported()))
        .await
        .expect_err("never appeared");

    assert_eq!(error, ElementDesktopError::LaunchFailed);
}

#[tokio::test]
async fn a_failed_export_still_reopens_element_and_reports_the_export() {
    let host = FakeElement::running();

    let error = run(&host, Err(ElementDesktopError::ExportUnavailable))
        .await
        .expect_err("export failed");

    assert_eq!(error, ElementDesktopError::ExportUnavailable);
    assert_eq!(
        host.events(),
        [
            Event::Quit,
            Event::FreePort,
            Event::Launch,
            Event::Export,
            Event::Quit,
            Event::Open,
        ]
    );
}

/// #1879 P0-3: an account mismatch refuses the export, closes the debugging
/// instance, and reopens Element as the user had it.
#[tokio::test]
async fn an_account_mismatch_still_quits_debugging_element_and_reopens_it() {
    let host = FakeElement::running();

    let error = run(&host, Err(ElementDesktopError::AccountMismatch))
        .await
        .expect_err("account mismatch");

    assert_eq!(error, ElementDesktopError::AccountMismatch);
    assert_eq!(
        host.events(),
        [
            Event::Quit,
            Event::FreePort,
            Event::Launch,
            Event::Export,
            Event::Quit,
            Event::Open,
        ]
    );
}

/// #1879: two windows importing at once must not interleave their sequences —
/// one window's relaunch between the other's quit and launch leaves Element
/// closed, or starts two debugging instances on one port.
#[tokio::test]
async fn a_second_import_is_rejected_without_touching_element() {
    let host = FakeElement::running();
    let guard = tokio::sync::Mutex::new(());
    let (finish_export, release) = tokio::sync::oneshot::channel();
    let mut first = std::pin::pin!(with_relaunched_element(
        &host,
        Wait::short(),
        &guard,
        |_| async {
            host.record(Event::Export);
            release.await.expect("release first export");
            Ok(exported())
        }
    ));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(std::future::Future::poll(first.as_mut(), &mut cx).is_pending());
    let before = host.events();
    assert_eq!(
        before,
        [Event::Quit, Event::FreePort, Event::Launch, Event::Export]
    );

    let second = with_relaunched_element(&host, Wait::short(), &guard, |_| async {
        panic!("second export must not run")
    });
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_millis(100), second).await,
        Ok(Err(ElementDesktopError::AlreadyRunning))
    );
    assert_eq!(host.events(), before);

    finish_export.send(()).expect("first export still waiting");
    first.await.expect("first import completes");
    assert!(guard.try_lock().is_ok());
}

/// #1879 (macOS): asking Element to quit through `osascript` sends an Apple
/// Event, which a hardened-runtime build with empty entitlements and no
/// `NSAppleEventsUsageDescription` is refused (TCC, error -1743) — so the quit
/// "fails" before Element is even asked. The request has to go through
/// `NSRunningApplication`, which needs neither. A fake `osascript` first on
/// `PATH` records any attempt to use it; the bundle id is one nothing runs, so
/// the Element the user has open is never asked to quit.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_macos_quit_request_does_not_send_an_apple_event() {
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().expect("fake bin directory");
    let marker = bin.path().join("osascript-was-run");
    let script = bin.path().join("osascript");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .expect("fake osascript");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // The probe runs in a child test process so the changed `PATH` is not seen
    // by the other tests of this process.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![bin.path().to_path_buf()];
    dirs.extend(std::env::split_paths(&path));
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "migration::element_launch_tests::quit_request_probe",
            "--nocapture",
        ])
        .env("PATH", std::env::join_paths(dirs).expect("PATH"))
        .env("KOUSHI_QUIT_PROBE", "1")
        .status()
        .expect("probe process");
    assert!(status.success(), "the probe itself must run");

    assert!(
        !marker.exists(),
        "the quit request must not go through osascript (Apple Events need TCC consent)"
    );
}

/// An app that is not running has nothing to quit: the request succeeds and the
/// bounded `is_running` wait decides, instead of a refused request reading as a
/// quit failure.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn quitting_an_app_that_is_not_running_asks_nobody_and_succeeds() {
    use super::element_desktop::MacElement;

    assert!(
        MacElement
            .request_quit_for("invalid.example.koushi-test-not-running")
            .await
    );
}

/// Body of the probe above; a no-op unless the parent test started it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn quit_request_probe() {
    use super::element_desktop::MacElement;

    if std::env::var_os("KOUSHI_QUIT_PROBE").is_none() {
        return;
    }
    let _ = MacElement
        .request_quit_for("invalid.example.koushi-test-not-running")
        .await;
}
