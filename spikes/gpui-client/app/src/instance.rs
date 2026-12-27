//! A second start of the app shows the window of the first, which may have
//! been put away. The first listens on this computer only and leaves the port
//! in its data folder, with a word that proves the caller could read it.
//!
//! A second start also brings the addresses that the browser returned to, except
//! on Windows. There they take the named pipe of `predecessor` and no other way,
//! so this one neither sends nor takes any.

use std::{
    fs::{self, OpenOptions},
    hash::{BuildHasher as _, RandomState},
    io::{self, Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use futures::channel::mpsc::UnboundedSender;
use koushi_gpui_bridge::sign_in::is_browser_return;

use crate::resident::{Address, Ask};

const FILE: &str = "window.port";
const PATIENCE: Duration = Duration::from_secs(1);
const WORD: usize = 32;
/// More than a browser return needs, and never a reason to read on.
const LONGEST: usize = 64 * 1024;
const MOST: usize = if cfg!(windows) { 0 } else { 16 };
/// A request with this count asks the running process to quit.
const QUIT: u32 = u32::MAX;

/// Keeps the address file while the process runs and removes it on exit.
pub struct Instance {
    path: PathBuf,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Listens until the process ends.
pub fn listen(folder: &Path, asks: UnboundedSender<Ask>) -> io::Result<Instance> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let random = || RandomState::new().hash_one(std::process::id());
    let word = format!("{:016x}{:016x}", random(), random());
    let path = folder.join(FILE);
    // A new file, so that it gets these permissions.
    let _ = fs::remove_file(&path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    write!(
        options.open(&path)?,
        "{} {word}",
        listener.local_addr()?.port()
    )?;
    let instance = Instance { path };
    std::thread::Builder::new()
        .name("koushi-second-start".into())
        .spawn(move || {
            for mut caller in listener.incoming().flatten() {
                if !knows(&mut caller, &word).unwrap_or(false) {
                    continue;
                }
                // Say that the word was right. The caller sends an address,
                // which may carry a sign-in code, only after this. It is no
                // proof of who listens: the caller has just sent the word, and
                // the answer is always the same.
                if caller.write_all(b"1").is_err() {
                    continue;
                }
                match receives(&mut caller) {
                    Ok(Request::Quit) => {
                        if asks.unbounded_send(Ask::Quit).is_err() {
                            return;
                        }
                    }
                    Ok(Request::Returns(returns)) => {
                        for url in returns {
                            if !is_browser_return(&url) {
                                continue;
                            }
                            if asks.unbounded_send(Ask::Return(Address(url))).is_err() {
                                return;
                            }
                        }
                        if asks.unbounded_send(Ask::Show).is_err() {
                            return;
                        }
                    }
                    Err(_) => continue,
                }
                // The answer promises that the request was handled.
                let _ = caller.write_all(b"1");
            }
        })?;
    Ok(instance)
}

fn knows(caller: &mut TcpStream, word: &str) -> io::Result<bool> {
    caller.set_read_timeout(Some(PATIENCE))?;
    let mut said = [0; WORD];
    caller.read_exact(&mut said)?;
    Ok(said == word.as_bytes())
}

enum Request {
    Quit,
    Returns(Vec<String>),
}

/// Reads the addresses the browser returned to, which are never written to a
/// file. A length prefix keeps the channel free of framing of its own.
fn receives(caller: &mut TcpStream) -> io::Result<Request> {
    let mut count = [0; 4];
    caller.read_exact(&mut count)?;
    let count = u32::from_be_bytes(count);
    if count == QUIT {
        return Ok(Request::Quit);
    }
    let count = count as usize;
    if count > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut returns = Vec::with_capacity(count);
    for _ in 0..count {
        let mut length = [0; 4];
        caller.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        if length > LONGEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; length];
        caller.read_exact(&mut bytes)?;
        returns.push(String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?);
    }
    Ok(Request::Returns(returns))
}

/// Connects to the listener in `folder` and waits for it to accept the word
/// before anything else is sent. Whoever listens at that port could say so.
fn connect(folder: &Path) -> io::Result<TcpStream> {
    let text = fs::read_to_string(folder.join(FILE))?;
    let (port, word) = text.split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
    let port: u16 = port.parse().map_err(|_| io::ErrorKind::InvalidData)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, PATIENCE)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.write_all(word.as_bytes())?;
    let mut accepted = [0; 1];
    stream.read_exact(&mut accepted)?;
    if accepted[0] != b'1' {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(stream)
}

fn acknowledge(mut stream: TcpStream) -> io::Result<()> {
    let mut ack = [0; 1];
    stream.read_exact(&mut ack)?;
    if ack[0] != b'1' {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

/// Tells the process that uses `folder` to show its window.
pub fn show(folder: &Path) -> bool {
    send(folder, &[])
}

/// Tells the process that uses `folder` to show its window and handle the
/// browser returns, if any.
#[cfg(not(windows))]
pub fn call(folder: &Path, returns: &[String]) -> bool {
    send(folder, returns)
}

fn send(folder: &Path, returns: &[String]) -> bool {
    let ask = || -> io::Result<()> {
        let mut stream = connect(folder)?;
        let count = u32::try_from(returns.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        stream.write_all(&count.to_be_bytes())?;
        for url in returns {
            let length = u32::try_from(url.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            stream.write_all(&length.to_be_bytes())?;
            stream.write_all(url.as_bytes())?;
        }
        acknowledge(stream)
    };
    ask().is_ok()
}

/// Tells the process that uses `folder` to quit cleanly.
pub fn quit(folder: &Path) -> bool {
    let ask = || -> io::Result<()> {
        let mut stream = connect(folder)?;
        stream.write_all(&QUIT.to_be_bytes())?;
        acknowledge(stream)
    };
    ask().is_ok()
}

#[cfg(test)]
mod tests {
    use koushi_gpui_bridge::sign_in::REDIRECT_URI;

    use super::*;

    #[test]
    fn only_a_caller_that_read_the_folder_is_heard() {
        let folder = std::env::temp_dir().join(format!("koushi-instance-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(!show(&folder));
        let (asks, mut asked) = futures::channel::mpsc::unbounded();
        let listener = listen(&folder, asks).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(folder.join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(show(&folder));
        assert_eq!(asked.try_recv().ok(), Some(Ask::Show));

        // The browser's answer reaches the running process, and only that. On
        // Windows it does not: there it has a way of its own.
        let answer = format!("{REDIRECT_URI}?code=synthetic&state=synthetic");
        let other = "https://example.invalid/".to_owned();
        let taken = send(&folder, &[answer.clone(), other]);
        assert_eq!(taken, cfg!(not(windows)));
        if taken {
            assert_eq!(
                asked.try_recv().ok(),
                Some(Ask::Return(Address(answer.clone())))
            );
            assert_eq!(asked.try_recv().ok(), Some(Ask::Show));
        }
        assert!(!format!("{asked:?}").contains(&answer));
        assert!(asked.try_recv().is_err());

        // The listener can also be asked to quit cleanly.
        assert!(quit(&folder));
        assert_eq!(asked.try_recv().ok(), Some(Ask::Quit));
        assert!(asked.try_recv().is_err());

        let text = fs::read_to_string(folder.join(FILE)).unwrap();
        let (port, _) = text.split_once(' ').unwrap();
        fs::write(folder.join(FILE), format!("{port} {}", "0".repeat(WORD))).unwrap();
        assert!(!send(&folder, &[answer]));
        assert!(asked.try_recv().is_err());

        drop(listener);
        assert!(!folder.join(FILE).exists());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_caller_sends_the_address_only_after_the_listener_accepts_the_word() {
        use std::net::TcpListener as StdTcpListener;

        let folder =
            std::env::temp_dir().join(format!("koushi-instance-proof-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let listener = StdTcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let word = "a".repeat(WORD);
        fs::write(folder.join(FILE), format!("{port} {word}")).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut said = [0; WORD];
            stream.read_exact(&mut said).unwrap();
            // Nothing follows the word until this listener answers it.
            stream
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            let mut extra = [0; 1];
            let result = stream.read(&mut extra);
            assert!(matches!(
                result,
                Err(error) if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                )
            ));
        });
        assert!(!send(
            &folder,
            &[format!(
                "{}?code=secret&state=secret",
                koushi_gpui_bridge::sign_in::REDIRECT_URI
            )]
        ));
        server.join().unwrap();
        let _ = fs::remove_dir_all(&folder);
    }
}
