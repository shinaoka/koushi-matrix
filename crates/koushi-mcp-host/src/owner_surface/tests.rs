//! Unit checks for the owner surface's pieces. The surface as a whole is proved
//! at the bridge level (`tests/bridge/owner_surface.rs`).

use std::path::Path;

use super::audit::{Audit, Caller, Line, MUTATIONS_FILE, Outcome, READS_FILE};
use super::{OwnerSurfaceError, check_socket_path, serve, store};

fn line(method: &str, outcome: Outcome, mutation: bool) -> Line {
    Line {
        caller: Caller::owner(),
        method: method.to_owned(),
        outcome,
        reason: "ok",
        mutation,
    }
}

fn count(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

#[test]
fn a_path_over_the_sun_path_limit_is_refused_naming_the_limit() {
    let short = Path::new("/tmp/o");
    assert_eq!(check_socket_path(short, 104), Ok(()));
    // The staging path beside the socket is longer than the socket itself.
    let long = Path::new("/tmp").join("d".repeat(90));
    assert_eq!(
        check_socket_path(&long, 104),
        Err(OwnerSurfaceError::SocketPathTooLong { limit: 104 })
    );
}

#[test]
fn only_the_apps_uid_and_the_owners_listed_uids_may_connect() {
    assert!(serve::peer_allowed(501, &[501, 1000]));
    assert!(serve::peer_allowed(1000, &[501, 1000]));
    assert!(!serve::peer_allowed(0, &[501, 1000]));
}

#[test]
fn reads_cannot_rotate_a_granted_mutation_out_of_the_audit() {
    let dir = tempfile::tempdir().expect("dir");
    let audit = Audit::with_limits(dir.path(), 400, 1024 * 1024);
    audit
        .record(&line("profile/create", Outcome::Granted, true))
        .expect("mutation");
    for _ in 0..500 {
        audit
            .record(&line("status", Outcome::Granted, false))
            .expect("read");
    }
    assert_eq!(count(&dir.path().join(MUTATIONS_FILE)), 1);
    assert!(count(&dir.path().join(READS_FILE)) < 500, "reads rotate");
    // A refused mutation is a refusal: it cannot displace a granted one either.
    audit
        .record(&line("profile/create", Outcome::Refused, true))
        .expect("refusal");
    assert_eq!(count(&dir.path().join(MUTATIONS_FILE)), 1);
}

#[test]
fn the_secret_is_stored_as_a_verifier_and_the_file_is_written_once() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let id = store::ensure_credential(dir.path()).expect("credential");
    let secret = std::fs::read_to_string(store::secret_path(dir.path())).expect("secret");
    let secret = secret.trim();
    let row = std::fs::read_to_string(dir.path().join("delegate.json")).expect("row");
    assert!(
        !row.contains(secret),
        "the row holds a digest, not the secret"
    );
    let mode = std::fs::metadata(store::secret_path(dir.path()))
        .expect("meta")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        store::authenticate(dir.path(), &id, secret),
        Some(id.clone())
    );
    assert_eq!(store::authenticate(dir.path(), &id, "nope"), None);
    assert_eq!(store::authenticate(dir.path(), "dlg_x", secret), None);
    // Ensuring again keeps the credential and does not rewrite the secret.
    assert_eq!(store::ensure_credential(dir.path()).expect("again"), id);
    assert_eq!(
        std::fs::read_to_string(store::secret_path(dir.path()))
            .expect("secret")
            .trim(),
        secret
    );
}

#[test]
fn only_a_delegate_row_is_listed() {
    // A row carrying `created_by: delegate` is the only kind `profile/list`
    // names; the surface has no request that writes one yet.
    let dir = tempfile::tempdir().expect("dir");
    let mcp = dir.path().join("mcp");
    std::fs::create_dir_all(&mcp).expect("mcp");
    let row = |id: &str, by: Option<&str>| {
        let mut row = serde_json::json!({
            "profile_id": id, "label": id, "account_id": "account:@a:x",
            "grants": {"read": true}, "secret_verifier": "00".repeat(32), "created_at_ms": 1,
        });
        if let Some(by) = by {
            row["created_by"] = by.into();
        }
        row
    };
    let rows = serde_json::json!({"schema": 1, "profiles": [
        row("prof_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None),
        row("prof_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", Some("owner")),
        row("prof_cccccccccccccccccccccccccccccccc", Some("delegate")),
    ]});
    std::fs::write(mcp.join("profiles.json"), rows.to_string()).expect("write");
    let ops = super::ops::Ops {
        data_dir: dir.path().to_owned(),
        accounts: std::sync::Arc::new(NoAccounts),
    };
    let listed = ops.profile_list().expect("list");
    let ids: Vec<_> = listed["profiles"]
        .as_array()
        .expect("array")
        .iter()
        .map(|p| p["profile_id"].clone())
        .collect();
    assert_eq!(
        ids,
        [serde_json::json!("prof_cccccccccccccccccccccccccccccccc")]
    );
}

struct NoAccounts;

impl crate::BridgeAccounts for NoAccounts {
    fn accounts(&self) -> Vec<crate::BridgeAccount> {
        Vec::new()
    }
}
