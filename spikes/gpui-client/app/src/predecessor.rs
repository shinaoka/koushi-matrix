//! The Tauri client, whose accounts an official build takes over. Both must
//! never run at once, and versions that know nothing of this one are in use.
//! Each start of the Tauri client looks for a mark that says it is running, and
//! leaves after telling the owner (`tauri-plugin-single-instance` 2.4). An
//! official build looks for the same mark and then holds it, so whichever
//! starts second leaves and the first shows its window.

use futures::channel::mpsc::UnboundedSender;
use koushi_gpui_bridge::sign_in::is_browser_return;

use crate::resident::Ask;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The mark is this process's until it ends.
    Ours,
    /// No Tauri client of this user runs now, but another user holds the
    /// shared mark, so a Tauri client started later cannot be kept out.
    WithoutMark,
    /// The other client runs, and was asked to show its window. It has the
    /// browser's answer, if there was one, unless it is the Tauri client on
    /// Windows, which is only ever shown.
    Running,
    /// The other client runs, but did not take the browser's answer.
    Undelivered,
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
            Claim::Undelivered => Some(UNDELIVERED.into()),
            Claim::Unknown => Some("Another Koushi may be running".into()),
            Claim::Failed(error) => Some(format!(
                "Another Koushi may be running (system error {error})"
            )),
        }
    }
}

/// Without the address, which signs an account in.
pub const UNDELIVERED: &str =
    "The Koushi that runs did not get the browser's answer; start the sign-in again there";

pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
    platform::claim(asks)
}

/// What became of a second start's request to the client that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handed {
    /// It shows its window. It also said that it has the browser's answer, if
    /// there was one. The Tauri client on Windows cannot be given that, and is
    /// only shown.
    Over,
    /// It shows its window, but never said that it has the browser's answer.
    Undelivered,
    /// Nobody took anything, or the client is closing. Worth another try.
    Nobody,
}

/// Has the client that holds the mark show its window, and gives it the
/// browser's answer if it is this very program. Only on Windows: elsewhere a
/// second start that finds the data folder in use reaches the first through
/// that folder (`instance`), and on Linux one that finds the mark brings its
/// arguments along (`claim`).
pub fn hand_over() -> Handed {
    #[cfg(windows)]
    return platform::hand_over();
    #[cfg(not(windows))]
    Handed::Nobody
}

/// The browser's answers among a second start's arguments.
pub fn browser_returns(arguments: impl IntoIterator<Item = String>) -> Vec<String> {
    arguments
        .into_iter()
        .filter(|argument| is_browser_return(argument))
        .collect()
}

/// The addresses that the browser returned to, which it starts a client with on
/// Windows. Never printed: they sign an account in.
#[cfg(any(windows, test))]
mod answers {
    use super::{browser_returns, is_browser_return};

    /// Those that this process was started with.
    #[cfg(windows)]
    pub fn own() -> Vec<String> {
        among(std::env::args_os().map(|argument| argument.to_string_lossy().into_owned()))
    }

    /// The first argument is the program's name.
    pub fn among(arguments: impl Iterator<Item = String>) -> Vec<String> {
        browser_returns(arguments.skip(1))
    }

    /// For the pipe. No argument has a zero in it.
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
    use std::time::Duration;

    use zbus::blocking::{Connection, connection};

    use super::*;
    use crate::resident::Address;

    const NAME: &str = "chat.koushi.desktop.SingleInstance";
    const PATH: &str = "/chat/koushi/desktop/SingleInstance";
    const INTERFACE: &str = "org.SingleInstance.DBus";
    /// For the client that has the name. One that hangs never answers.
    const PATIENCE: Duration = Duration::from_secs(5);

    struct Owner(UnboundedSender<Ask>);

    #[zbus::interface(name = "org.SingleInstance.DBus")]
    impl Owner {
        /// An error when nobody hears of it any more, so that the caller does
        /// not leave as if it had been taken.
        fn execute_callback(
            &self,
            arguments: Vec<String>,
            _folder: String,
        ) -> zbus::fdo::Result<()> {
            let returns = browser_returns(arguments)
                .into_iter()
                .map(|url| Ask::Return(Address(url)));
            for ask in returns.chain([Ask::Show]) {
                self.0
                    .unbounded_send(ask)
                    .map_err(|_| zbus::fdo::Error::Failed("closing".into()))?;
            }
            Ok(())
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
            Err(zbus::Error::NameTaken) => bring(session(), std::env::args().collect()),
            Err(_) => Claim::Unknown,
        }
    }

    pub(super) fn session() -> zbus::Result<Connection> {
        connection::Builder::session()?
            .method_timeout(PATIENCE)
            .build()
    }

    /// Brings this start's arguments to the client that has the name. It runs
    /// and has them only if it answers in time and without an error. The error
    /// itself is not passed on.
    ///
    /// The Tauri client answers in any case, but takes an address only when it
    /// is all that a start was given (`handle_cli_arguments` of
    /// `tauri-plugin-deep-link` 2.4). So each address goes alone, whatever else
    /// was there, which this client ignores next to one as well (`parse_args`).
    pub(super) fn bring(session: zbus::Result<Connection>, arguments: Vec<String>) -> Claim {
        let returns = browser_returns(arguments.iter().skip(1).cloned());
        let failure = if returns.is_empty() {
            Claim::Unknown
        } else {
            Claim::Undelivered
        };
        let calls = if returns.is_empty() {
            vec![arguments]
        } else {
            let program = arguments.into_iter().next().unwrap_or_default();
            returns
                .into_iter()
                .map(|url| vec![program.clone(), url])
                .collect()
        };
        let folder = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let answered = session.and_then(|connection| {
            calls.into_iter().try_for_each(|arguments| {
                connection
                    .call_method(
                        Some(NAME),
                        PATH,
                        Some(INTERFACE),
                        "ExecuteCallback",
                        &(arguments, folder.as_str()),
                    )
                    .map(drop)
            })
        });
        answered.map_or(failure, |()| Claim::Running)
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "predecessor/linux_tests.rs"]
mod linux_tests;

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
mod browser_return_tests {
    use koushi_gpui_bridge::sign_in::REDIRECT_URI;

    use super::browser_returns;

    #[test]
    fn a_second_start_passes_on_only_the_browsers_answers() {
        let answer = format!("{REDIRECT_URI}?code=synthetic&state=synthetic");
        let arguments = [
            "koushi-desktop.exe".to_owned(),
            answer.clone(),
            "--data-dir".to_owned(),
            "D:\\synthetic".to_owned(),
            "https://example.invalid/".to_owned(),
        ];
        assert_eq!(browser_returns(arguments), vec![answer]);
        assert!(browser_returns(Vec::new()).is_empty());
        // An address with another scheme is not ours.
        let other = "https://example.invalid/auth/callback?code=synthetic&state=synthetic";
        assert!(browser_returns([other.to_owned()]).is_empty());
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
        let undelivered = Claim::Undelivered.refusal().unwrap();
        assert!(undelivered.contains("start the sign-in again"));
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
mod answers_tests {
    use koushi_gpui_bridge::sign_in::REDIRECT_URI;

    use super::answers::{among, pack, unpack};

    fn answer() -> String {
        format!("{REDIRECT_URI}?code=synthetic&state=synthetic")
    }

    #[test]
    fn only_the_browsers_answer_is_passed_on() {
        let among = |arguments: &[&str]| among(arguments.iter().map(|one| one.to_string()));
        let answer = answer();
        assert_eq!(among(&["koushi.exe", &answer]), [answer.as_str()]);
        assert!(among(&["koushi.exe"]).is_empty());
        assert!(among(&["koushi.exe", "--data-dir", "D:\\synthetic"]).is_empty());
        assert!(among(&["koushi.exe", "https://example.invalid/"]).is_empty());
        // The program's own name is not an argument.
        assert!(among(&[&answer]).is_empty());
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
