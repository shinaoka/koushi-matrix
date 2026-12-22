//! The Tauri client, whose accounts an official build takes over. Both must
//! never run at once, and versions that know nothing of this one are in use.
//! Each start of the Tauri client looks for a mark that says it is running, and
//! leaves after telling the owner (`tauri-plugin-single-instance` 2.4). An
//! official build looks for the same mark and then holds it, so whichever
//! starts second leaves and the first shows its window.

use futures::channel::mpsc::UnboundedSender;

use crate::resident::Ask;

#[derive(Debug, PartialEq, Eq)]
pub enum Claim {
    /// The mark is this process's until it ends.
    Ours,
    /// The other client runs, and was asked to show its window.
    Running,
    /// It cannot be told whether the other client runs.
    Unknown,
}

pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
    platform::claim(asks)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        fs,
        io::{ErrorKind, Read as _},
        os::unix::net::{UnixListener, UnixStream},
        path::Path,
        time::Duration,
    };

    use super::*;

    /// Made from the bundle identifier `chat.koushi.desktop`.
    const SOCKET: &str = "/tmp/chat_koushi_desktop_si.sock";

    pub fn claim(asks: UnboundedSender<Ask>) -> Claim {
        claim_at(Path::new(SOCKET), asks)
    }

    pub(super) fn claim_at(socket: &Path, asks: UnboundedSender<Ask>) -> Claim {
        match UnixStream::connect(socket) {
            // Hanging up without a word is enough to be shown its window.
            Ok(_) => return Claim::Running,
            // Another person's session on this computer, with accounts of
            // its own. The Tauri client starts then, too.
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return Claim::Ours,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            // Left behind by a process that ended.
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                let _ = fs::remove_file(socket);
            }
            Err(_) => return Claim::Unknown,
        }
        let Ok(listener) = UnixListener::bind(socket) else {
            return Claim::Unknown;
        };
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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;

    // The Tauri client starts anyway when it finds the mark but no window that
    // answers for it, so a mutex alone would not keep it out.
    #[cfg(feature = "official")]
    compile_error!("an official build must keep the Tauri client out on this system first");

    pub fn claim(_: UnboundedSender<Ask>) -> Claim {
        Claim::Unknown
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

    use super::{platform::claim_at, *};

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
        assert_eq!(claim_at(&socket, asks), Claim::Ours);
        let _ = std::fs::remove_file(&socket);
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
}
