//! Against the real `tauri-plugin-single-instance`, in processes of their own:
//! it ends the process it leaves. Every test has a mark with a name of its own,
//! so that none meets a Koushi that runs on this computer.

use std::{
    io::{BufRead as _, BufReader, Read as _},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use koushi_gpui_bridge::sign_in::REDIRECT_URI;
use windows_sys::Win32::{
    Foundation::HANDLE,
    UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW},
};

use super::*;

const ROLE: &str = "KOUSHI_TEST_MARK_ROLE";
const NAME: &str = "KOUSHI_TEST_MARK_NAME";
/// Before each line another process says; the test harness writes, too.
const SAYS: &str = "mark: ";
/// How a process ends that did not leave to another one.
const STAYED: i32 = 3;
/// Starting a process can take long on a busy computer.
const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(400);

fn answer_url() -> String {
    format!("{REDIRECT_URI}?code=synthetic&state=synthetic")
}

fn name(test: &str) -> String {
    format!("invalid.example.koushi-{}-{test}", std::process::id())
}

fn claim_here(name: &str, patience: Duration) -> (Claim, UnboundedReceiver<Ask>) {
    let (asks, asked) = unbounded();
    let said = message::write("folder", ["program".to_owned(), answer_url()].into_iter());
    (claim_as(name, patience, said, asks), asked)
}

fn next(asked: &mut UnboundedReceiver<Ask>) -> Ask {
    let start = Instant::now();
    loop {
        if let Ok(ask) = asked.try_recv() {
            return ask;
        }
        assert!(start.elapsed() < LONG, "never asked");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The mutex alone.
struct Mutex(HANDLE);

impl Mutex {
    fn new(name: &str) -> Self {
        // SAFETY: the name ends with a zero, and null means the usual access.
        let mutex = unsafe { CreateMutexW(null(), 0, Names::of(name).mutex.as_ptr()) };
        assert!(!mutex.is_null());
        Self(mutex)
    }
}

impl Drop for Mutex {
    fn drop(&mut self) {
        // SAFETY: made by `new` and closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Another client, which ends with this value.
struct Other {
    process: Child,
    lines: mpsc::Receiver<String>,
}

impl Other {
    fn start(role: &str, name: &str) -> Self {
        let test = format!("{}::another_process", module_path!());
        let (_, test) = test.split_once("::").unwrap();
        let mut process = Command::new(std::env::current_exe().unwrap())
            // The last one is what the browser would start a client with. To
            // the harness it is the name of one more test, which there is not.
            .args(["--exact", test, "--ignored", "--nocapture", &answer_url()])
            .env(ROLE, role)
            .env(NAME, name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let (tell, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Some((_, said)) = line.split_once(SAYS) {
                    let _ = tell.send(said.to_owned());
                }
            }
        });
        Self { process, lines }
    }

    fn tauri(name: &str) -> Self {
        Self::start("tauri", name)
    }

    fn native(name: &str) -> Self {
        Self::start("native", name)
    }

    /// What it says next. `None` once it ended.
    fn says(&self) -> Option<String> {
        match self.lines.recv_timeout(LONG) {
            Ok(line) => Some(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("another process says nothing"),
        }
    }

    fn ended(&mut self) -> i32 {
        let start = Instant::now();
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status.code().unwrap();
            }
            assert!(start.elapsed() < LONG, "another process does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ends it in an orderly way.
    fn quit(mut self) {
        drop(self.process.stdin.take());
        assert_eq!(self.ended(), STAYED);
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn say(what: &str) {
    println!("{SAYS}{what}");
}

fn told_to_quit() -> Arc<AtomicBool> {
    let quit = Arc::new(AtomicBool::new(false));
    std::thread::spawn({
        let quit = quit.clone();
        move || {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            quit.store(true, Ordering::Release);
        }
    });
    quit
}

#[test]
#[ignore = "the other tests start it, in a process of its own"]
fn another_process() {
    let (Ok(role), Ok(name)) = (std::env::var(ROLE), std::env::var(NAME)) else {
        return;
    };
    let quit = told_to_quit();
    match role.as_str() {
        "tauri" => tauri_client(&name, &quit),
        "native" => native_client(&name, &quit),
        other => panic!("no such role: {other}"),
    }
}

fn tauri_client(name: &str, quit: &AtomicBool) {
    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.config_mut().identifier = name.to_owned();
    // Ends this process, with 0, when the plugin finds the mark.
    let app = tauri::test::mock_builder()
        .plugin(tauri_plugin_single_instance::init(|_, arguments, _| {
            let answer = answer_url();
            let heard = arguments.iter().filter(|said| **said == answer).count();
            say(&format!("shown with {heard} answers"));
        }))
        .build(context)
        .unwrap();
    say("running");
    let mut message = MSG::default();
    while !quit.load(Ordering::Acquire) {
        // The stand-in for a window system has no loop that does this.
        // SAFETY: `message` is written before it is read, and null means every
        // window of this thread.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // As on `RunEvent::Exit`.
    tauri_plugin_single_instance::destroy(&app);
    std::process::exit(STAYED);
}

fn native_client(name: &str, quit: &AtomicBool) {
    let (asks, mut asked) = unbounded();
    let claim = claim_as(name, PATIENCE, own_message(), asks);
    say(&format!("{claim:?}"));
    while claim == Claim::Ours && !quit.load(Ordering::Acquire) {
        if let Ok(ask) = asked.try_recv() {
            say(&format!("asked {ask:?}"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    std::process::exit(if claim == Claim::Ours { STAYED } else { 0 });
}

#[test]
fn a_tauri_client_started_later_leaves_and_hands_over_the_browsers_answer() {
    let name = name("native-first");
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    for _ in 0..2 {
        let mut tauri = Other::tauri(&name);
        assert_eq!(tauri.says(), None);
        assert_eq!(tauri.ended(), 0);
        assert_eq!(next(&mut asked), Ask::Return(Address(answer_url())));
        assert_eq!(next(&mut asked), Ask::Show);
    }
}

#[test]
fn a_running_tauri_client_gets_the_browsers_answer_and_is_shown_instead() {
    let name = name("tauri-first");
    let tauri = Other::tauri(&name);
    assert_eq!(tauri.says().as_deref(), Some("running"));
    for _ in 0..2 {
        assert_eq!(claim_here(&name, PATIENCE).0, Claim::Running);
        assert_eq!(tauri.says().as_deref(), Some("shown with 1 answers"));
    }
}

#[test]
fn a_second_native_client_hands_over_to_the_first() {
    let name = name("native-twice");
    let first = Other::native(&name);
    assert_eq!(first.says().as_deref(), Some("Ours"));
    let mut second = Other::native(&name);
    assert_eq!(second.says().as_deref(), Some("Running"));
    assert_eq!(second.ended(), 0);
    assert_eq!(first.says().as_deref(), Some("asked Return(Address(..))"));
    assert_eq!(first.says().as_deref(), Some("asked Show"));
}

/// The Tauri client's update: it ends, an installer runs, and starts it again.
#[test]
fn a_native_client_started_during_an_update_stays_and_the_restarted_one_leaves() {
    let name = name("update");
    let old = Other::tauri(&name);
    assert_eq!(old.says().as_deref(), Some("running"));
    // While it stops Core, before the installer.
    let mut early = Other::native(&name);
    assert_eq!(early.says().as_deref(), Some("Running"));
    assert_eq!(early.ended(), 0);
    old.quit();
    // While the installer runs.
    let native = Other::native(&name);
    assert_eq!(native.says().as_deref(), Some("Ours"));
    // What the installer starts.
    let mut new = Other::tauri(&name);
    assert_eq!(new.says(), None);
    assert_eq!(new.ended(), 0);
    assert_eq!(native.says().as_deref(), Some("asked Return(Address(..))"));
    assert_eq!(native.says().as_deref(), Some("asked Show"));
}

#[test]
fn a_client_that_was_ended_from_outside_leaves_no_mark() {
    let name = name("ended");
    for _ in 0..2 {
        // As an installer does with either.
        let native = Other::native(&name);
        assert_eq!(native.says().as_deref(), Some("Ours"));
        drop(native);
        let tauri = Other::tauri(&name);
        assert_eq!(tauri.says().as_deref(), Some("running"));
        drop(tauri);
    }
}

#[test]
fn of_two_clients_started_at_once_exactly_one_stays() {
    for round in 0..12 {
        let name = name(&format!("race-{round}"));
        let (tauri, native) = if round % 2 == 0 {
            let tauri = Other::tauri(&name);
            (tauri, Other::native(&name))
        } else {
            let native = Other::native(&name);
            (Other::tauri(&name), native)
        };
        let claim = native.says().expect("a claim");
        let stays = tauri.says().as_deref() == Some("running");
        match claim.as_str() {
            "Ours" => assert!(!stays, "both stay"),
            "Running" => assert!(stays, "neither stays"),
            other => panic!("{other}"),
        }
    }
}

#[test]
fn a_client_that_is_ending_is_waited_for() {
    let name = name("ending");
    let (tell, told) = mpsc::channel();
    // The plugin removes the mutex first, a process that ends the window.
    let ending = std::thread::spawn({
        let name = name.clone();
        move || {
            let _mutex = Mutex::new(&name);
            tell.send(()).unwrap();
            std::thread::sleep(SHORT);
        }
    });
    told.recv().unwrap();
    assert_eq!(claim_here(&name, LONG).0, Claim::Ours);
    ending.join().unwrap();
}

#[test]
fn a_mutex_without_a_window_is_refused_and_left_alone() {
    let name = name("unmarked");
    let mutex = Mutex::new(&name);
    assert_eq!(claim_here(&name, SHORT).0, Claim::Unknown);
    assert!(find(&Names::of(&name)).is_none(), "its window is gone");
    drop(mutex);
    // The refused claim kept no handle, which would count as a mark.
    let tauri = Other::tauri(&name);
    assert_eq!(tauri.says().as_deref(), Some("running"));
}

#[test]
fn a_client_that_does_not_answer_is_not_joined() {
    let name = name("hung");
    let (tell, told) = mpsc::channel();
    let (_wake, sleep) = mpsc::channel::<()>();
    let hung = name.clone();
    std::thread::spawn(move || {
        let names = Names::of(&hung);
        tell.send(register(&names) && place(&names)).unwrap();
        let _ = sleep.recv();
    });
    assert!(told.recv().unwrap());
    let native = Other::native(&name);
    assert_eq!(native.says().as_deref(), Some("Unknown"));
}

#[test]
fn the_mark_stays_when_someone_closes_the_window_or_says_something_else() {
    let name = name("closed");
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    let window = find(&Names::of(&name)).unwrap();
    let send = |message: u32, data: *const COPYDATASTRUCT| {
        // SAFETY: `data` is null, or lives until the call returns and has no
        // bytes to point to.
        let sent = unsafe {
            SendMessageTimeoutW(
                window,
                message,
                0,
                data as LPARAM,
                SMTO_ABORTIFHUNG,
                LONG.as_millis() as u32,
                null_mut(),
            )
        };
        assert_ne!(sent, 0);
    };
    send(WM_CLOSE, null());
    let other = COPYDATASTRUCT {
        dwData: ARGUMENTS + 1,
        cbData: 0,
        lpData: null_mut(),
    };
    send(WM_COPYDATA, &other);
    assert_eq!(find(&Names::of(&name)), Some(window));
    assert!(asked.try_recv().is_err());
    // A start without anything to say.
    let empty = COPYDATASTRUCT {
        dwData: ARGUMENTS,
        ..other
    };
    send(WM_COPYDATA, &empty);
    assert_eq!(next(&mut asked), Ask::Show);
    let mut tauri = Other::tauri(&name);
    assert_eq!(tauri.ended(), 0);
}
