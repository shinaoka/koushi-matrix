//! Finding, checking and installing a release without Tauri. The feeds, the key
//! and the archives are those of the Tauri client, so an installation of either
//! client can be followed by one of the other.

use std::{collections::HashMap, time::Duration};

use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;

use crate::{
    PendingUpdate,
    channel_policy::{STABLE_UPDATE_ENDPOINT, select_newer_candidate},
};

const FEED_LIMIT: usize = 1 << 20;
const ARCHIVE_LIMIT: usize = 1 << 30;

/// Where the archive of a release is, and its signature. Nothing here is
/// trusted until [`Feeds::download`] has checked the archive.
#[derive(Clone, Debug)]
pub struct Release {
    version: Version,
    url: String,
    signature: String,
    can_install: bool,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    platforms: HashMap<String, Platform>,
}

#[derive(Deserialize)]
struct Platform {
    signature: String,
    url: String,
}

#[derive(Clone)]
pub struct Feeds {
    client: reqwest::Client,
    public_key: String,
    current: Version,
    can_install: bool,
}

impl Feeds {
    /// `public_key` as the Tauri updater takes it. `None` when it is not one,
    /// or when `current` is not a version. When `can_install` is `false`,
    /// checks still report newer releases as notification-only with a release
    /// page link, while [`Feeds::download`] and installation refuse them.
    pub fn new(public_key: &str, current: &str, can_install: bool) -> Option<Self> {
        Self::with(public_key, current, can_install, true)
    }

    fn with(public_key: &str, current: &str, can_install: bool, https_only: bool) -> Option<Self> {
        key(public_key)?;
        Some(Self {
            client: reqwest::Client::builder()
                .https_only(https_only)
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(Duration::from_secs(60))
                .user_agent("Koushi desktop update checker")
                .build()
                .ok()?,
            public_key: public_key.to_owned(),
            current: Version::parse(current).ok()?,
            can_install,
        })
    }

    /// The newest release of the feeds, if it is newer than this one and made
    /// for `target`, such as `darwin-aarch64`.
    pub async fn check(
        &self,
        endpoints: &[&str],
        target: &str,
    ) -> Result<Option<PendingUpdate<Release>>, ()> {
        let mut newest: Option<PendingUpdate<Release>> = None;
        for endpoint in endpoints {
            let bytes = self.get(endpoint, FEED_LIMIT).await?;
            if let Some(candidate) = self.parse_manifest(&bytes, target)? {
                newest = Some(select_newer_candidate(newest, candidate, |update| {
                    &update.version
                }));
            }
        }
        Ok(newest)
    }

    /// Selects the newest release from already-fetched feed manifests.
    pub fn check_manifests<'a>(
        &self,
        manifests: impl IntoIterator<Item = &'a [u8]>,
        target: &str,
    ) -> Result<Option<PendingUpdate<Release>>, ()> {
        let mut newest: Option<PendingUpdate<Release>> = None;
        for bytes in manifests {
            if let Some(candidate) = self.parse_manifest(bytes, target)? {
                newest = Some(select_newer_candidate(newest, candidate, |update| {
                    &update.version
                }));
            }
        }
        Ok(newest)
    }

    fn parse_manifest(
        &self,
        bytes: &[u8],
        target: &str,
    ) -> Result<Option<PendingUpdate<Release>>, ()> {
        let mut manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| ())?;
        let version = manifest.version.trim_start_matches('v');
        let version = Version::parse(version).map_err(|_| ())?;
        let Some(platform) = manifest.platforms.remove(target) else {
            return Ok(None);
        };
        if version <= self.current {
            return Ok(None);
        }
        let notification_only = !self.can_install;
        let release_url = notification_only.then(|| release_page_url(&version));
        Ok(Some(PendingUpdate {
            version: version.to_string(),
            notification_only,
            release_url,
            update: Release {
                version,
                url: platform.url,
                signature: platform.signature,
                can_install: self.can_install,
            },
            bytes: None,
        }))
    }

    /// The archive, once its signature is known to be good.
    pub async fn download(&self, release: &Release) -> Result<Vec<u8>, ()> {
        if !self.can_install || !release.can_install {
            return Err(());
        }
        let bytes = self.get(&release.url, ARCHIVE_LIMIT).await?;
        verify(
            &bytes,
            &release.signature,
            &self.public_key,
            &release.version,
        )?;
        Ok(bytes)
    }

    async fn get(&self, url: &str, limit: usize) -> Result<Vec<u8>, ()> {
        let response = self.client.get(url).send().await.map_err(|_| ())?;
        let mut response = response.error_for_status().map_err(|_| ())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if bytes.len() + chunk.len() > limit {
                return Err(());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

fn release_page_url(version: &Version) -> String {
    let releases = STABLE_UPDATE_ENDPOINT
        .split_once("/latest/")
        .map_or(STABLE_UPDATE_ENDPOINT, |(base, _)| base);
    format!("{releases}/tag/v{version}")
}

/// Tauri wraps the files of minisign in another layer of Base64.
fn unwrapped(text: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn key(text: &str) -> Option<PublicKey> {
    PublicKey::decode(&unwrapped(text)?).ok()
}

fn verify(bytes: &[u8], signature: &str, public_key: &str, version: &Version) -> Result<(), ()> {
    let signature = unwrapped(signature).ok_or(())?;
    let signature = Signature::decode(&signature).map_err(|_| ())?;
    key(public_key)
        .ok_or(())?
        .verify(bytes, &signature, true)
        .map_err(|_| ())?;
    // Good only now: `verify` covers the comment too.
    if signed_for(signature.trusted_comment(), version) {
        Ok(())
    } else {
        Err(())
    }
}

/// The feed is not signed, so it could offer an old archive under a new number.
/// Archives signed by older tools name no version; installation looks inside.
fn signed_for(comment: &str, version: &Version) -> bool {
    comment
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .is_none_or(|signed| {
            Version::parse(signed.trim_start_matches('v')).is_ok_and(|signed| signed == *version)
        })
}

#[cfg(target_os = "macos")]
pub use macos::{install, is_replaceable, relaunch_for_predecessor, running_bundle};

#[cfg(target_os = "windows")]
pub use windows::install;

/// Windows installs through the same unsigned NSIS installer the Tauri client
/// uses. The archive was checked against the updater signature before it got
/// here; Authenticode is deliberately not required.
#[cfg(any(target_os = "windows", test))]
mod windows {
    use std::{ffi::OsStr, path::Path};

    use super::Release;

    /// The arguments the Tauri updater passes to an NSIS installer: passive,
    /// update mode, restart, and the arguments this process was started with.
    pub(super) fn installer_arguments(arguments: &[String]) -> String {
        let mut line = vec![
            "/P".to_owned(),
            "/UPDATE".to_owned(),
            "/R".to_owned(),
            "/ARGS".to_owned(),
        ];
        line.extend(arguments.iter().map(|argument| escape_argument(argument)));
        line.join(" ")
    }

    /// Quotes an argument as Windows programs parse it, and quotes `/` so NSIS
    /// does not read an application argument as one of its own switches.
    fn escape_argument(argument: &str) -> String {
        let quote = argument.is_empty()
            || argument
                .bytes()
                .any(|byte| matches!(byte, b' ' | b'\t' | b'/'));
        let mut escaped = String::new();
        if quote {
            escaped.push('"');
        }
        let mut backslashes = 0usize;
        for character in argument.chars() {
            if character == '\\' {
                backslashes += 1;
            } else {
                if character == '"' {
                    escaped.extend(std::iter::repeat_n('\\', backslashes + 1));
                }
                backslashes = 0;
            }
            escaped.push(character);
        }
        if quote {
            escaped.extend(std::iter::repeat_n('\\', backslashes));
            escaped.push('"');
        }
        escaped
    }

    #[cfg(target_os = "windows")]
    pub fn install(archive: &[u8], release: &Release) -> Result<(), ()> {
        let arguments: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        install_with(archive, release, &arguments, |installer, parameters| {
            use std::{os::windows::process::CommandExt as _, process::Command};
            let mut command = Command::new(installer);
            command.raw_arg(parameters);
            command.spawn().map(|_| ()).map_err(|_| ())
        })
    }

    pub(super) fn install_with(
        archive: &[u8],
        release: &Release,
        arguments: &[String],
        launch: impl FnOnce(&Path, &OsStr) -> Result<(), ()>,
    ) -> Result<(), ()> {
        if !release.can_install {
            return Err(());
        }
        let directory = tempfile::Builder::new()
            .prefix(&format!("koushi-{}-updater-", release.version))
            .tempdir()
            .map_err(|_| ())?;
        let installer = directory.path().join("Koushi-windows-x64-unsigned.exe");
        std::fs::write(&installer, archive).map_err(|_| ())?;
        let parameters = installer_arguments(arguments);
        launch(&installer, OsStr::new(&parameters))?;
        // The installer outlives this process. Keep the staged file until the
        // installer has started instead of removing it here.
        #[cfg(all(target_os = "windows", not(test)))]
        let _ = directory.keep();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        ffi::{CString, OsString},
        fs, io,
        os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _},
        path::{Path, PathBuf},
        process::Command,
        time::{Duration, Instant},
    };

    use semver::Version;

    use super::Release;

    /// The application this process was started from.
    pub fn running_bundle() -> Option<PathBuf> {
        bundle_of(&std::env::current_exe().ok()?)
    }

    fn bundle_of(executable: &Path) -> Option<PathBuf> {
        let contents = executable.parent()?.parent()?;
        let bundle = contents.parent()?;
        (contents.ends_with("Contents") && bundle.extension()? == "app")
            .then(|| bundle.to_path_buf())
    }

    /// Whether this user may replace `bundle`: not in a folder of the
    /// administrator's, nor where macOS runs a fresh download from.
    pub fn is_replaceable(bundle: &Path) -> bool {
        let folder = bundle
            .parent()
            .and_then(|folder| CString::new(folder.as_os_str().as_bytes()).ok());
        // SAFETY: the string ends in NUL and outlives the call, which only
        // reads it.
        folder.is_some_and(|folder| unsafe { libc::access(folder.as_ptr(), libc::W_OK) } == 0)
    }

    /// The Tauri client, once it has put another version in its place, runs
    /// that version's executable as
    /// `--koushi-relaunch-helper OLD_PID BUNDLE [ARGUMENTS]` and ends. This is
    /// the other half: when the process was started so, it waits for the old
    /// one to end, opens the bundle, and gives the exit code to end with. A
    /// second one must never be opened next to a running one, so it gives up
    /// after a while.
    pub fn relaunch_for_predecessor() -> Option<i32> {
        let arguments: Vec<_> = std::env::args_os().skip(1).collect();
        relaunch(&arguments, Duration::from_secs(15), |arguments| {
            let mut open = Command::new("/usr/bin/open");
            open.args(arguments)
                .status()
                .is_ok_and(|status| status.success())
        })
    }

    fn relaunch(
        arguments: &[OsString],
        patience: Duration,
        open: impl FnOnce(&[OsString]) -> bool,
    ) -> Option<i32> {
        let (flag, plan) = arguments.split_first()?;
        if flag != "--koushi-relaunch-helper" {
            return None;
        }
        let [pid, bundle, rest @ ..] = plan else {
            return Some(2);
        };
        let pid = pid.to_str().and_then(|pid| pid.parse::<libc::pid_t>().ok());
        let Some(pid) = pid.filter(|pid| *pid > 0) else {
            return Some(2);
        };
        let start = Instant::now();
        // SAFETY: signal 0 reaches nobody; it only asks whether the process is.
        while unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        {
            if start.elapsed() > patience {
                return Some(1);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut call = vec!["-n".into(), bundle.clone(), "--args".into()];
        call.extend_from_slice(rest);
        Some(if open(&call) { 0 } else { 1 })
    }

    /// Puts the application in the checked `archive` where `bundle` is. On
    /// failure `bundle` is as it was. The running process keeps its old files.
    pub fn install(bundle: &Path, archive: &[u8], release: &Release) -> Result<(), ()> {
        if !release.can_install || !is_replaceable(bundle) {
            return Err(());
        }
        // Next to the application: only within one volume can the two be
        // exchanged in a single step.
        let staging = tempfile::Builder::new()
            .prefix(".koushi-update-")
            .tempdir_in(bundle.parent().ok_or(())?)
            .map_err(|_| ())?;
        let mut files = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        // Leaves out what would land outside of the folder.
        files.unpack(staging.path()).map_err(|_| ())?;
        let mut unpacked = fs::read_dir(staging.path())
            .map_err(|_| ())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| ())?
            .into_iter()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|end| end == "app"));
        let (Some(new), None) = (unpacked.next(), unpacked.next()) else {
            return Err(());
        };
        let identity = property(bundle, "CFBundleIdentifier").ok_or(())?;
        let version = property(&new, "CFBundleShortVersionString").ok_or(())?;
        if property(&new, "CFBundleIdentifier").as_ref() != Some(&identity)
            || version != release.version.to_string()
            // It may have been replaced by hand since the check.
            || property(bundle, "CFBundleShortVersionString")
                .and_then(|installed| Version::parse(&installed).ok())
                .is_none_or(|installed| installed >= release.version)
        {
            return Err(());
        }
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).map_err(|_| ())?;
        // The old one goes with the folder.
        exchange(&new, bundle).map_err(|_| ())
    }

    fn property(bundle: &Path, name: &str) -> Option<String> {
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", name, "raw", "-o", "-"])
            .arg(bundle.join("Contents/Info.plist"))
            .output()
            .ok()?;
        let value = String::from_utf8(output.stdout).ok()?;
        output.status.success().then(|| value.trim_end().to_owned())
    }

    fn exchange(new: &Path, bundle: &Path) -> io::Result<()> {
        let from = CString::new(new.as_os_str().as_bytes())?;
        let to = CString::new(bundle.as_os_str().as_bytes())?;
        // SAFETY: both strings end in NUL and outlive the call, which only
        // reads them.
        match unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    #[cfg(test)]
    mod tests;
}

#[cfg(test)]
mod tests;
