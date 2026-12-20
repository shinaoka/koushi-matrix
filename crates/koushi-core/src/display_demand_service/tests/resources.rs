use super::*;
use crate::display_demand_service::DisplayPublication;

const AVATAR: &str = "mxc://example.invalid/avatar";

fn avatar(row: &str, attachment: u64) -> wire::DemandEntry {
    let mut entry = quote_entry(row, attachment, &format!("avatar:{AVATAR}"));
    entry.purpose = wire::DisplayPurpose::Avatar;
    entry.slot.slot = "avatar".into();
    entry.source_revision = 0;
    entry
}

fn avatar_harness() -> Harness {
    let mut harness = Harness::new();
    let rows = ["$a", "$b"].map(|id| {
        let mut row = item(id, None);
        row.sender_avatar = Some(koushi_state::AvatarImage {
            mxc_uri: AVATAR.into(),
            thumbnail: Default::default(),
        });
        row
    });
    harness
        .core
        .observe_event(&initial(&harness.key, 1, rows.into()));
    harness
}

#[test]
fn two_panes_share_one_avatar_until_the_last_consumer_leaves() {
    let mut h = avatar_harness();
    let a = h.open(1, T0);
    let b = h.open(2, T0);
    let (ack, start) = h.replace(a, 1, vec![avatar("$a", 1)], T0);
    assert!(ack.unwrap().refused.is_empty());
    assert_eq!(h.core.ledger().counts().active_tasks, 1);
    let (_, joined) = h.replace(b, 1, vec![avatar("$b", 2)], T0);
    assert!(joined.is_empty());
    assert_eq!(h.core.ledger().counts().live_grants, 2);
    assert!(h.core.close(a).1.is_empty());
    assert_eq!(h.core.ledger().counts().active_tasks, 1);
    assert!(!h.core.close(b).1.is_empty());
    assert_eq!(h.core.ledger().counts().live_grants, 0);
    assert_eq!(h.core.ledger().counts().retiring_tasks, 1);
    drop(start);
    h.settle_reports();
    assert_eq!(h.core.ledger().counts().retiring_tasks, 0);
}

#[test]
fn quoting_a_photo_does_not_authorize_downloading_it_as_an_inline_file() {
    let mut h = Harness::new();
    let view = h.open(1, T0);
    let mut forged = quote_entry("$reply1", 1, "$img");
    forged.purpose = wire::DisplayPurpose::InlineMedia;
    forged.slot.slot = "inline".into();
    let (ack, _) = h.replace(view, 1, vec![forged], T0);
    assert_eq!(ack.unwrap().refused.len(), 1);
    assert_eq!(h.core.ledger().counts().live_grants, 0);
}

fn publish(commands: Vec<DisplayExecutorCommand>) -> std::sync::Weak<()> {
    let lease = std::sync::Arc::new(());
    let weak = std::sync::Arc::downgrade(&lease);
    let ticket = commands
        .into_iter()
        .find_map(|c| match c {
            DisplayExecutorCommand::Fetch { ticket, .. } => Some(ticket),
            _ => None,
        })
        .unwrap();
    ticket.publish(
        DisplayPublication {
            state: koushi_state::TimelineMediaDownloadState::Ready {
                source_ref: "synthetic".into(),
                width: None,
                height: None,
                mime_type: None,
            },
            _hold: Box::new(lease),
        },
        128,
        42,
    );
    weak
}

#[test]
fn ready_lease_drops_on_last_close_and_old_result_cannot_replace_new_one() {
    let mut h = avatar_harness();
    let a = h.open(1, T0);
    let b = h.open(2, T0);
    let old = h.replace(a, 1, vec![avatar("$a", 1)], T0).1;
    h.replace(a, 2, vec![], T0).0.unwrap();
    let new = h.replace(a, 3, vec![avatar("$a", 2)], T0).1;
    h.replace(b, 1, vec![avatar("$b", 3)], T0).0.unwrap();
    let current = publish(new);
    let stale = publish(old);
    let commands = h.settle_reports();
    assert!(commands.iter().any(
        |c| matches!(c, DisplayExecutorCommand::ReplaceMedia {entries,..} if entries.len()==1)
    ));
    assert!(stale.upgrade().is_none());
    h.core.close(a);
    assert!(current.upgrade().is_some());
    let (_, commands) = h.core.close(b);
    assert!(commands.iter().any(
        |c| matches!(c, DisplayExecutorCommand::ReplaceMedia {entries,..} if entries.is_empty())
    ));
    assert!(current.upgrade().is_none());
}

#[test]
fn a_lagged_projection_withdraws_ready_images() {
    let mut h = avatar_harness();
    let view = h.open(1, T0);
    let lease = publish(h.replace(view, 1, vec![avatar("$a", 1)], T0).1);
    h.settle_reports();
    assert!(lease.upgrade().is_some());
    h.core.event_stream_lagged();
    assert!(lease.upgrade().is_none());
}

#[test]
fn media_receipts_and_links_are_owned_by_the_view_and_expire_together() {
    use koushi_protocol::event::{
        LinkPreview, LinkPreviewState, TimelineMedia, TimelineMediaKind, TimelineMediaSource,
    };
    let mut h = Harness::new();
    let mut state = koushi_state::AppState::default();
    state
        .live_signals
        .rooms
        .entry(h.key.room_id().to_owned())
        .or_default()
        .receipts_by_event
        .insert(
            "$image".into(),
            koushi_state::LiveEventReceiptSummary {
                total_count: 1,
                overflow_count: 0,
                readers: vec![koushi_state::LiveReadReceipt {
                    user_id: "@reader:example.invalid".into(),
                    original_display_label: String::new(),
                    display_name: None,
                    timestamp_ms: None,
                    avatar: Some(koushi_state::AvatarImage {
                        mxc_uri: AVATAR.into(),
                        thumbnail: Default::default(),
                    }),
                }],
            },
        );
    let (_tx, rx) =
        tokio::sync::watch::channel(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 1,
            state,
        });
    h.core.mirror.snapshots = Some(rx);
    let revision = crate::display_demand::display_source_revision(AVATAR);
    let rows = [
        ("$image", TimelineMediaKind::Image),
        ("$file", TimelineMediaKind::File),
    ]
    .map(|(id, kind)| {
        let mut row = item(id, None);
        row.media = Some(TimelineMedia {
            kind,
            source_revision: revision,
            filename: "fixture".into(),
            source: TimelineMediaSource {
                mxc_uri: AVATAR.into(),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: None,
            size: Some(128),
            width: None,
            height: None,
            thumbnail: None,
            document_version: None,
        });
        row.link_previews = Some(vec![LinkPreview {
            url: "https://example.invalid".into(),
            title: None,
            description: None,
            image: Some(crate::link_preview::link_preview_image_from_mxc(
                AVATAR.into(),
            )),
            state: LinkPreviewState::Ready,
        }]);
        row
    });
    h.core.observe_event(&initial(&h.key, 1, rows.into()));
    let view = h.open(1, T0);
    use wire::DisplayPurpose::*;
    let mut entries = Vec::new();
    for (row, slot, purpose, id, rev) in [
        ("$image", "inline", InlineMedia, "$image".into(), revision),
        (
            "$image",
            "composer",
            QuoteThumbnail,
            "$image".into(),
            revision,
        ),
        ("$file", "file", FilePreview, "$file".into(), revision),
        (
            "$image",
            "receipt:0",
            ReceiptImage,
            format!("avatar:{AVATAR}"),
            0,
        ),
        ("$image", "link:0", LinkPreview, format!("link:{AVATAR}"), 0),
    ] {
        let mut entry = quote_entry(row, entries.len() as u64 + 1, &id);
        entry.slot.slot = slot.into();
        entry.purpose = purpose;
        entry.source_revision = rev;
        entries.push(entry);
    }
    let (ack, commands) = h.replace(view, 1, entries, T0);
    assert!(ack.unwrap().refused.is_empty());
    assert_eq!(h.core.ledger().counts().live_grants, 5);
    h.core.expire(T0 + TIMELINE_DEMAND_VIEW_EXPIRY);
    drop(commands);
    h.settle_reports();
    assert_eq!(h.core.ledger().counts().live_grants, 0);
    assert_eq!(h.core.ledger().counts().retiring_tasks, 0);
}

/// Investigation row "Actual reader ownership" (#2605): an explicit open in
/// the service settles its `StartOriginal` authorization immediately. The
/// ledger never waits for a pending acquisition here; the desktop viewer/save
/// path separately issues the download command and takes its own file hold.
#[test]
fn repro_2605_start_original_settles_authorization_immediately() {
    let mut h = Harness::new();
    let (outcome, commands) = h.core.open_handle(wire::OpenMediaHandle {
        origin: wire::MediaHandleOrigin::Explicit,
        source_event_id: "$img".into(),
        source_revision: REV,
    });
    assert!(matches!(
        outcome,
        wire::OpenMediaHandleOutcome::Handle { .. }
    ));
    assert!(
        commands.is_empty(),
        "current behavior: no pending original work is dispatched"
    );
    assert_eq!(h.core.ledger().counts().handles, 1);
    assert_eq!(
        h.core.ledger().counts().active_tasks,
        0,
        "authorization was settled at once, not held pending"
    );
}

/// Investigation row "Compatibility" (#2605): `revalidate_display` excludes
/// quote-rendition grants (`grant.work.rendition.is_quote()`), so a projection
/// change that makes a quote grant's source non-Valid still leaves the grant
/// installed; quote revalidation is left to the #2567 quote
/// recovery/revalidation boundary. The control is an avatar grant in the same
/// view whose row changes in the same diff batch and which the same pass
/// revokes. (A lagged/degraded mirror is not a usable trigger: the validator
/// deliberately keeps quotes Valid while degraded.)
#[test]
fn repro_2605_quote_grant_skips_generic_display_revalidation() {
    let mut h = Harness::new();
    let mut rows = projection();
    let with_avatar = |id: &str| {
        let mut row = item(id, None);
        row.sender_avatar = Some(koushi_state::AvatarImage {
            mxc_uri: AVATAR.into(),
            thumbnail: Default::default(),
        });
        row
    };
    rows.push(with_avatar("$a"));
    h.core.observe_event(&initial(&h.key, 1, rows));
    let view = h.open(1, T0);
    let (ack, commands) = h.replace(
        view,
        1,
        vec![quote_entry("$reply1", 1, "$img"), avatar("$a", 2)],
        T0,
    );
    assert!(ack.unwrap().refused.is_empty());
    assert_eq!(h.core.ledger().counts().live_grants, 2);
    drop(commands);

    // One diff batch: `$reply1` now quotes `$img` at a newer revision (its
    // grant's source is Replaced) and `$a` lost its avatar (its grant's source
    // is no longer displayed).
    let edited = TimelineEvent::ItemsUpdated {
        key: h.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(1),
        diffs: vec![
            TimelineDiff::Set {
                index: 1,
                item: item("$reply1", Some(("$img", REV + 1))),
            },
            TimelineDiff::Set {
                index: 4,
                item: item("$a", None),
            },
        ],
    };
    h.core.observe_event(&edited);
    let ledger_view = h.core.ledger_view(view).expect("open view");
    let remaining: Vec<String> = h
        .core
        .ledger()
        .granted(ledger_view)
        .into_iter()
        .map(|(slot, _)| slot.slot)
        .collect();
    assert_eq!(
        remaining,
        vec!["quote".to_owned()],
        "control: the same revalidation pass revokes the avatar grant; current \
         behavior: the Replaced quote grant survives only because quote \
         renditions are excluded"
    );
    assert_eq!(h.core.ledger().counts().live_grants, 1);
}

/// #2605 stage-0 contract: the display-demand caps the frozen table quotes,
/// including the 4 MiB automatic-preview entry rule a provider-GIF purpose
/// must not inherit (provider GIFs keep their 8 MiB cache class).
#[test]
fn repro_2605_display_demand_caps_are_the_frozen_values() {
    use crate::display_demand::{
        DISPLAY_PINNED_BYTES_MAX, DISPLAY_PREVIEW_ENTRY_MAX_BYTES, DISPLAY_TASKS_ACTIVE_MAX,
        DISPLAY_TASKS_UNSETTLED_MAX, TIMELINE_DEMAND_SET_ENTRIES_MAX, TIMELINE_DEMAND_VIEWS_MAX,
    };
    const MIB: u64 = 1024 * 1024;
    assert_eq!(TIMELINE_DEMAND_VIEWS_MAX, 8);
    assert_eq!(TIMELINE_DEMAND_SET_ENTRIES_MAX, 256);
    assert_eq!(DISPLAY_TASKS_ACTIVE_MAX, 6);
    assert_eq!(DISPLAY_TASKS_UNSETTLED_MAX, 16);
    assert_eq!(DISPLAY_PINNED_BYTES_MAX, 256 * MIB);
    assert_eq!(DISPLAY_PREVIEW_ENTRY_MAX_BYTES, 4 * MIB);
    assert!(
        crate::renderable_thumbnail::MAX_GIF_REMOTE_ENTRY_BYTES as u64
            > DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
        "a valid provider GIF can exceed the generic preview entry rule"
    );
}
