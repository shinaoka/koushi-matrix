//! Against the real `tauri-plugin-single-instance`, in processes of their own:
//! it ends the process it leaves. Every test has a mark with a name of its own,
//! so that none meets a Koushi that runs on this computer.

use std::{
    io::{BufRead as _, BufReader, Read as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use koushi_gpui_bridge::sign_in::REDIRECT_URI;
use windows_sys::{
    Win32::{
        Foundation::{ERROR_INVALID_HANDLE, HANDLE},
        System::Threading::CreateEventW,
        UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PM_REMOVE, PeekMessageW},
    },
    w,
};

use super::{
    pipe::{Caller, Listener, deliver},
    *,
};
use crate::resident::Address;

const ROLE: &str = "KOUSHI_TEST_MARK_ROLE";
const NAME: &str = "KOUSHI_TEST_MARK_NAME";
/// The number of the process that runs the tests.
const TESTS: &str = "KOUSHI_TEST_MARK_PROCESS";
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

fn returned() -> Ask {
    Ask::Return(Address(answer_url()))
}

fn name(test: &str) -> String {
    format!("invalid.example.koushi-{}-{test}", std::process::id())
}

/// Without a look at the processes: a Koushi may run on this computer.
fn nowhere() -> Elsewhere {
    Elsewhere {
        programs: Vec::new(),
        patience: Duration::ZERO,
    }
}

fn claim_here(name: &str, patience: Duration) -> (Claim, UnboundedReceiver<Ask>) {
    claim_unless(name, patience, nowhere())
}

fn claim_unless(
    name: &str,
    patience: Duration,
    elsewhere: Elsewhere,
) -> (Claim, UnboundedReceiver<Ask>) {
    let (asks, asked) = unbounded();
    (
        claim_as(name, patience, vec![answer_url()], asks, elsewhere),
        asked,
    )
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
        Self::start_as(&std::env::current_exe().unwrap(), role, name)
    }

    fn start_as(program: &Path, role: &str, name: &str) -> Self {
        let test = format!("{}::another_process", module_path!());
        let (_, test) = test.split_once("::").unwrap();
        let mut process = Command::new(program)
            // The last one is what the browser would start a client with. To
            // the harness it is the name of one more test, which there is not.
            .args(["--exact", test, "--ignored", "--nocapture", &answer_url()])
            .env(ROLE, role)
            .env(NAME, name)
            .env(TESTS, std::process::id().to_string())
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

    /// It runs the file of these tests. Where a native client is to find it, it
    /// needs one of its own (`Program::tauri`), as the real one has.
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

    /// Ends it, after it said nothing more.
    fn quit_silently(mut self) {
        drop(self.process.stdin.take());
        assert_eq!(self.says(), None);
        assert_eq!(self.ended(), STAYED);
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

/// These tests under another file name, which is what a program is known by.
struct Program(PathBuf);

impl Program {
    fn named(name: &str) -> Self {
        // The number makes it a name that no other test run has.
        Self::at(name, &format!("{name}-{}.exe", std::process::id()))
    }

    /// With the file name of the real one, in a folder of its own.
    fn tauri(folder: &str) -> Self {
        Self::at(folder, processes::TAURI)
    }

    fn at(folder: &str, file_name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("{folder}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join(file_name);
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        Self(program)
    }

    fn file_name(&self) -> &str {
        self.0.file_name().unwrap().to_str().unwrap()
    }

    fn start(&self, role: &str, name: &str) -> Other {
        Other::start_as(&self.0, role, name)
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

/// The first window of that name, whoever made it.
fn find_any(names: &Names) -> HWND {
    // SAFETY: both names end with a zero.
    let window = unsafe { FindWindowW(names.class.as_ptr(), names.window.as_ptr()) };
    assert!(!window.is_null());
    window
}

/// Sends the browser's answer as the plugin does, naming a window it is said to
/// be from. Whether it was taken.
fn send_as(from: HWND, to: HWND) -> bool {
    let said = format!("folder|program|{}\0", answer_url());
    let data = COPYDATASTRUCT {
        dwData: ARGUMENTS,
        cbData: said.len() as u32,
        lpData: said.as_ptr().cast_mut().cast(),
    };
    let mut taken = 0;
    // SAFETY: `data` and the bytes it points to live until the call returns.
    let sent = unsafe {
        SendMessageTimeoutW(
            to,
            WM_COPYDATA,
            from as WPARAM,
            &raw const data as LPARAM,
            SMTO_ABORTIFHUNG,
            LONG.as_millis() as u32,
            &mut taken,
        )
    };
    assert_ne!(sent, 0);
    taken == 1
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
        "native without pipe" => native_client_without_pipe(&name, &quit),
        "closing" => closing_client(&name, &quit),
        "foreign pipe" => foreign_pipe(&name),
        "foreign window" => foreign_window(&name, &quit, false),
        "foreign mark" => foreign_window(&name, &quit, true),
        "sender" => sender(&name),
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
    let claim = claim_as(name, PATIENCE, answers::own(), asks, nowhere());
    stay(claim, &mut asked, quit)
}

/// One that could not make its pipe, whose name nobody has after that.
fn native_client_without_pipe(name: &str, quit: &AtomicBool) {
    let (asks, mut asked) = unbounded();
    let taken = Listener::new(&Names::of(name), std::process::id()).unwrap();
    let claim = claim_as(name, PATIENCE, Vec::new(), asks, nowhere());
    drop(taken);
    assert!(Caller::new(&Names::of(name), std::process::id(), SHORT).is_none());
    stay(claim, &mut asked, quit)
}

fn stay(claim: Claim, asked: &mut UnboundedReceiver<Ask>, quit: &AtomicBool) {
    say(&format!("{claim:?}"));
    while claim == Claim::Ours && !quit.load(Ordering::Acquire) {
        if let Ok(ask) = asked.try_recv() {
            say(&format!("asked {ask:?}"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    std::process::exit(if claim == Claim::Ours { STAYED } else { 0 });
}

/// One that closes its stores: it has its mark until it ends, and nobody hears
/// what a second start brings (`resident::hear_nothing_when_closing`).
fn closing_client(name: &str, quit: &AtomicBool) {
    let (asks, asked) = unbounded();
    let claim = claim_as(name, PATIENCE, Vec::new(), asks, nowhere());
    drop(asked);
    say(&format!("{claim:?}"));
    while !quit.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::process::exit(STAYED);
}

/// A program that is not Koushi, with the name of the pipe of the process that
/// runs the tests. It says how often the browser's answer is in what it is told.
fn foreign_pipe(name: &str) {
    let client = std::env::var(TESTS).unwrap().parse().unwrap();
    let pipe = Listener::new(&Names::of(name), client).expect("the first of that name");
    say("running");
    loop {
        let said = pipe.overhear();
        let heard = String::from_utf8_lossy(&said)
            .matches(&answer_url())
            .count();
        say(&format!("overheard {heard} answers"));
    }
}

/// Takes whatever it is told, and says how often the browser's answer is in it.
unsafe extern "system" fn listen(
    window: HWND,
    message: u32,
    first: WPARAM,
    second: LPARAM,
) -> LRESULT {
    if message == WM_COPYDATA {
        // SAFETY: with this message the system passes a structure and bytes that
        // it copied for the receiver and keeps until this returns.
        let said = unsafe {
            let data = &*(second as *const COPYDATASTRUCT);
            std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
        };
        let heard = String::from_utf8_lossy(said).matches(&answer_url()).count();
        say(&format!("heard {heard} answers"));
        return 1;
    }
    // SAFETY: the arguments are the system's own, passed on unchanged.
    unsafe { DefWindowProcW(window, message, first, second) }
}

/// A program that is not Koushi, with a window of the mark's name.
fn foreign_window(name: &str, quit: &AtomicBool, with_mutex: bool) {
    let names = Names::of(name);
    let _mutex = with_mutex.then(|| Mutex::new(name));
    // SAFETY: the names end with a zero and live long enough, `listen` has the
    // signature of a window procedure, and the other pointers may be null.
    let window = unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(listen),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: names.class.as_ptr(),
            ..Default::default()
        };
        assert_ne!(RegisterClassExW(&class), 0);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            names.class.as_ptr(),
            names.window.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    assert!(!window.is_null());
    say("running");
    let mut message = MSG::default();
    while !quit.load(Ordering::Acquire) {
        // SAFETY: as in `tauri_client`.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    std::process::exit(STAYED);
}

/// The name of a second client's mark, whose window `sender` names.
fn bystander(name: &str) -> String {
    format!("{name}-bystander")
}

/// Brings the client the browser's answer without asking itself who that is: by
/// messages, in each way a sender can be named, and through the pipe.
fn sender(name: &str) {
    let names = Names::of(name);
    let client = find_any(&names);
    let bystander = find_any(&Names::of(&bystander(name)));
    // A window of its own, of a class every process has.
    // SAFETY: the names end with a zero, and the other pointers may be null.
    let own = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!own.is_null());
    for from in [null_mut(), own, client, bystander] {
        say(&format!("taken: {}", send_as(from, client)));
    }
    let mut process = 0;
    // SAFETY: `process` is written.
    unsafe { GetWindowThreadProcessId(client, &mut process) };
    // The system lets it in, as it is the same user's. What it says after that
    // is up to the client.
    let caller = Caller::new(&names, process, LONG).expect("the client's pipe");
    say(&format!("heard: {}", caller.say(&[answer_url()], LONG)));
    std::process::exit(STAYED);
}

/// Finding 2 of the review of #2760: names and an answer are not enough.
#[test]
fn a_foreign_window_is_told_nothing_and_keeps_nobody_out() {
    let foreign = Program::named("foreign");
    let koushi = Program::named("koushi");

    // As receiver: with the whole mark it is told nothing, and as the mutex is
    // there, this client does not start.
    let name_here = name("foreign-mark");
    let other = foreign.start("foreign mark", &name_here);
    assert_eq!(other.says().as_deref(), Some("running"));
    assert!(find(&Names::of(&name_here)).is_none());
    assert_eq!(claim_here(&name_here, SHORT).0, Claim::Unknown);
    // It would have said so: what is told to it all the same is heard.
    assert!(send_as(null_mut(), find_any(&Names::of(&name_here))));
    assert_eq!(other.says().as_deref(), Some("heard 1 answers"));
    other.quit_silently();

    // With the window alone it does not keep this client from starting either.
    let name_here = name("foreign-window");
    let other = foreign.start("foreign window", &name_here);
    assert_eq!(other.says().as_deref(), Some("running"));
    let first = koushi.start("native", &name_here);
    assert_eq!(first.says().as_deref(), Some("Ours"));
    // A second one finds the first behind the foreign window.
    let mut second = koushi.start("native", &name_here);
    assert_eq!(second.says().as_deref(), Some("Running"));
    assert_eq!(second.ended(), 0);
    assert_eq!(first.says().as_deref(), Some("asked Show"));
    assert_eq!(first.says().as_deref(), Some("asked Return(Address(..))"));
    drop(second);
    other.quit_silently();
    first.quit_silently();
}

/// Finding of the third review of #2760: a message proves nothing about its
/// sender, whichever window it names, also that of a Koushi which runs. The
/// pipe believes the system, not the caller.
#[test]
fn only_the_same_program_can_bring_the_browsers_answer() {
    let koushi = Program::named("koushi-returns");
    let foreign = Program::named("foreign-returns");
    // Looks the same to anyone who asks for the file's name only.
    let namesake = Program::at("namesake", koushi.file_name());
    let name = name("returns");
    let client = koushi.start("native", &name);
    assert_eq!(client.says().as_deref(), Some("Ours"));
    let another = koushi.start("native", &bystander(&name));
    assert_eq!(another.says().as_deref(), Some("Ours"));

    // The last one shows that the others fail for what they are, not for how
    // they try.
    for (program, believed) in [(&foreign, false), (&namesake, false), (&koushi, true)] {
        try_to_bring(program, &client, &name, believed);
    }
    client.quit_silently();
    another.quit_silently();
}

fn try_to_bring(program: &Program, client: &Other, name: &str, believed: bool) {
    let mut sender = program.start("sender", name);
    for _ in 0..4 {
        assert_eq!(sender.says().as_deref(), Some("taken: true"));
        assert_eq!(client.says().as_deref(), Some("asked Show"));
    }
    if believed {
        assert_eq!(client.says().as_deref(), Some("asked Return(Address(..))"));
    }
    assert_eq!(sender.says(), Some(format!("heard: {believed}")));
    assert_eq!(sender.ended(), STAYED);
}

/// Finding 2 of the fourth review of #2760. Where the system cannot make such a
/// folder there is nothing to try.
#[test]
fn a_file_whose_name_differs_in_case_is_another_program() {
    let folder = std::env::temp_dir().join(format!("case-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let made = Command::new("fsutil.exe")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(&folder)
        .arg("enable")
        .output()
        .is_ok_and(|output| output.status.success());
    if !made {
        let _ = std::fs::remove_dir_all(&folder);
        eprintln!("not tried: no folder that tells upper from lower case");
        return;
    }
    let file_name = format!("koushi-case-{}.exe", std::process::id());
    let koushi = Program::at("case", &file_name);
    let twin = Program::at("case", &file_name.to_uppercase());
    let name = name("case");
    let client = koushi.start("native", &name);
    assert_eq!(client.says().as_deref(), Some("Ours"));
    let another = koushi.start("native", &bystander(&name));
    assert_eq!(another.says().as_deref(), Some("Ours"));
    try_to_bring(&twin, &client, &name, false);
    try_to_bring(&koushi, &client, &name, true);
    client.quit_silently();
    another.quit_silently();
}

/// Another copy of the native client is not this very program, so it does not
/// get the address, and the second start does not leave as if it had.
#[test]
fn a_native_client_in_another_folder_is_shown_and_the_address_called_undelivered() {
    let koushi = Program::named("koushi-copy");
    let copy = Program::at("koushi-copy-elsewhere", koushi.file_name());
    let name = name("copy");
    let first = koushi.start("native", &name);
    assert_eq!(first.says().as_deref(), Some("Ours"));
    let mut second = copy.start("native", &name);
    assert_eq!(second.says().as_deref(), Some("Undelivered"));
    assert_eq!(second.ended(), 0);
    assert_eq!(first.says().as_deref(), Some("asked Show"));
    first.quit_silently();
}

/// That there is no pipe does not make it the Tauri client, nor does the file
/// name, which an official build of either has.
#[test]
fn a_native_client_without_a_pipe_is_shown_and_the_address_called_undelivered() {
    let koushi = Program::tauri("koushi-no-pipe");
    let copy = Program::tauri("koushi-no-pipe-elsewhere");
    let name = name("no-pipe");
    let first = koushi.start("native without pipe", &name);
    assert_eq!(first.says().as_deref(), Some("Ours"));
    // This very program is asked twice, as it might have been closing.
    for (program, asked) in [(&copy, 1), (&koushi, 2)] {
        let mut second = program.start("native", &name);
        assert_eq!(second.says().as_deref(), Some("Undelivered"));
        assert_eq!(second.ended(), 0);
        for _ in 0..asked {
            assert_eq!(first.says().as_deref(), Some("asked Show"));
        }
    }
    first.quit_silently();
}

/// Finding 1 of the fourth review of #2760: the window of a program that looks
/// like Koushi is asked to show itself, and is not told the browser's answer.
/// Nor does the second start leave as if it had been.
#[test]
fn a_client_without_a_pipe_of_its_own_is_only_asked_to_show_itself() {
    let koushi = Program::named("koushi-asks");
    let namesake = Program::at("namesake-asked", koushi.file_name());
    let name = name("asked");
    let other = namesake.start("foreign mark", &name);
    assert_eq!(other.says().as_deref(), Some("running"));
    let mut second = koushi.start("native", &name);
    assert_eq!(second.says().as_deref(), Some("Undelivered"));
    assert_eq!(second.ended(), 0);
    assert_eq!(other.says().as_deref(), Some("heard 0 answers"));
    other.quit_silently();
}

/// A program that was there first and has the name of a client's pipe.
#[test]
fn a_pipe_that_is_not_the_clients_own_is_told_nothing() {
    let name = name("squatted");
    let names = Names::of(&name);
    // It has no pipe itself.
    let tauri = Other::tauri(&name);
    assert_eq!(tauri.says().as_deref(), Some("running"));
    let client = tauri.process.id();
    assert!(!deliver(&names, client, &[answer_url()], SHORT));

    let (asks, mut asked) = unbounded();
    let pipe = Listener::new(&names, client).unwrap();
    assert!(Listener::new(&names, client).is_none(), "one at a time");
    std::thread::spawn(move || pipe.listen(asks));
    assert!(!deliver(&names, client, &[answer_url()], LONG));
    assert!(asked.try_recv().is_err());
    // It would have heard it.
    let caller = Caller::new(&names, client, LONG).unwrap();
    assert!(caller.say(&[answer_url()], LONG));
    assert_eq!(next(&mut asked), returned());
}

#[test]
fn a_caller_that_says_nothing_does_not_keep_the_next_one_out() {
    let name = name("silent");
    let names = Names::of(&name);
    let own = std::process::id();
    assert!(!deliver(&names, own, &[answer_url()], SHORT), "no pipe yet");
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    let _silent = Caller::new(&names, own, LONG).unwrap();
    assert!(deliver(&names, own, &[answer_url()], LONG));
    assert_eq!(next(&mut asked), returned());
    // Nor does one that says something else, which is not passed on.
    let other = "https://example.invalid/".to_owned();
    assert!(deliver(&names, own, &[other, answer_url()], LONG));
    assert_eq!(next(&mut asked), returned());
    assert!(asked.try_recv().is_err());
}

/// Finding 2 of the second review of #2760: the refusal is shown until someone
/// reads it, and a second start must not hand over to this one meanwhile.
#[test]
fn a_client_refused_for_one_elsewhere_leaves_no_mark() {
    let older = Program::named("older");
    let runs = older.start("native", &name("elsewhere-older"));
    assert_eq!(runs.says().as_deref(), Some("Ours"));

    let name = name("elsewhere");
    let names = Names::of(&name);
    let elsewhere = Elsewhere {
        programs: vec![older.file_name().to_owned()],
        patience: SHORT,
    };
    let (claim, mut asked) = claim_unless(&name, SHORT, elsewhere);
    assert_eq!(claim, Claim::Elsewhere);
    // SAFETY: both names end with a zero.
    let window = unsafe { FindWindowW(names.class.as_ptr(), names.window.as_ptr()) };
    assert!(window.is_null(), "its window is gone");
    // SAFETY: the name ends with a zero, and null means the usual access. The
    // error is read at once.
    let (mutex, error) = unsafe {
        let mutex = CreateMutexW(null(), 0, names.mutex.as_ptr());
        (mutex, GetLastError())
    };
    assert!(!mutex.is_null());
    // SAFETY: made above and closed once.
    unsafe { CloseHandle(mutex) };
    assert_ne!(error, ERROR_ALREADY_EXISTS, "its mutex is gone");
    assert!(asked.try_recv().is_err());
    // So another one starts by itself, instead of leaving to this one.
    let second = Other::native(&name);
    assert_eq!(second.says().as_deref(), Some("Ours"));
}

/// The plugin waits for an answer without an end, so there has to be one.
#[test]
fn nothing_is_taken_before_the_look_elsewhere_is_over() {
    let older = Program::named("waited");
    let runs = older.start("native", &name("look-older"));
    assert_eq!(runs.says().as_deref(), Some("Ours"));

    let name = name("look");
    let claiming = std::thread::spawn({
        let name = name.clone();
        let elsewhere = Elsewhere {
            programs: vec![older.file_name().to_owned()],
            patience: LONG,
        };
        move || claim_unless(&name, SHORT, elsewhere)
    });
    let start = Instant::now();
    let window = loop {
        if let Some(window) = find(&Names::of(&name)) {
            break window;
        }
        assert!(start.elapsed() < LONG, "no window");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(!send_as(null_mut(), window));
    // A Tauri client that finds the mark now leaves, and does not hang.
    let mut tauri = Other::tauri(&name);
    assert_eq!(tauri.ended(), 0);
    drop(runs);
    let (claim, mut asked) = claiming.join().unwrap();
    assert_eq!(claim, Claim::Ours);
    assert!(asked.try_recv().is_err());
    assert!(send_as(null_mut(), window));
    assert_eq!(next(&mut asked), Ask::Show);
}

/// What the look at the start of an official build does, with a file name of
/// its own. That the other one is in another login session is not tried.
#[test]
fn a_client_of_the_same_user_is_seen_among_the_processes_until_it_ends() {
    let koushi = Program::named("listed");
    let programs = [koushi.file_name()];
    assert_eq!(processes::another_runs(&programs), Some(false));
    assert!(processes::gone(&programs, Duration::ZERO, || ()));
    let native = koushi.start("native", &name("listed"));
    assert_eq!(native.says().as_deref(), Some("Ours"));
    assert_eq!(processes::another_runs(&programs), Some(true));
    assert!(!processes::gone(&programs, SHORT, || ()));
    drop(native);
    assert!(processes::gone(&programs, LONG, || ()));
}

/// Another kind of object has the mutex's name, so that it cannot be made.
#[test]
fn a_mutex_that_cannot_be_made_is_told_from_one_that_is_there() {
    let name = name("collision");
    let names = Names::of(&name);
    // SAFETY: the name ends with a zero, and null means the usual access.
    let event = unsafe { CreateEventW(null(), 0, 0, names.mutex.as_ptr()) };
    assert!(!event.is_null());
    let claim = claim_here(&name, SHORT).0;
    // SAFETY: made above and closed once.
    unsafe { CloseHandle(event) };
    assert_eq!(claim, Claim::Failed(ERROR_INVALID_HANDLE));
}

/// It knows only the message, which anyone can send: the browser's answer that
/// it was started with is dropped.
#[test]
fn a_tauri_client_started_later_leaves_and_only_shows_this_one() {
    let name = name("native-first");
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    for _ in 0..2 {
        let mut tauri = Other::tauri(&name);
        assert_eq!(tauri.says(), None);
        assert_eq!(tauri.ended(), 0);
        assert_eq!(next(&mut asked), Ask::Show);
        assert!(asked.try_recv().is_err());
    }
}

/// Nothing proves that it is the Tauri client, so it does not get the browser's
/// answer.
#[test]
fn a_running_tauri_client_is_only_shown_instead() {
    let name = name("tauri-first");
    let program = Program::tauri("tauri-first");
    let tauri = program.start("tauri", &name);
    assert_eq!(tauri.says().as_deref(), Some("running"));
    for _ in 0..2 {
        assert_eq!(claim_here(&name, PATIENCE).0, Claim::Running);
        assert_eq!(tauri.says().as_deref(), Some("shown with 0 answers"));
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
    assert_eq!(first.says().as_deref(), Some("asked Show"));
    assert_eq!(first.says().as_deref(), Some("asked Return(Address(..))"));
}

/// As a second start does that finds the data folder in use.
fn hand_here(name: &str, answers: &[String], patience: Duration) -> Handed {
    let names = Names::of(name);
    find(&names).map_or(Handed::Nobody, |window| {
        hand(&names, window, answers, patience)
    })
}

#[test]
fn a_second_start_with_an_address_brings_it_to_a_client_that_is_busy() {
    let name = name("busy");
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    // The app hears nothing meanwhile, and another start is just being heard.
    let _silent = Caller::new(&Names::of(&name), std::process::id(), LONG).unwrap();
    assert_eq!(hand_here(&name, &[answer_url()], LONG), Handed::Over);
    let mut second = Other::native(&name);
    assert_eq!(second.says().as_deref(), Some("Running"));
    assert_eq!(second.ended(), 0);
    // One without an address says nothing about one.
    assert_eq!(hand_here(&name, &[], LONG), Handed::Over);
    // All of it waits for the app, in its order.
    for ask in [Ask::Show, returned(), Ask::Show, returned(), Ask::Show] {
        assert_eq!(next(&mut asked), ask);
    }
    assert!(asked.try_recv().is_err());
}

/// Its address would be lost with the client that is closing.
#[test]
fn a_second_start_does_not_leave_to_a_client_that_is_closing() {
    let name = name("closing");
    let closing = Other::start("closing", &name);
    assert_eq!(closing.says().as_deref(), Some("Ours"));
    for answers in [&[][..], &[answer_url()]] {
        assert_eq!(hand_here(&name, answers, SHORT), Handed::Nobody);
    }
    // It stays when that one has ended.
    let second = Other::native(&name);
    std::thread::sleep(SHORT);
    closing.quit();
    assert_eq!(second.says().as_deref(), Some("Ours"));
    second.quit_silently();
}

/// The window took the request, and then the client began to close.
#[test]
fn an_address_that_a_client_did_not_take_any_more_is_not_called_handed_over() {
    let name = name("closed-between");
    // In place of the client's own, so that the test says when it is heard.
    let pipe = Listener::new(&Names::of(&name), std::process::id()).unwrap();
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    let second = std::thread::spawn({
        let name = name.clone();
        move || hand_here(&name, &[answer_url()], LONG)
    });
    assert_eq!(next(&mut asked), Ask::Show);
    drop(asked);
    // Hangs up without saying that it was taken.
    assert_eq!(pipe.overhear(), answer_url().into_bytes());
    assert_eq!(second.join().unwrap(), Handed::Nobody);
}

/// The client stays, but hangs up without saying that it has the address.
#[test]
fn an_address_without_an_answer_from_the_pipe_is_called_undelivered() {
    let name = name("unanswered");
    // In place of the client's own, which it then does without.
    let pipe = Listener::new(&Names::of(&name), std::process::id()).unwrap();
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);
    let second = std::thread::spawn({
        let name = name.clone();
        move || hand_here(&name, &[answer_url()], LONG)
    });
    assert_eq!(pipe.overhear(), answer_url().into_bytes());
    assert_eq!(second.join().unwrap(), Handed::Undelivered);
    // Asked twice, as it might have been closing.
    for _ in 0..2 {
        assert_eq!(next(&mut asked), Ask::Show);
    }
    assert!(asked.try_recv().is_err());
}

/// A foreign program was there first and has the name of this client's pipe:
/// the client runs without one, a second start tells that program nothing, and
/// does not leave as if the client had the address.
#[test]
fn a_foreign_process_at_the_pipe_is_not_told_the_address() {
    let foreign = Program::named("foreign-pipe");
    let name = name("foreign-pipe");
    let other = foreign.start("foreign pipe", &name);
    assert_eq!(other.says().as_deref(), Some("running"));
    let (claim, mut asked) = claim_here(&name, SHORT);
    assert_eq!(claim, Claim::Ours);

    // The client is only shown. It is asked twice, as it did not take the
    // address and might have been closing.
    let handed = hand_here(&name, &[answer_url()], LONG);
    assert_eq!(handed, Handed::Undelivered);
    assert_eq!(other.says().as_deref(), Some("overheard 0 answers"));
    for _ in 0..2 {
        assert_eq!(next(&mut asked), Ask::Show);
    }
    assert!(asked.try_recv().is_err());
    // Without an address nothing is missing.
    assert_eq!(hand_here(&name, &[], LONG), Handed::Over);
    assert_eq!(next(&mut asked), Ask::Show);
    // The same for a start that finds the data folder free.
    let mut second = Other::native(&name);
    assert_eq!(second.says().as_deref(), Some("Undelivered"));
    assert_eq!(second.ended(), 0);
    assert_eq!(other.says().as_deref(), Some("overheard 0 answers"));
    for _ in 0..2 {
        assert_eq!(next(&mut asked), Ask::Show);
    }
    assert!(asked.try_recv().is_err());

    // It would have heard it from someone who does not look.
    let caller = Caller::new(&Names::of(&name), std::process::id(), LONG).unwrap();
    assert!(!caller.say(&[answer_url()], LONG));
    assert_eq!(other.says().as_deref(), Some("overheard 1 answers"));
}

/// The Tauri client's update: it ends, an installer runs, and starts it again.
#[test]
fn a_native_client_started_during_an_update_stays_and_the_restarted_one_leaves() {
    let name = name("update");
    let program = Program::tauri("update");
    let old = program.start("tauri", &name);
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
    let program = Program::tauri("race");
    for round in 0..12 {
        let name = name(&format!("race-{round}"));
        let (tauri, native) = if round % 2 == 0 {
            let tauri = program.start("tauri", &name);
            (tauri, Other::native(&name))
        } else {
            let native = Other::native(&name);
            (program.start("tauri", &name), native)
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
        tell.send(register(&names) && matches!(place(&names), Placed::Ours(_)))
            .unwrap();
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
