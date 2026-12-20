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

// ----- #2605 A1–A3: projection validation and ownership for the new display
// purposes -----------------------------------------------------------------

#[test]
fn a1_projection_validates_provider_gif_emoji_occurrences_and_gallery_membership() {
    use crate::display_demand::{
        AttachmentId, DemandEntry, DemandSourceValidator, DisplayPurpose, SlotKey, SourceValidity,
        SourceVersion, display_source_revision,
    };
    use koushi_protocol::event::{ReactionGroup, TimelineFormattedBody, TimelineRemoteGif};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{
        AppState, GifProviderKind, ReplyQuoteFormattedBody, TimelineMediaGalleryItem,
        TimelineMediaGalleryMedia, TimelineMediaGallerySource, TimelineMediaKind,
    };

    const EMOJI: &str = "mxc://example.invalid/emoji";
    const OTHER: &str = "mxc://example.invalid/other";
    const GIF_URL: &str = "https://media.giphy.com/media/repro/giphy.gif";
    const GALLERY_EVENT: &str = "$gallery";
    const GALLERY_MXC: &str = "mxc://example.invalid/gallery-source";

    let mut h = Harness::new();
    let mut state = AppState::default();
    state.settings.values.gif_picker.enabled = true;
    state.media_gallery.rooms.insert(
        h.key.room_id().to_owned(),
        vec![TimelineMediaGalleryItem {
            event_id: GALLERY_EVENT.to_owned(),
            room_id: h.key.room_id().to_owned(),
            sender: Some("@alice:example.invalid".to_owned()),
            sender_label: None,
            timestamp_ms: 1,
            media: TimelineMediaGalleryMedia {
                kind: TimelineMediaKind::Image,
                filename: "gallery.png".to_owned(),
                source: TimelineMediaGallerySource {
                    mxc_uri: GALLERY_MXC.to_owned(),
                    encrypted: false,
                    encryption_version: None,
                },
                mimetype: Some("image/png".to_owned()),
                size: Some(10),
                width: Some(1),
                height: Some(1),
                thumbnail: None,
            },
        }],
    );
    let (snapshots_tx, snapshots_rx) = tokio::sync::watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });
    h.core.mirror.snapshots = Some(snapshots_rx);

    let emoji_html = format!(
        "<img data-mx-emoticon src=\"{EMOJI}\" alt=\":a:\"> \
         <img data-mx-emoticon src=\"{EMOJI}\" alt=\":a:\"> \
         <img src=\"{OTHER}\" alt=\"not an emoticon\">"
    );
    let mut row = item("$row", Some(("$quoted", REV)));
    row.formatted = Some(TimelineFormattedBody {
        html: emoji_html,
        plain_text: ":a: :a:".to_owned(),
        code_blocks: Vec::new(),
    });
    row.reply_quote.as_mut().expect("quote fixture").formatted = Some(ReplyQuoteFormattedBody {
        html: format!("<img data-mx-emoticon src=\"{EMOJI}\" alt=\":a:\">"),
        plain_text: ":a:".to_owned(),
        code_blocks: Vec::new(),
    });
    row.remote_gifs = vec![TimelineRemoteGif {
        url: GIF_URL.to_owned(),
        provider: GifProviderKind::Giphy,
        standalone: true,
    }];
    row.reactions = vec![
        ReactionGroup {
            key: "👍".to_owned(),
            count: 1,
            reacted_by_me: false,
            my_reaction_event_id: None,
            sender_preview: Vec::new(),
        },
        ReactionGroup {
            key: EMOJI.to_owned(),
            count: 1,
            reacted_by_me: false,
            my_reaction_event_id: None,
            sender_preview: Vec::new(),
        },
    ];
    let row_fixture = row.clone();
    assert!(
        h.core
            .observe_event(&initial(&h.key, 1, vec![row]))
            .is_empty()
    );

    let entry = |slot: &str, event: &str, revision: u64, purpose| DemandEntry {
        slot: SlotKey::new(
            if purpose == DisplayPurpose::GalleryPreview {
                GALLERY_EVENT
            } else {
                "$row"
            },
            slot,
        ),
        attachment: AttachmentId(1),
        source: SourceVersion::new(event, revision),
        purpose,
    };
    let validity = |h: &Harness, entry: &DemandEntry| h.core.mirror.validate_slot(&h.key, entry);

    // Provider GIF: exact allowlisted entry at its occurrence, no raw URL or
    // stale/mismatched occurrence.
    let gif = format!("gif:{GIF_URL}");
    assert_eq!(
        validity(&h, &entry("gif:0", &gif, 0, DisplayPurpose::ProviderGif)),
        SourceValidity::Valid
    );
    assert_eq!(
        validity(&h, &entry("gif:1", &gif, 0, DisplayPurpose::ProviderGif)),
        SourceValidity::Unauthorized
    );
    assert_eq!(
        validity(&h, &entry("gif:0", GIF_URL, 0, DisplayPurpose::ProviderGif)),
        SourceValidity::Unauthorized
    );
    assert_eq!(
        validity(&h, &entry("gif:0", &gif, 1, DisplayPurpose::ProviderGif)),
        SourceValidity::Unauthorized
    );

    // Custom emoji: exact occurrence in body, formatted quote and reaction.
    let emoji = format!("emoji:{EMOJI}");
    let reaction_slot = format!("reaction:{EMOJI}");
    for slot in ["body:0", "body:1", "quote:emoji:0", &reaction_slot] {
        assert_eq!(
            validity(&h, &entry(slot, &emoji, 0, DisplayPurpose::ImagePackEmoji)),
            SourceValidity::Valid,
            "{slot}"
        );
    }
    for (slot, event) in [
        ("body:2", emoji.clone()),
        ("quote:0", emoji.clone()),
        ("body:0", format!("emoji:{OTHER}")),
        ("reaction:1", emoji.clone()),
        (&format!("reaction:{OTHER}"), emoji.clone()),
        ("body:0", EMOJI.to_owned()),
        ("body:0", "emoji:mxc://invalid".to_owned()),
    ] {
        assert_eq!(
            validity(&h, &entry(slot, &event, 0, DisplayPurpose::ImagePackEmoji)),
            SourceValidity::Unauthorized,
            "{slot} {event}"
        );
    }

    // Removing a preceding unrelated reaction keeps the custom-emoji slot
    // and its grant valid: the slot is keyed by the reaction key, not index.
    let mut without_unicode = row_fixture;
    without_unicode
        .reactions
        .retain(|reaction| reaction.key == EMOJI);
    let _ = h.core.observe_event(&TimelineEvent::ItemsUpdated {
        key: h.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(1),
        diffs: vec![TimelineDiff::Set {
            index: 0,
            item: without_unicode,
        }],
    });
    assert_eq!(
        validity(
            &h,
            &entry(&reaction_slot, &emoji, 0, DisplayPurpose::ImagePackEmoji)
        ),
        SourceValidity::Valid
    );

    // Gallery preview: membership from the gallery projection, including an
    // item outside the loaded timeline rows.
    let gallery_revision = display_source_revision(GALLERY_MXC);
    assert_eq!(
        validity(
            &h,
            &entry(
                "gallery",
                GALLERY_EVENT,
                gallery_revision,
                DisplayPurpose::GalleryPreview
            )
        ),
        SourceValidity::Valid
    );
    assert_eq!(
        validity(
            &h,
            &entry(
                "gallery",
                GALLERY_EVENT,
                gallery_revision + 1,
                DisplayPurpose::GalleryPreview
            )
        ),
        SourceValidity::Unauthorized
    );
    let mut mismatched_row = entry(
        "gallery",
        GALLERY_EVENT,
        gallery_revision,
        DisplayPurpose::GalleryPreview,
    );
    mismatched_row.slot.row = "$wrong-row".to_owned();
    assert_eq!(validity(&h, &mismatched_row), SourceValidity::Unauthorized);
    assert_eq!(
        validity(
            &h,
            &entry(
                "gallery",
                "$outside-gallery",
                gallery_revision,
                DisplayPurpose::GalleryPreview
            )
        ),
        SourceValidity::Unauthorized
    );
    // An explicit gallery launch validates against the off-window gallery
    // projection without borrowing the preview as an original.
    let (open, _) = h.core.open_handle(wire::OpenMediaHandle {
        origin: wire::MediaHandleOrigin::Explicit,
        source_event_id: GALLERY_EVENT.to_owned(),
        source_revision: gallery_revision,
    });
    assert!(matches!(
        open,
        wire::OpenMediaHandleOutcome::Handle {
            preview_pinned: false,
            ..
        }
    ));
    if let wire::OpenMediaHandleOutcome::Handle { handle, .. } = open {
        let (closed, _) = h.core.close_handle(handle);
        assert!(closed);
    }

    // Drive the real ledger through the service mirror: all three purposes
    // hold grants, then a policy change, redaction and gallery removal each
    // revoke only what their projection no longer authorizes.
    let view = h.open(1, T0);
    let ledger_view = h.core.ledger_view(view).expect("open view");
    let entries = vec![
        entry("gif:0", &gif, 0, DisplayPurpose::ProviderGif),
        entry("body:0", &emoji, 0, DisplayPurpose::ImagePackEmoji),
        entry(
            "gallery",
            GALLERY_EVENT,
            gallery_revision,
            DisplayPurpose::GalleryPreview,
        ),
    ];
    let ack = {
        let (ledger, mirror) = (&mut h.core.ledger, &h.core.mirror);
        ledger
            .replace_demand(ledger_view, 1, 1, 1, entries, mirror, T0)
            .expect("entries accepted")
    };
    assert!(ack.refused.is_empty());
    assert_eq!(h.core.ledger().counts().live_grants, 3);
    // Start and settle the tasks as cancelled so the grants stay installed
    // without a live writer.
    let commands = h.core.drain();
    drop(commands);
    let _ = h.settle_reports();
    assert_eq!(h.core.ledger().counts().live_grants, 3);

    // Disabling the provider revokes only the provider GIF grant.
    let mut disabled = snapshots_tx.borrow().state.clone();
    disabled.settings.values.gif_picker.enabled = false;
    snapshots_tx.send_replace(VersionedAppStateSnapshot {
        generation: 2,
        state: disabled,
    });
    let _ = h.core.observe_event(&TimelineEvent::ItemsUpdated {
        key: h.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(2),
        diffs: Vec::new(),
    });
    let granted: Vec<String> = h
        .core
        .ledger()
        .granted(ledger_view)
        .into_iter()
        .map(|(slot, _)| slot.slot)
        .collect();
    assert_eq!(granted, vec!["body:0".to_owned(), "gallery".to_owned()]);

    // Redacting the row revokes its emoji grant; the gallery item is a
    // separate surface and stays live.
    let mut redacted = item("$row", Some(("$quoted", REV)));
    redacted.is_redacted = true;
    let _ = h.core.observe_event(&TimelineEvent::ItemsUpdated {
        key: h.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(3),
        diffs: vec![TimelineDiff::Set {
            index: 0,
            item: redacted,
        }],
    });
    let granted: Vec<String> = h
        .core
        .ledger()
        .granted(ledger_view)
        .into_iter()
        .map(|(slot, _)| slot.slot)
        .collect();
    assert_eq!(granted, vec!["gallery".to_owned()]);
    assert_eq!(h.core.ledger().counts().live_grants, 1);

    // Removing the gallery item revokes the last grant; no history remains.
    let mut emptied = snapshots_tx.borrow().state.clone();
    emptied.media_gallery.rooms.clear();
    snapshots_tx.send_replace(VersionedAppStateSnapshot {
        generation: 3,
        state: emptied,
    });
    let _ = h.core.observe_event(&TimelineEvent::ItemsUpdated {
        key: h.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(4),
        diffs: Vec::new(),
    });
    assert_eq!(h.core.ledger().counts().live_grants, 0);
    let _ = h.settle_reports();
    assert_eq!(h.core.ledger().counts().works, 0);
}

#[test]
fn a3_explicit_handles_are_independent_consumers_and_view_exit_does_not_release_them() {
    let mut h = Harness::new();
    let view = h.open(1, T0);
    let mut open = || {
        h.core.open_handle(wire::OpenMediaHandle {
            origin: wire::MediaHandleOrigin::Explicit,
            source_event_id: "$img".into(),
            source_revision: REV,
        })
    };
    let (first, _) = open();
    let (second, _) = open();
    let wire::OpenMediaHandleOutcome::Handle { handle: first, .. } = first else {
        panic!("first handle opens");
    };
    let wire::OpenMediaHandleOutcome::Handle { handle: second, .. } = second else {
        panic!("second handle opens");
    };
    assert_ne!(first, second);
    assert_eq!(h.core.ledger().counts().handles, 2);
    let first_ledger =
        crate::display_demand::HandleId(h.core.ledger_id(first.0).expect("handle of this session"));
    let second_ledger = crate::display_demand::HandleId(
        h.core.ledger_id(second.0).expect("handle of this session"),
    );
    assert!(h.core.ledger().handle_acquired(first_ledger));
    assert!(h.core.ledger().handle_acquired(second_ledger));

    // Closing the row view leaves both explicit handles untouched.
    let (_, commands) = h.core.close(view);
    assert!(commands.is_empty());
    assert_eq!(h.core.ledger().counts().handles, 2);
    assert!(h.core.ledger().handle_acquired(first_ledger));
    assert!(h.core.ledger().handle_acquired(second_ledger));

    // Closing one handle leaves the other; duplicate close is a no-op.
    let (closed, _) = h.core.close_handle(first);
    assert!(closed);
    let (duplicate, _) = h.core.close_handle(first);
    assert!(!duplicate);
    assert_eq!(h.core.ledger().counts().handles, 1);
    assert!(h.core.ledger().handle_acquired(second_ledger));

    // A late acquisition for the closed handle is released on arrival and
    // never marks it acquired again.
    let source = crate::display_demand::SourceVersion::new("$img", REV);
    assert!(!h.core.ledger_mut().original_settled(first_ledger, &source));
    assert!(
        h.core
            .ledger_mut()
            .take_effects()
            .iter()
            .any(|effect| matches!(
                effect,
                crate::display_demand::DemandEffect::ReleaseLateAcquisition { .. }
            ))
    );

    let (closed, _) = h.core.close_handle(second);
    assert!(closed);
    assert_eq!(h.core.ledger().counts().handles, 0);
}
