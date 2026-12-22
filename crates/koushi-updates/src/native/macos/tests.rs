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
