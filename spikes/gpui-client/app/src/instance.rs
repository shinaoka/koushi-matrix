//! A second start of the app shows the window of the first, which may have
//! been put away. The first listens on this computer only and leaves the port
//! in its data folder, with a word that proves the caller could read it.

use std::{
    fs::{self, OpenOptions},
    hash::{BuildHasher as _, RandomState},
    io::{self, Read as _, Write as _},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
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
const MOST: usize = 16;

/// Listens until the process ends.
pub fn listen(folder: &Path, asks: UnboundedSender<Ask>) -> io::Result<()> {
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
    std::thread::Builder::new()
        .name("koushi-second-start".into())
        .spawn(move || {
            for mut caller in listener.incoming().flatten() {
                if !knows(&mut caller, &word).unwrap_or(false) {
                    continue;
                }
                let Ok(returns) = receives(&mut caller) else {
                    continue;
                };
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
                // The answer promises that the window was asked for.
                let _ = caller.write_all(b"1");
            }
        })?;
    Ok(())
}

fn knows(caller: &mut TcpStream, word: &str) -> io::Result<bool> {
    caller.set_read_timeout(Some(PATIENCE))?;
    let mut said = [0; WORD];
    caller.read_exact(&mut said)?;
    Ok(said == word.as_bytes())
}

/// Reads the addresses the browser returned to, which are never written to a
/// file. A length prefix keeps the channel free of framing of its own.
fn receives(caller: &mut TcpStream) -> io::Result<Vec<String>> {
    let mut count = [0; 4];
    caller.read_exact(&mut count)?;
    let count = u32::from_be_bytes(count) as usize;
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
    Ok(returns)
}

/// Tells the process that uses `folder` to show its window and handle the
/// browser returns, if any.
pub fn call(folder: &Path, returns: &[String]) -> bool {
    let ask = || -> io::Result<()> {
        let text = fs::read_to_string(folder.join(FILE))?;
        let (port, word) = text.split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let port: u16 = port.parse().map_err(|_| io::ErrorKind::InvalidData)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, PATIENCE)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.write_all(word.as_bytes())?;
        let count = u32::try_from(returns.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        stream.write_all(&count.to_be_bytes())?;
        for url in returns {
            let length = u32::try_from(url.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            stream.write_all(&length.to_be_bytes())?;
            stream.write_all(url.as_bytes())?;
        }
        stream.read_exact(&mut [0; 1])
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
        assert!(!call(&folder, &[]));
        let (asks, mut asked) = futures::channel::mpsc::unbounded();
        listen(&folder, asks).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(folder.join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(call(&folder, &[]));
        assert_eq!(asked.try_recv().ok(), Some(Ask::Show));

        // The browser's answer reaches the running process, and only that.
        let answer = format!("{REDIRECT_URI}?code=synthetic&state=synthetic");
        assert!(call(
            &folder,
            &[answer.clone(), "https://example.invalid/".to_owned()]
        ));
        assert_eq!(
            asked.try_recv().ok(),
            Some(Ask::Return(Address(answer.clone())))
        );
        assert_eq!(asked.try_recv().ok(), Some(Ask::Show));
        assert!(!format!("{asked:?}").contains(&answer));
        assert!(asked.try_recv().is_err());

        let text = fs::read_to_string(folder.join(FILE)).unwrap();
        let (port, _) = text.split_once(' ').unwrap();
        fs::write(folder.join(FILE), format!("{port} {}", "0".repeat(WORD))).unwrap();
        assert!(!call(&folder, &[answer]));
        assert!(asked.try_recv().is_err());
        let _ = fs::remove_dir_all(&folder);
    }
}
