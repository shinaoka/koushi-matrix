//! Staging-file cleanup. The files here are empty and only named like a staging
//! file; no key material is involved.

use super::{ElementImport, STAGING_PREFIX, sweep_staging_files};

#[test]
fn only_staging_files_are_swept() {
    let root = tempfile::tempdir().expect("tempdir");
    let staging = root.path().join("koushi-migrated-keys-abc.json");
    let unrelated = root.path().join("someone-elses-secret.json");
    std::fs::write(&staging, b"{}").expect("staging file");
    std::fs::write(&unrelated, b"{}").expect("unrelated file");

    sweep_staging_files(root.path(), STAGING_PREFIX, |_| true);

    assert!(!staging.exists(), "the staging file must be gone");
    assert!(unrelated.exists(), "an unrelated temp file must survive");
}

#[test]
fn a_starting_client_leaves_the_other_clients_file() {
    let root = tempfile::tempdir().expect("tempdir");
    let (desktop, offered) = (
        ElementImport::OptIn.staging_prefix(),
        ElementImport::Offered.staging_prefix(),
    );
    let ours = root.path().join(format!("{desktop}abc.json"));
    let theirs = root.path().join(format!("{offered}abc.json"));
    std::fs::write(&ours, b"{}").expect("staging file");
    std::fs::write(&theirs, b"{}").expect("staging file");

    sweep_staging_files(root.path(), desktop, |_| true);
    assert!(!ours.exists() && theirs.exists());

    // The sweep by age covers both.
    sweep_staging_files(root.path(), STAGING_PREFIX, |_| true);
    assert!(!theirs.exists());
}
