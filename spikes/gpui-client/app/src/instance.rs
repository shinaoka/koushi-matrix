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

use crate::resident::Ask;

const FILE: &str = "window.port";
const PATIENCE: Duration = Duration::from_secs(1);
const WORD: usize = 32;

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

/// Asks the process that uses `folder` to show its window.
pub fn call(folder: &Path) -> bool {
    let ask = || -> io::Result<()> {
        let text = fs::read_to_string(folder.join(FILE))?;
        let (port, word) = text.split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let port: u16 = port.parse().map_err(|_| io::ErrorKind::InvalidData)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, PATIENCE)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.write_all(word.as_bytes())?;
        stream.read_exact(&mut [0; 1])
    };
    ask().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_caller_that_read_the_folder_is_heard() {
        let folder = std::env::temp_dir().join(format!("koushi-instance-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(!call(&folder));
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
        assert!(call(&folder));
        assert_eq!(asked.try_recv().ok(), Some(Ask::Show));

        let text = fs::read_to_string(folder.join(FILE)).unwrap();
        let (port, _) = text.split_once(' ').unwrap();
        fs::write(folder.join(FILE), format!("{port} {}", "0".repeat(WORD))).unwrap();
        assert!(!call(&folder));
        assert!(asked.try_recv().is_err());
        let _ = fs::remove_dir_all(&folder);
    }
}
