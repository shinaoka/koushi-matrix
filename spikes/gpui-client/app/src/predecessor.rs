//! The Tauri client, whose accounts an official build takes over. Both must
//! never run at once, and versions that know nothing of this one are in use.
//! Each start of the Tauri client looks for a mark that says it is running, and
//! leaves after telling the owner (`tauri-plugin-single-instance` 2.4). An
//! official build looks for the same mark and then holds it, so whichever
//! starts second leaves and the first shows its window.

use futures::channel::mpsc::UnboundedSender;

use crate::resident::Ask;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The mark is this process's until it ends.
    Ours,
    /// No Tauri client of this user runs now, but another user holds the
    /// shared mark, so a Tauri client started later cannot be kept out.
    WithoutMark,
    /// The other client runs, and was asked to show its window.
    Running,
    /// The Tauri client of this user still runs, but cannot be asked for its
    /// window: on Windows, most likely in another login session.
    Elsewhere,
    /// It cannot be told whether the other client runs.
    Unknown,
    /// Nor can the mark be made: the system's error.
    Failed(u32),
}

impl Claim {
    /// Why this process must not start, when it must not and no other one shows
    /// its window instead.
    pub fn refusal(self) -> Option<String> {
        match self {
            Claim::Ours | Claim::WithoutMark | Claim::Running => None,
            Claim::Elsewhere => Some(
                "The older Koushi is still running, perhaps in another Windows session of yours; \
                 quit it there first"
                    .into(),
            ),
            Claim::Unknown => Some("Another Koushi may be running".into()),
            Claim::Failed(error) => Some(format!(
                "Another Koushi may be running (system error {error})"
            )),
        }
    }
}

pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
    platform::claim(asks)
}

/// Gives what this process was started with to the one that holds the mark, as
/// a second Tauri client does. `false` when nobody took it, and on systems
/// where the browser does not return through a second start's arguments, or
/// where these are not passed on yet (Linux).
pub fn hand_over() -> bool {
    #[cfg(windows)]
    return platform::hand_over();
    #[cfg(not(windows))]
    false
}

/// What a second start says on Windows.
#[cfg(any(windows, test))]
mod start {
    use koushi_gpui_bridge::sign_in::is_browser_return;

    /// What a process was started with. Never printed: the browser's answer
    /// signs an account in.
    pub struct Start {
        pub folder: String,
        /// The program's name first.
        pub arguments: Vec<String>,
    }

    impl Start {
        #[cfg(windows)]
        pub fn own() -> Self {
            let folder = std::env::current_dir().unwrap_or_default();
            Self {
                folder: folder.to_string_lossy().into_owned(),
                arguments: std::env::args_os()
                    .map(|argument| argument.to_string_lossy().into_owned())
                    .collect(),
            }
        }

        /// The addresses among the arguments that the browser returned to.
        pub fn answers(&self) -> Vec<String> {
            let arguments = self.arguments.iter().skip(1);
            arguments
                .filter(|argument| is_browser_return(argument))
                .cloned()
                .collect()
        }

        /// As `tauri-plugin-single-instance` writes it:
        /// `folder|program|argument|...`, ended by a zero.
        pub fn message(&self, with_answers: bool) -> Vec<u8> {
            let mut said = self.folder.clone();
            for argument in &self.arguments {
                if with_answers || !is_browser_return(argument) {
                    said.push('|');
                    said.push_str(argument);
                }
            }
            said.push('\0');
            said.into_bytes()
        }
    }

    /// Answers for the pipe. No argument has a zero in it.
    pub fn pack(answers: &[String]) -> Vec<u8> {
        answers.join("\0").into_bytes()
    }

    /// Whatever else was said is left out.
    pub fn unpack(said: &[u8]) -> Vec<String> {
        said.split(|byte| *byte == 0)
            .filter_map(|answer| std::str::from_utf8(answer).ok())
            .filter(|answer| is_browser_return(answer))
            .map(str::to_owned)
            .collect()
    }
}

/// Outcome of probing the macOS shared socket before trying to place our own.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum SocketProbe {
    /// No live owner was found (absent, or a stale socket was cleared): place ours.
    Vacant,
    /// Outcome is final without placing a socket.
    Done(Claim),
}

/// Interprets a `UnixStream::connect` result against the shared macOS socket.
///
/// The stale-socket cleanup and same-user Tauri process check are injected so
/// the `PermissionDenied` fallback can be verified on every platform.
#[cfg(any(target_os = "macos", test))]
fn interpret_socket_probe(
    connect: Result<(), std::io::ErrorKind>,
    clear_stale: impl FnOnce() -> bool,
    tauri_gone: impl FnOnce() -> bool,
) -> SocketProbe {
    use std::io::ErrorKind;

    match connect {
        // Hanging up without a word is enough to be shown its window.
        Ok(()) => SocketProbe::Done(Claim::Running),
        // Another person's, on this computer, with accounts of its own.
        // The Tauri client starts then, too, but without a mark. Even when no
        // same-user Tauri client is running right now, this process does not
        // hold the mark and cannot keep out one started later.
        Err(ErrorKind::PermissionDenied) => {
            if tauri_gone() {
                SocketProbe::Done(Claim::WithoutMark)
            } else {
                SocketProbe::Done(Claim::Unknown)
            }
        }
        Err(ErrorKind::NotFound) => SocketProbe::Vacant,
        // Left behind by a process that ended.
        Err(ErrorKind::ConnectionRefused) => {
            if clear_stale() {
                SocketProbe::Vacant
            } else {
                SocketProbe::Done(Claim::Running)
            }
        }
        Err(_) => SocketProbe::Done(Claim::Unknown),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        fs,
        io::{ErrorKind, Read as _},
        os::unix::{
            fs::MetadataExt as _,
            net::{UnixListener, UnixStream},
        },
        path::Path,
        process::Command,
        time::{Duration, Instant},
    };

    use super::*;

    /// Made from the bundle identifier `chat.koushi.desktop`.
    const SOCKET: &str = "/tmp/chat_koushi_desktop_si.sock";

    pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
        claim_at(Path::new(SOCKET), asks)
    }

    /// Removes what a crash left. `false` when another process put its own there
    /// in the meantime, which then stays.
    fn clear(socket: &Path) -> bool {
        let aside = socket.with_extension(format!("{}", std::process::id()));
        if fs::rename(socket, &aside).is_err() {
            return true;
        }
        if UnixStream::connect(&aside).is_ok() {
            let _ = fs::rename(&aside, socket);
            return false;
        }
        let _ = fs::remove_file(&aside);
        true
    }

    /// Waits a little: what started this one after an update ends just now.
    pub(super) fn gone(runs: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while runs() {
            if start.elapsed() > Duration::from_secs(3) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }

    /// Whether this person runs another program of the Tauri client's name.
    /// When that cannot be told, it may be so.
    fn tauri_runs() -> bool {
        // SAFETY: takes nothing and cannot fail.
        let user = unsafe { libc::getuid() }.to_string();
        let listed = Command::new("/bin/ps")
            .args(["-U", &user, "-o", "pid=,comm="])
            .output();
        let Ok(listed) = listed else { return true };
        if !listed.status.success() {
            return true;
        }
        names_tauri(&String::from_utf8_lossy(&listed.stdout), std::process::id())
    }

    pub(super) fn names_tauri(listed: &str, own: u32) -> bool {
        listed.lines().any(|line| {
            let (pid, program) = line.trim().split_once(' ').unwrap_or_default();
            pid.parse() != Ok(own) && program.trim().ends_with("/koushi-desktop")
        })
    }

    pub(super) fn claim_at(socket: &Path, asks: UnboundedSender<Ask>) -> Claim {
        claim_at_with(
            socket,
            asks,
            |path| UnixStream::connect(path).map(|_| ()).map_err(|e| e.kind()),
            || gone(tauri_runs),
        )
    }

    pub(super) fn claim_at_with(
        socket: &Path,
        asks: UnboundedSender<Ask>,
        connect: impl FnOnce(&Path) -> Result<(), ErrorKind>,
        tauri_gone: impl FnOnce() -> bool,
    ) -> Claim {
        match interpret_socket_probe(connect(socket), || clear(socket), tauri_gone) {
            SocketProbe::Done(claim) => return claim,
            SocketProbe::Vacant => {}
        }
        // Made aside, so that this one is known by its number before anyone else
        // can find it, then put in place unless something is there by now.
        let mark = |path: &Path| fs::metadata(path).map(|mark| mark.ino()).ok();
        let aside = socket.with_extension(format!("{}-new", std::process::id()));
        let _ = fs::remove_file(&aside);
        let Ok(listener) = UnixListener::bind(&aside) else {
            return Claim::Unknown;
        };
        let ours = mark(&aside);
        let placed = fs::hard_link(&aside, socket);
        let _ = fs::remove_file(&aside);
        if placed.is_err() {
            return Claim::Unknown;
        }
        // A Tauri client that looked just before removes this one and puts its
        // own there, at once.
        std::thread::sleep(Duration::from_millis(100));
        if ours.is_none() || mark(socket) != ours {
            return Claim::Unknown;
        }
        let listening = std::thread::Builder::new()
            .name("koushi-predecessor".into())
            .spawn(move || {
                for mut caller in listener.incoming().flatten() {
                    // Its arguments, which say nothing this client needs. It
                    // leaves once they are written.
                    let _ = caller.set_read_timeout(Some(Duration::from_secs(1)));
                    let _ = caller.by_ref().take(1 << 20).read_to_end(&mut Vec::new());
                    if asks.unbounded_send(Ask::Show).is_err() {
                        return;
                    }
                }
            });
        if listening.is_ok() {
            Claim::Ours
        } else {
            Claim::Unknown
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use zbus::blocking::{Connection, connection};

    use super::*;

    const NAME: &str = "chat.koushi.desktop.SingleInstance";
    const PATH: &str = "/chat/koushi/desktop/SingleInstance";

    struct Owner(UnboundedSender<Ask>);

    #[zbus::interface(name = "org.SingleInstance.DBus")]
    impl Owner {
        fn execute_callback(&self, _arguments: Vec<String>, _folder: String) {
            let _ = self.0.unbounded_send(Ask::Show);
        }
    }

    pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
        let Ok(builder) = connection::Builder::session() else {
            // Without a session bus the Tauri client has no mark either.
            return Claim::Unknown;
        };
        let owned = builder
            .name(NAME)
            .map(|builder| {
                builder
                    .replace_existing_names(false)
                    .allow_name_replacements(false)
            })
            .and_then(|builder| builder.serve_at(PATH, Owner(asks)))
            .and_then(connection::Builder::build);
        match owned {
            Ok(connection) => {
                // The name goes with the connection.
                std::mem::forget(connection);
                Claim::Ours
            }
            Err(zbus::Error::NameTaken) => {
                if let Ok(connection) = Connection::session() {
                    let _ = connection.call_method(
                        Some(NAME),
                        PATH,
                        Some("org.SingleInstance.DBus"),
                        "ExecuteCallback",
                        &(Vec::<String>::new(), String::new()),
                    );
                }
                Claim::Running
            }
            Err(_) => Claim::Unknown,
        }
    }
}

#[cfg(windows)]
#[path = "predecessor/windows.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use super::*;

    #[cfg(feature = "official")]
    compile_error!("an official build must keep the Tauri client out on this system first");

    pub fn claim(_: UnboundedSender<Ask>) -> Claim {
        Claim::Unknown
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::Claim;

    #[test]
    fn only_a_claim_that_leaves_doubt_is_refused_and_says_why() {
        for claim in [Claim::Ours, Claim::WithoutMark, Claim::Running] {
            assert_eq!(claim.refusal(), None);
        }
        let elsewhere = Claim::Elsewhere.refusal().unwrap();
        assert!(elsewhere.contains("another Windows session"));
        let unknown = Claim::Unknown.refusal().unwrap();
        let failed = Claim::Failed(5).refusal().unwrap();
        assert!(failed.contains("system error 5") && !unknown.contains("system error"));
    }
}

#[cfg(test)]
mod probe_tests {
    use std::io::ErrorKind;

    use koushi_gpui_bridge::accounts::StoreRoot;

    use super::*;

    /// Regression test for #2692: when macOS returns `PermissionDenied` on the
    /// shared socket (another user holds it), confirming no same-user Tauri
    /// client runs now does not hold the mark, so the official default store
    /// root must stay `StoreRoot::Shared`.
    #[test]
    fn permission_denied_fallback_does_not_claim_mark_or_exclusive_store_root() {
        let fallback = interpret_socket_probe(
            Err(ErrorKind::PermissionDenied),
            || unreachable!("PermissionDenied must not try to clear the socket"),
            || true,
        );
        assert_eq!(fallback, SocketProbe::Done(Claim::WithoutMark));
        let SocketProbe::Done(claim) = fallback else {
            unreachable!();
        };
        assert_ne!(claim, Claim::Ours);
        assert_eq!(
            crate::data_dir::store_root(true, false, Some(claim)),
            StoreRoot::Shared
        );
        // Contrast: actually holding the mark permits exclusive ownership on
        // the official default folder.
        assert_eq!(
            crate::data_dir::store_root(true, false, Some(Claim::Ours)),
            StoreRoot::Exclusive
        );

        assert_eq!(
            interpret_socket_probe(
                Err(ErrorKind::PermissionDenied),
                || unreachable!("PermissionDenied must not try to clear the socket"),
                || false,
            ),
            SocketProbe::Done(Claim::Unknown)
        );
    }

    #[test]
    fn socket_probe_outcomes_map_to_expected_claims() {
        assert_eq!(
            interpret_socket_probe(Ok(()), || unreachable!(), || unreachable!()),
            SocketProbe::Done(Claim::Running)
        );
        assert_eq!(
            interpret_socket_probe(
                Err(ErrorKind::NotFound),
                || unreachable!(),
                || unreachable!(),
            ),
            SocketProbe::Vacant
        );
        assert_eq!(
            interpret_socket_probe(
                Err(ErrorKind::ConnectionRefused),
                || true,
                || unreachable!(),
            ),
            SocketProbe::Vacant
        );
        assert_eq!(
            interpret_socket_probe(
                Err(ErrorKind::ConnectionRefused),
                || false,
                || unreachable!(),
            ),
            SocketProbe::Done(Claim::Running)
        );
        assert_eq!(
            interpret_socket_probe(Err(ErrorKind::Other), || unreachable!(), || unreachable!()),
            SocketProbe::Done(Claim::Unknown)
        );
    }
}

#[cfg(test)]
mod start_tests {
    use koushi_gpui_bridge::sign_in::REDIRECT_URI;

    use super::start::{Start, pack, unpack};

    fn answer() -> String {
        format!("{REDIRECT_URI}?code=synthetic&state=synthetic")
    }

    fn start(arguments: &[&str]) -> Start {
        Start {
            folder: "C:\\synthetic".to_owned(),
            arguments: arguments.iter().map(|one| one.to_string()).collect(),
        }
    }

    #[test]
    fn only_the_browsers_answer_is_passed_on() {
        let answer = answer();
        assert_eq!(start(&["koushi.exe", &answer]).answers(), [answer.as_str()]);
        assert!(start(&["koushi.exe"]).answers().is_empty());
        let folder = ["koushi.exe", "--data-dir", "D:\\synthetic"];
        assert!(start(&folder).answers().is_empty());
        let other = ["koushi.exe", "https://example.invalid/"];
        assert!(start(&other).answers().is_empty());
        // The program's own name is not an argument.
        assert!(start(&[&answer]).answers().is_empty());
    }

    #[test]
    fn the_message_is_the_plugins_and_can_leave_the_answer_out() {
        let answer = answer();
        let start = start(&["koushi-desktop.exe", &answer, "other"]);
        // As `tauri-plugin-single-instance` 2.4.2 writes it.
        let plugins = format!("C:\\synthetic|koushi-desktop.exe|{answer}|other\0");
        assert_eq!(start.message(true), plugins.as_bytes());
        assert_eq!(
            start.message(false),
            b"C:\\synthetic|koushi-desktop.exe|other\0"
        );
    }

    #[test]
    fn the_pipe_carries_answers_and_nothing_else() {
        let answers = [answer(), REDIRECT_URI.to_owned()];
        assert_eq!(unpack(&pack(&answers)), answers);
        assert_eq!(unpack(&pack(&answers[..1])), answers[..1]);
        for said in [
            &b""[..],
            b"\0",
            b"\0\0",
            b"\xff\0\xfe",
            b"https://example.invalid/",
        ] {
            assert!(unpack(said).is_empty());
        }
        let mixed = format!("other\0{}\0--data-dir", answers[0]);
        assert_eq!(unpack(mixed.as_bytes()), answers[..1]);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::{
        io::{Read as _, Write as _},
        os::unix::net::{UnixListener, UnixStream},
        path::PathBuf,
        time::{Duration, Instant},
    };

    use super::{
        platform::{claim_at, claim_at_with, gone, names_tauri},
        *,
    };

    fn socket(name: &str) -> PathBuf {
        let path = PathBuf::from(format!("/tmp/koushi-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_running_tauri_client_is_shown_instead() {
        let socket = socket("before");
        let tauri = UnixListener::bind(&socket).unwrap();
        let (asks, _asked) = futures::channel::mpsc::unbounded();
        assert_eq!(claim_at(&socket, asks.clone()), Claim::Running);
        // What it reads before it shows its window.
        let mut said = String::new();
        tauri.accept().unwrap().0.read_to_string(&mut said).unwrap();
        assert!(said.is_empty());

        // Its socket outlives a crash.
        drop(tauri);
        assert!(socket.exists());
        // A program another test starts just now may hold it a moment longer.
        assert!(gone(|| UnixStream::connect(&socket).is_ok()));
        assert_eq!(claim_at(&socket, asks), Claim::Ours);
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_mark_replaced_while_starting_is_not_ours() {
        let socket = socket("race");
        let (asks, _asked) = futures::channel::mpsc::unbounded();
        let tauri = std::thread::spawn({
            let socket = socket.clone();
            move || {
                while !socket.exists() {
                    std::thread::yield_now();
                }
                // As the plugin does after it found nobody.
                std::fs::remove_file(&socket).unwrap();
                UnixListener::bind(&socket).unwrap()
            }
        });
        assert_eq!(claim_at(&socket, asks), Claim::Unknown);
        let _tauri = tauri.join().unwrap();
        assert!(UnixStream::connect(&socket).is_ok(), "its mark stays");
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn another_program_of_the_same_name_is_the_tauri_client() {
        let own = "  12 /Applications/Koushi.app/Contents/MacOS/koushi-desktop\n";
        let others =
            "   7 /usr/bin/login\n  90 /Applications/Koushi.app/Contents/MacOS/koushi-mcp\n";
        assert!(!names_tauri(&format!("{own}{others}"), 12));
        assert!(names_tauri(&format!("{own}{others}"), 13));
    }

    #[test]
    fn a_tauri_client_started_later_finds_the_mark_and_shows_this_one() {
        let socket = socket("after");
        let (asks, mut asked) = futures::channel::mpsc::unbounded();
        assert_eq!(claim_at(&socket, asks), Claim::Ours);
        // As the plugin does; it exits when all of this succeeds.
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream.write_all(b"/\0\0koushi-desktop").unwrap();
        drop(stream);
        let start = Instant::now();
        while asked.try_recv().is_err() {
            assert!(start.elapsed() < Duration::from_secs(5), "never asked");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn permission_denied_on_socket_returns_without_mark_and_never_places_socket() {
        let socket = socket("denied");
        let (asks, _asked) = futures::channel::mpsc::unbounded();
        assert_eq!(
            claim_at_with(
                &socket,
                asks.clone(),
                |_| Err(std::io::ErrorKind::PermissionDenied),
                || true,
            ),
            Claim::WithoutMark
        );
        assert!(!socket.exists());
        assert_eq!(
            claim_at_with(
                &socket,
                asks,
                |_| Err(std::io::ErrorKind::PermissionDenied),
                || false,
            ),
            Claim::Unknown
        );
        assert!(!socket.exists());
    }
}
