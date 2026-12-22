//! Finding, checking and installing a release without Tauri. The feeds, the key
//! and the archives are those of the Tauri client, so an installation of either
//! client can be followed by one of the other.

use std::{collections::HashMap, time::Duration};

use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;

use crate::{PendingUpdate, channel_policy::select_newer_candidate};

const FEED_LIMIT: usize = 1 << 20;
const ARCHIVE_LIMIT: usize = 1 << 30;

/// Where the archive of a release is, and its signature. Nothing here is
/// trusted until [`Feeds::download`] has checked the archive.
#[derive(Clone, Debug)]
pub struct Release {
    version: Version,
    url: String,
    signature: String,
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
}

impl Feeds {
    /// `public_key` as the Tauri updater takes it. `None` when it is not one,
    /// or when `current` is not a version.
    pub fn new(public_key: &str, current: &str) -> Option<Self> {
        Self::with(public_key, current, true)
    }

    fn with(public_key: &str, current: &str, https_only: bool) -> Option<Self> {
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
            let mut manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| ())?;
            let version = manifest.version.trim_start_matches('v');
            let version = Version::parse(version).map_err(|_| ())?;
            let Some(platform) = manifest.platforms.remove(target) else {
                continue;
            };
            if version <= self.current {
                continue;
            }
            let candidate = PendingUpdate {
                version: version.to_string(),
                notification_only: false,
                release_url: None,
                update: Release {
                    version,
                    url: platform.url,
                    signature: platform.signature,
                },
                bytes: None,
            };
            newest = Some(select_newer_candidate(newest, candidate, |update| {
                &update.version
            }));
        }
        Ok(newest)
    }

    /// The archive, once its signature is known to be good.
    pub async fn download(&self, release: &Release) -> Result<Vec<u8>, ()> {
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
pub use macos::{install, running_bundle};

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        ffi::CString,
        fs, io,
        os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _},
        path::{Path, PathBuf},
        process::Command,
    };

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

    /// Puts the application in the checked `archive` where `bundle` is. On
    /// failure `bundle` is as it was. The running process keeps its old files.
    pub fn install(bundle: &Path, archive: &[u8], release: &Release) -> Result<(), ()> {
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
    mod tests {
        use super::*;

        const NEW: &str = "2.0.0-beta.1";

        fn app(folder: &Path, name: &str, identifier: &str, version: &str) -> PathBuf {
            let bundle = folder.join(name);
            fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            fs::write(
                bundle.join("Contents/Info.plist"),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
                ),
            )
            .unwrap();
            fs::write(bundle.join("Contents/MacOS/app"), version).unwrap();
            bundle
        }

        fn archive(bundle: &Path) -> Vec<u8> {
            let gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
            let mut tar = tar::Builder::new(gz);
            tar.append_dir_all(bundle.file_name().unwrap(), bundle)
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap()
        }

        fn release() -> Release {
            Release {
                version: NEW.parse().unwrap(),
                url: String::new(),
                signature: String::new(),
            }
        }

        /// What is in the folder afterwards, and what the application runs.
        fn installed(identifier: &str, version: &str) -> (Result<(), ()>, Vec<String>, String) {
            let (home, away) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let old = app(home.path(), "Mine.app", "invalid.example.app", "1.0.0");
            let new = app(away.path(), "Koushi.app", identifier, version);
            let result = install(&old, &archive(&new), &release());
            let names = fs::read_dir(home.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            let runs = fs::read_to_string(old.join("Contents/MacOS/app")).unwrap();
            (result, names, runs)
        }

        #[test]
        fn the_new_application_takes_the_place_and_name_of_the_old_one() {
            assert_eq!(
                installed("invalid.example.app", NEW),
                (Ok(()), vec!["Mine.app".into()], NEW.into())
            );
        }

        #[test]
        fn another_application_or_version_changes_nothing() {
            for (identifier, version) in [
                ("invalid.example.other", NEW),
                ("invalid.example.app", "0.9.0"),
            ] {
                assert_eq!(
                    installed(identifier, version),
                    (Err(()), vec!["Mine.app".into()], "1.0.0".into())
                );
            }
        }

        #[test]
        fn a_broken_archive_changes_nothing() {
            let home = tempfile::tempdir().unwrap();
            let old = app(home.path(), "Mine.app", "invalid.example.app", "1.0.0");
            assert_eq!(install(&old, b"not an archive", &release()), Err(()));
            assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
            assert!(old.join("Contents/MacOS/app").exists());
        }

        #[test]
        fn only_a_bundle_can_be_replaced() {
            let bundle = |path: &str| bundle_of(Path::new(path));
            assert_eq!(
                bundle("/Applications/Koushi.app/Contents/MacOS/koushi"),
                Some("/Applications/Koushi.app".into())
            );
            assert_eq!(bundle("/work/target/release/koushi"), None);
        }
    }
}

#[cfg(test)]
mod tests;
