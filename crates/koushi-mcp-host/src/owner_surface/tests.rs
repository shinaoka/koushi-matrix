//! Unit checks for the owner surface's pieces. The surface as a whole is proved
//! at the bridge level (`tests/bridge/owner_surface.rs`).

use std::path::Path;

use super::audit::{Audit, Caller, Line, MUTATIONS_FILE, Outcome, READS_FILE};
use super::{OwnerSurfaceError, check_socket_path, serve, store};

fn line(method: &str, outcome: Outcome, mutation: bool) -> Line {
    Line::new(Caller::owner(), method, outcome, "ok", mutation)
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
        broker: crate::consent::ConsentBroker::new(
            dir.path().to_owned(),
            crate::consent::ConsentMode::FailClosed,
        ),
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

#[test]
fn an_intent_without_an_outcome_is_described_once_and_never_hidden() {
    let dir = tempfile::tempdir().expect("dir");
    let audit = Audit::new(dir.path());
    let tied = |method: &str, op: &str, outcome: Outcome| {
        let mut entry = line(method, outcome, true);
        entry.op = Some(op.to_owned());
        audit.record(&entry).expect("record");
    };
    // One mutation finished; one stopped between its effect and its line.
    tied("profile/create", "aa", Outcome::Intent);
    tied("profile/create", "aa", Outcome::Granted);
    tied("profile/set_senders", "bb", Outcome::Intent);

    assert_eq!(audit.describe_unfinished(), ["profile/set_senders"]);
    let text = std::fs::read_to_string(dir.path().join(MUTATIONS_FILE)).expect("file");
    let last: serde_json::Value =
        serde_json::from_str(text.lines().last().expect("a line")).expect("json");
    assert_eq!(last["outcome"], "unfinished");
    assert_eq!(last["reason"], "intent_without_outcome");
    assert_eq!(last["op"], "bb");
    // Described once: the next sweep finds nothing open.
    assert!(audit.describe_unfinished().is_empty());
}

#[test]
fn rotation_keeps_the_previous_secret_for_sixty_seconds_then_expires_it() {
    let dir = tempfile::tempdir().expect("dir");
    let first = store::ensure_credential(dir.path()).expect("credential");
    let old_secret = std::fs::read_to_string(store::secret_path(dir.path()))
        .expect("secret")
        .trim()
        .to_owned();
    let t0 = 1_000_000;
    let (old, new) =
        store::rotate_credential_at(dir.path(), t0, store::ROTATION_OVERLAP_MS).expect("rotate");
    assert_eq!(old.as_deref(), Some(first.as_str()));
    assert_ne!(new, first);
    let new_secret = std::fs::read_to_string(store::secret_path(dir.path()))
        .expect("secret")
        .trim()
        .to_owned();
    assert_ne!(new_secret, old_secret);
    assert_eq!(store::current_id(dir.path()), Some(new.clone()));

    // Inside the 60 s overlap window (inclusive up to t0 + 59_999 ms): both credentials work.
    assert_eq!(
        store::authenticate_at(dir.path(), &first, &old_secret, t0 + 59_999),
        Some(first.clone())
    );
    assert!(store::is_credential_valid_at(
        dir.path(),
        &first,
        t0 + 59_999
    ));
    assert_eq!(
        store::authenticate_at(dir.path(), &new, &new_secret, t0 + 59_999),
        Some(new.clone())
    );
    assert!(!store::prune_expired_previous(dir.path(), t0 + 59_999).expect("prune"));

    // At t0 + 60_000 ms the previous credential expires while the new one stays valid.
    assert_eq!(
        store::authenticate_at(dir.path(), &first, &old_secret, t0 + 60_000),
        None
    );
    assert!(!store::is_credential_valid_at(
        dir.path(),
        &first,
        t0 + 60_000
    ));
    assert_eq!(
        store::authenticate_at(dir.path(), &new, &new_secret, t0 + 60_000),
        Some(new.clone())
    );
    assert!(store::prune_expired_previous(dir.path(), t0 + 60_000).expect("prune"));
}

#[test]
fn rate_limiter_keys_budget_per_credential_and_coalesces_refusals() {
    use std::time::{Duration, Instant};

    let limiter = serve::RateLimiter::new();
    let t0 = Instant::now();
    for _ in 0..60 {
        assert_eq!(
            limiter.check("dlg_a", t0).outcome,
            serve::RateOutcome::Admitted {
                coalesced_refusals: 0
            }
        );
    }
    // 61st and 62nd on the same credential are refused; only the first is audited immediately.
    assert_eq!(
        limiter.check("dlg_a", t0).outcome,
        serve::RateOutcome::Refused { audit_now: true }
    );
    assert_eq!(
        limiter.check("dlg_a", t0).outcome,
        serve::RateOutcome::Refused { audit_now: false }
    );
    // A distinct credential has its own budget.
    assert_eq!(
        limiter.check("dlg_b", t0).outcome,
        serve::RateOutcome::Admitted {
            coalesced_refusals: 0
        }
    );
    // Once the 60 s window expires, dlg_a is admitted again and reports the coalesced run.
    assert_eq!(
        limiter.check("dlg_a", t0 + Duration::from_secs(60)).outcome,
        serve::RateOutcome::Admitted {
            coalesced_refusals: 2
        }
    );
}

#[test]
fn rate_limiter_reclaims_expired_refusal_buckets_and_shares_budget_across_rotation() {
    use std::time::{Duration, Instant};

    let limiter = serve::RateLimiter::new();
    let t0 = Instant::now();
    // Fill dlg_old and accumulate a 3-request refusal run, then stop using it.
    for _ in 0..60 {
        assert_eq!(
            limiter.check("dlg_old", t0).outcome,
            serve::RateOutcome::Admitted {
                coalesced_refusals: 0
            }
        );
    }
    for _ in 0..3 {
        assert!(matches!(
            limiter.check("dlg_old", t0).outcome,
            serve::RateOutcome::Refused { .. }
        ));
    }
    // Once its stamps expire, a check on another credential reclaims dlg_old and
    // returns its coalesced refusal summary for auditing.
    let after = limiter.check("dlg_other", t0 + Duration::from_secs(60));
    assert_eq!(
        after.outcome,
        serve::RateOutcome::Admitted {
            coalesced_refusals: 0
        }
    );
    assert_eq!(after.retired, vec![("dlg_old".to_owned(), 3)]);
    assert_eq!(limiter.bucket_count(), 1);
    let next = limiter.check("dlg_other", t0 + Duration::from_secs(61));
    assert!(next.retired.is_empty());

    // Rotation inside an active window carries the budget to the new credential id.
    let t1 = t0 + Duration::from_secs(120);
    for _ in 0..40 {
        assert_eq!(
            limiter.check("dlg_cur", t1).outcome,
            serve::RateOutcome::Admitted {
                coalesced_refusals: 0
            }
        );
    }
    assert_eq!(limiter.on_rotate("dlg_cur", "dlg_next", t1), None);
    for _ in 0..20 {
        assert_eq!(
            limiter.check("dlg_next", t1).outcome,
            serve::RateOutcome::Admitted {
                coalesced_refusals: 0
            }
        );
    }
    assert_eq!(
        limiter.check("dlg_next", t1).outcome,
        serve::RateOutcome::Refused { audit_now: true }
    );
    assert_eq!(
        limiter.check("dlg_next", t1).outcome,
        serve::RateOutcome::Refused { audit_now: false }
    );
    // Rotation after expiry drops the old bucket and returns its coalesced refusal summary.
    assert_eq!(
        limiter.on_rotate("dlg_next", "dlg_after", t1 + Duration::from_secs(60)),
        Some(("dlg_next".to_owned(), 2))
    );
}

#[test]
fn rotation_writes_verifier_before_secret_and_rolls_back_on_secret_write_failure() {
    let dir = tempfile::tempdir().expect("dir");
    let first = store::ensure_credential(dir.path()).expect("credential");
    let old_secret = std::fs::read_to_string(store::secret_path(dir.path()))
        .expect("secret")
        .trim()
        .to_owned();

    // Block replacing `delegate.secret` by placing a directory at its path so
    // `write_private` fails after `delegate.json` has already been written.
    std::fs::remove_file(store::secret_path(dir.path())).expect("remove secret");
    std::fs::create_dir(store::secret_path(dir.path())).expect("block secret path");

    let err = store::rotate_credential_at(dir.path(), 1_000_000, store::ROTATION_OVERLAP_MS);
    assert!(
        err.is_err(),
        "rotation must fail when secret cannot be written"
    );
    // `delegate.json` was rolled back so the previous credential stays intact.
    assert_eq!(store::current_id(dir.path()), Some(first.clone()));
    assert_eq!(
        store::authenticate_at(dir.path(), &first, &old_secret, 1_000_000),
        Some(first)
    );
}

#[test]
fn canonical_label_is_idempotent_across_control_zero_width_and_long_inputs() {
    let long = format!("\u{200B}   {}\u{7}", "a".repeat(95));
    let exact_80 = "a".repeat(85);
    let edge_ctrl_end = format!("{}\u{7}", "a".repeat(79));
    let edge_ctrl_mid = format!("{}\u{7}b", "a".repeat(79));
    for raw in [
        "job-tomb",
        "job\u{7}",
        "\u{200B} job",
        "\u{7}\u{200B}  job \u{7}\u{200B}",
        "  job\t\n ",
        "   \u{200B}\u{7}   ",
        &long,
        &exact_80,
        &edge_ctrl_end,
        &edge_ctrl_mid,
    ] {
        let once = crate::profiles::canonical_label(raw);
        let twice = crate::profiles::canonical_label(&once);
        assert_eq!(
            once, twice,
            "canonical_label must be idempotent for {raw:?}"
        );
        assert_eq!(
            once,
            once.trim(),
            "no leading/trailing whitespace for {raw:?}"
        );
    }
    assert_eq!(crate::profiles::canonical_label("job\u{7}"), "job");
    assert_eq!(crate::profiles::canonical_label("\u{200B} job"), "job");
    assert_eq!(crate::profiles::canonical_label("\u{7}\u{200B}  "), "");
}

#[test]
fn profile_list_caps_tombstones_and_reports_truncation() {
    let dir = tempfile::tempdir().expect("dir");
    let owner_dir = dir.path().join("mcp").join("owner");
    store::ensure_private_dir(&owner_dir).expect("owner dir");
    let mut scope = store::Scope {
        enabled: true,
        owner_dir,
        ..store::Scope::default()
    };
    let total = super::ops::MAX_TOMBSTONES_LIST + 6;
    for i in 0..total {
        let label = format!("job-{i:03}");
        scope.tombstones.insert(
            label.clone(),
            store::RevocationTombstone {
                label,
                slot_account: "account:@a:x".to_owned(),
                profile_id: format!("prof_{i:032x}"),
                revoked_by: "delegate".to_owned(),
                revoked_at_ms: 1_000 + i as u64,
            },
        );
    }
    store::write_scope(dir.path(), &scope).expect("write scope");
    let ops = super::ops::Ops {
        data_dir: dir.path().to_owned(),
        accounts: std::sync::Arc::new(NoAccounts),
        broker: crate::consent::ConsentBroker::new(
            dir.path().to_owned(),
            crate::consent::ConsentMode::FailClosed,
        ),
    };
    let listed = ops.profile_list().expect("list");
    let tombstones = listed["tombstones"].as_array().expect("tombstones array");
    assert_eq!(tombstones.len(), super::ops::MAX_TOMBSTONES_LIST);
    assert_eq!(listed["tombstones_total"], total);
    assert_eq!(listed["tombstones_truncated"], true);
    // Most recently revoked tombstone is listed first.
    assert_eq!(tombstones[0]["label"], format!("job-{:03}", total - 1));
}

// ---- Stage 4: the view and the owner-only actions the settings page offers ----

mod page {
    use std::sync::Arc;

    use super::NoAccounts;
    use crate::consent::{ConsentBroker, ConsentMode, ProfileId};
    use crate::owner_surface::{OwnerSurfaceConfig, OwnerSurfaceError, store};
    use crate::owner_view::SurfaceState;
    use crate::{ProfileGrants, profiles};

    fn rows(grants: serde_json::Value, ids: &[(&str, &str, &str)]) -> String {
        let profiles: Vec<_> = ids
            .iter()
            .map(|(id, account, created_by)| {
                let mut row = serde_json::json!({
                    "profile_id": id, "label": format!("job {id}"), "account_id": account,
                    "grants": grants, "secret_verifier": "00".repeat(32), "created_at_ms": 1,
                    "created_by": created_by,
                });
                if *created_by == "delegate" {
                    row["delegate_template"] = "worker".into();
                }
                row
            })
            .collect();
        serde_json::json!({"schema": 1, "profiles": profiles}).to_string()
    }

    const A: &str = "prof_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "prof_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "prof_cccccccccccccccccccccccccccccccc";

    struct Fixture {
        broker: Arc<ConsentBroker>,
        data: tempfile::TempDir,
        _owner: tempfile::TempDir,
    }

    async fn enabled(worker_send: bool) -> Fixture {
        let data = tempfile::tempdir().expect("data");
        let owner = tempfile::Builder::new()
            .prefix("o")
            .tempdir_in("/tmp")
            .expect("owner dir");
        std::fs::create_dir_all(data.path().join("mcp")).expect("mcp");
        std::fs::write(
            data.path().join("mcp/profiles.json"),
            rows(
                serde_json::json!({"read": true}),
                &[
                    (A, "account:@a:x", "owner"),
                    (B, "account:@b:x", "delegate"),
                    (C, "account:@c:x", "delegate"),
                ],
            ),
        )
        .expect("profiles");
        let broker = ConsentBroker::new(data.path().to_owned(), ConsentMode::FailClosed);
        let mut templates = store::default_templates();
        templates.insert(
            "worker".to_owned(),
            ProfileGrants {
                read: true,
                send: worker_send,
                ..ProfileGrants::default()
            },
        );
        broker
            .enable_owner_surface(OwnerSurfaceConfig {
                owner_dir: Some(owner.path().to_owned()),
                templates,
                ..OwnerSurfaceConfig::default()
            })
            .await
            .expect("enable");
        Fixture {
            broker,
            data,
            _owner: owner,
        }
    }

    #[tokio::test]
    async fn the_view_carries_neither_the_secret_nor_a_request_parameter() {
        let f = enabled(false).await;
        let secret = f.broker.read_owner_secret().await.expect("secret once");
        let view = f.broker.owner_surface_view(&NoAccounts).await;
        let json = serde_json::to_string(&view).expect("json");
        assert!(!json.contains(&secret), "the view never holds the secret");
        assert_eq!(view.state, SurfaceState::On);
        assert_eq!(view.dispatcher_profiles, 2);
        assert!(view.credential_id.is_some() && view.secret_path.is_some());
        // The enable is one row (its intent is folded into the outcome), by the owner.
        let enable: Vec<_> = view
            .audit
            .rows
            .iter()
            .filter(|row| row.method == "owner/enable")
            .collect();
        assert_eq!(enable.len(), 1);
        assert_eq!(enable[0].outcome, "granted");
        assert_eq!(enable[0].caller, "owner");
    }

    #[tokio::test]
    async fn the_template_preview_names_the_diff_and_apply_needs_that_exact_preview() {
        let f = enabled(true).await;
        let preview = f.broker.preview_owner_template().await.expect("preview");
        // Both dispatcher rows are read-only; the worker template adds send.
        assert_eq!(preview.changes.len(), 2);
        assert!(
            preview
                .changes
                .iter()
                .all(|c| c.gained == ["send"] && c.lost.is_empty())
        );
        assert!(preview.changes.iter().all(|c| c.template == "worker"));
        // The owner's own row is never touched.
        assert!(preview.changes.iter().all(|c| c.profile_id != A));

        // What was shown is not what is there now: nothing is written.
        assert_eq!(
            f.broker.apply_owner_template("stale").await,
            Err(OwnerSurfaceError::Stale)
        );
        let granted = |id: &str| {
            profiles::lookup(f.data.path(), &ProfileId::parse(id).expect("id"))
                .expect("row")
                .grants
                .send
        };
        assert!(!granted(B));

        assert_eq!(
            f.broker.apply_owner_template(&preview.fingerprint).await,
            Ok(2)
        );
        assert!(granted(B) && granted(C) && !granted(A));
        let again = f.broker.preview_owner_template().await.expect("preview");
        assert!(again.changes.is_empty());
        assert_eq!(again.unchanged, 2);
    }

    #[tokio::test]
    async fn revoke_all_removes_only_dispatcher_profiles_and_holds_every_slot() {
        let f = enabled(false).await;
        assert_eq!(f.broker.revoke_all_dispatcher_profiles().await, Ok(2));
        let view = f.broker.owner_surface_view(&NoAccounts).await;
        assert_eq!(view.dispatcher_profiles, 0);
        assert_eq!(view.held_slots, ["account:@b:x", "account:@c:x"]);
        assert!(profiles::lookup(f.data.path(), &ProfileId::parse(A).expect("id")).is_some());
        // A hold is lifted only by the owner's release.
        assert_eq!(f.broker.release_owner_slot("account:@b:x").await, Ok(true));
        let view = f.broker.owner_surface_view(&NoAccounts).await;
        assert_eq!(view.held_slots, ["account:@c:x"]);
    }

    #[tokio::test]
    async fn removing_the_credential_switches_off_and_deletes_the_secret_but_not_the_profiles() {
        let f = enabled(false).await;
        let before = f.broker.owner_credential_id().await.expect("credential");
        f.broker.remove_owner_credential().await.expect("remove");
        assert_eq!(f.broker.owner_credential_id().await, None);
        assert_eq!(f.broker.read_owner_secret().await, None);
        let view = f.broker.owner_surface_view(&NoAccounts).await;
        assert_eq!(view.state, SurfaceState::Disabled);
        assert!(view.secret_path.is_none() && view.credential_id.is_none());
        assert_eq!(
            view.dispatcher_profiles, 2,
            "profiles already created are not revoked"
        );
        // Enabling again makes a new credential, not the old one.
        f.broker
            .enable_owner_surface(f.broker.owner_surface_config().await.expect("config"))
            .await
            .expect("enable");
        assert_ne!(
            f.broker.owner_credential_id().await.expect("credential"),
            before
        );
    }
}
