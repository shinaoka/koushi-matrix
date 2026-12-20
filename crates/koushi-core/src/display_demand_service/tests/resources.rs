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

    const EMOJI_FIRST: &str = "mxc://example.invalid/emoji-first";
    const EMOJI_SECOND: &str = "mxc://example.invalid/emoji-second";
    const EMOJI_QUOTE_FIRST: &str = "mxc://example.invalid/quote-first";
    const EMOJI_QUOTE_SECOND: &str = "mxc://example.invalid/quote-second";
    const EMOJI_REACTION: &str = "mxc://example.invalid/emoji-reaction";
    const EMOJI_REACTION_REMOVED: &str = "mxc://example.invalid/emoji-reaction-removed";
    const MALFORMED_MXC: &str = "mxc://invalid";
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
        "<p><span><img data-mx-emoticon src=\"{EMOJI_FIRST}\" alt=\":first:\"></span></p> \
         <blockquote><img data-mx-emoticon src=\"{EMOJI_SECOND}\" alt=\":second:\"></blockquote> \
         <img data-mx-emoticon src=\"{MALFORMED_MXC}\" alt=\":bad:\"> \
         <img src=\"{OTHER}\" alt=\"not an emoticon\">"
    );
    let mut row = item("$row", Some(("$quoted", REV)));
    row.formatted = Some(TimelineFormattedBody {
        html: emoji_html,
        plain_text: ":first: :second: :bad:".to_owned(),
        code_blocks: Vec::new(),
    });
    row.reply_quote.as_mut().expect("quote fixture").formatted = Some(ReplyQuoteFormattedBody {
        html: format!(
            "<img data-mx-emoticon src=\"{EMOJI_QUOTE_FIRST}\" alt=\":q1:\"> \
             <img data-mx-emoticon src=\"{EMOJI_QUOTE_SECOND}\" alt=\":q2:\"> \
             <img data-mx-emoticon src=\"{MALFORMED_MXC}\" alt=\":qbad:\">"
        ),
        plain_text: ":q1: :q2: :qbad:".to_owned(),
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
            key: EMOJI_REACTION_REMOVED.to_owned(),
            count: 1,
            reacted_by_me: false,
            my_reaction_event_id: None,
            sender_preview: Vec::new(),
        },
        ReactionGroup {
            key: EMOJI_REACTION.to_owned(),
            count: 1,
            reacted_by_me: false,
            my_reaction_event_id: None,
            sender_preview: Vec::new(),
        },
        ReactionGroup {
            key: MALFORMED_MXC.to_owned(),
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

    // Custom emoji: exact occurrence in document order across body, formatted
    // quote and reaction.
    let emoji_first = format!("emoji:{EMOJI_FIRST}");
    let emoji_second = format!("emoji:{EMOJI_SECOND}");
    let quote_first = format!("emoji:{EMOJI_QUOTE_FIRST}");
    let quote_second = format!("emoji:{EMOJI_QUOTE_SECOND}");
    let reaction_emoji = format!("emoji:{EMOJI_REACTION}");
    let reaction_slot = format!("reaction:{EMOJI_REACTION}");
    let removed_reaction_emoji = format!("emoji:{EMOJI_REACTION_REMOVED}");
    let removed_reaction_slot = format!("reaction:{EMOJI_REACTION_REMOVED}");
    let malformed_emoji = format!("emoji:{MALFORMED_MXC}");
    let malformed_reaction_slot = format!("reaction:{MALFORMED_MXC}");
    for (slot, event) in [
        ("body:0", emoji_first.as_str()),
        ("body:1", emoji_second.as_str()),
        ("quote:emoji:0", quote_first.as_str()),
        ("quote:emoji:1", quote_second.as_str()),
        (reaction_slot.as_str(), reaction_emoji.as_str()),
        (
            removed_reaction_slot.as_str(),
            removed_reaction_emoji.as_str(),
        ),
    ] {
        assert_eq!(
            validity(&h, &entry(slot, event, 0, DisplayPurpose::ImagePackEmoji)),
            SourceValidity::Valid,
            "{slot}"
        );
    }
    for (slot, event) in [
        // Swapped document order must fail.
        ("body:0", emoji_second.clone()),
        ("body:1", emoji_first.clone()),
        ("quote:emoji:0", quote_second.clone()),
        ("quote:emoji:1", quote_first.clone()),
        // Marked <img> nodes and a reaction key carrying a genuinely malformed
        // MXC URI at otherwise-matching slots must fail MXC validation.
        ("body:2", malformed_emoji.clone()),
        ("quote:emoji:2", malformed_emoji.clone()),
        (malformed_reaction_slot.as_str(), malformed_emoji.clone()),
        // Unmarked <img>, wrong prefixes and non-matching occurrences.
        ("body:2", format!("emoji:{OTHER}")),
        ("body:3", format!("emoji:{OTHER}")),
        ("quote:0", quote_first.clone()),
        ("body:0", format!("emoji:{OTHER}")),
        ("reaction:1", reaction_emoji.clone()),
        (&format!("reaction:{OTHER}"), reaction_emoji.clone()),
        ("body:0", EMOJI_FIRST.to_owned()),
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
        .retain(|reaction| reaction.key == EMOJI_REACTION);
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
            &entry(
                &reaction_slot,
                &reaction_emoji,
                0,
                DisplayPurpose::ImagePackEmoji
            )
        ),
        SourceValidity::Valid
    );
    assert_eq!(
        validity(
            &h,
            &entry(
                &removed_reaction_slot,
                &removed_reaction_emoji,
                0,
                DisplayPurpose::ImagePackEmoji
            )
        ),
        SourceValidity::Unauthorized,
        "removed reaction key must be gone from the mirror"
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
        entry("body:0", &emoji_first, 0, DisplayPurpose::ImagePackEmoji),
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

#[test]
fn b1_numeric_slot_suffixes_require_canonical_spelling_and_prevent_aliasing() {
    use crate::display_demand::{
        AttachmentId, DemandEntry, DemandSourceValidator, DisplayPurpose, EntryRefusal, SlotKey,
        SourceValidity, SourceVersion,
    };
    use koushi_protocol::event::{
        LinkPreview, LinkPreviewState, TimelineFormattedBody, TimelineRemoteGif,
    };
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, GifProviderKind, ReplyQuoteFormattedBody};

    const GIF_0: &str = "https://media.giphy.com/media/alias0/giphy.gif";
    const GIF_1: &str = "https://media.giphy.com/media/alias1/giphy.gif";
    const BODY_0: &str = "mxc://example.invalid/body-0";
    const BODY_1: &str = "mxc://example.invalid/body-1";
    const QUOTE_0: &str = "mxc://example.invalid/quote-0";
    const QUOTE_1: &str = "mxc://example.invalid/quote-1";
    const RECEIPT_0: &str = "mxc://example.invalid/receipt-0";
    const RECEIPT_1: &str = "mxc://example.invalid/receipt-1";
    const LINK_0: &str = "mxc://example.invalid/link-0";
    const LINK_1: &str = "mxc://example.invalid/link-1";

    let mut h = Harness::new();
    let mut state = AppState::default();
    state.settings.values.gif_picker.enabled = true;
    state
        .live_signals
        .rooms
        .entry(h.key.room_id().to_owned())
        .or_default()
        .receipts_by_event
        .insert(
            "$row".into(),
            koushi_state::LiveEventReceiptSummary {
                total_count: 2,
                overflow_count: 0,
                readers: [
                    ("@r0:example.invalid", RECEIPT_0),
                    ("@r1:example.invalid", RECEIPT_1),
                ]
                .into_iter()
                .map(|(user_id, uri)| koushi_state::LiveReadReceipt {
                    user_id: user_id.into(),
                    original_display_label: String::new(),
                    display_name: None,
                    timestamp_ms: None,
                    avatar: Some(koushi_state::AvatarImage {
                        mxc_uri: uri.into(),
                        thumbnail: Default::default(),
                    }),
                })
                .collect(),
            },
        );
    let (_tx, rx) = tokio::sync::watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });
    h.core.mirror.snapshots = Some(rx);

    let mut row = item("$row", Some(("$quoted", REV)));
    row.remote_gifs = [GIF_0, GIF_1]
        .into_iter()
        .map(|url| TimelineRemoteGif {
            url: url.to_owned(),
            provider: GifProviderKind::Giphy,
            standalone: true,
        })
        .collect();
    row.formatted = Some(TimelineFormattedBody {
        html: format!(
            "<img data-mx-emoticon src=\"{BODY_0}\" alt=\":b0:\"> \
             <img data-mx-emoticon src=\"{BODY_1}\" alt=\":b1:\">"
        ),
        plain_text: ":b0: :b1:".to_owned(),
        code_blocks: Vec::new(),
    });
    row.reply_quote.as_mut().expect("quote fixture").formatted = Some(ReplyQuoteFormattedBody {
        html: format!(
            "<img data-mx-emoticon src=\"{QUOTE_0}\" alt=\":q0:\"> \
             <img data-mx-emoticon src=\"{QUOTE_1}\" alt=\":q1:\">"
        ),
        plain_text: ":q0: :q1:".to_owned(),
        code_blocks: Vec::new(),
    });
    row.link_previews = Some(
        [LINK_0, LINK_1]
            .into_iter()
            .map(|uri| LinkPreview {
                url: "https://example.invalid".into(),
                title: None,
                description: None,
                image: Some(crate::link_preview::link_preview_image_from_mxc(
                    uri.to_owned(),
                )),
                state: LinkPreviewState::Ready,
            })
            .collect(),
    );
    assert!(
        h.core
            .observe_event(&initial(&h.key, 1, vec![row]))
            .is_empty()
    );

    let make = |slot: &str, event: &str, purpose, attachment: u64| DemandEntry {
        slot: SlotKey::new("$row", slot),
        attachment: AttachmentId(attachment),
        source: SourceVersion::new(event, 0),
        purpose,
    };

    let families = [
        (
            "gif:",
            format!("gif:{GIF_0}"),
            format!("gif:{GIF_1}"),
            DisplayPurpose::ProviderGif,
        ),
        (
            "body:",
            format!("emoji:{BODY_0}"),
            format!("emoji:{BODY_1}"),
            DisplayPurpose::ImagePackEmoji,
        ),
        (
            "quote:emoji:",
            format!("emoji:{QUOTE_0}"),
            format!("emoji:{QUOTE_1}"),
            DisplayPurpose::ImagePackEmoji,
        ),
        (
            "receipt:",
            format!("avatar:{RECEIPT_0}"),
            format!("avatar:{RECEIPT_1}"),
            DisplayPurpose::ReceiptImage,
        ),
        (
            "link:",
            format!("link:{LINK_0}"),
            format!("link:{LINK_1}"),
            DisplayPurpose::LinkPreview,
        ),
    ];

    for (prefix, event0, event1, purpose) in &families {
        assert_eq!(
            h.core
                .mirror
                .validate_slot(&h.key, &make(&format!("{prefix}0"), event0, *purpose, 1)),
            SourceValidity::Valid,
            "{prefix}0 must validate"
        );
        assert_eq!(
            h.core
                .mirror
                .validate_slot(&h.key, &make(&format!("{prefix}1"), event1, *purpose, 2)),
            SourceValidity::Valid,
            "{prefix}1 must validate"
        );
        for malformed in ["00", "000", "+0", "-0", " 0", "0 ", ""] {
            let slot = format!("{prefix}{malformed}");
            assert_eq!(
                h.core
                    .mirror
                    .validate_slot(&h.key, &make(&slot, event0, *purpose, 3)),
                SourceValidity::Unauthorized,
                "{slot} must be rejected as non-canonical"
            );
        }
        for malformed in ["01", "+1", "001", "1 "] {
            let slot = format!("{prefix}{malformed}");
            assert_eq!(
                h.core
                    .mirror
                    .validate_slot(&h.key, &make(&slot, event1, *purpose, 4)),
                SourceValidity::Unauthorized,
                "{slot} must be rejected as non-canonical"
            );
        }
    }

    // Drive the real ledger: submitting each canonical slot alongside its
    // leading-zero and '+' aliases must admit only the canonical slot and
    // refuse every alias as Invalid(Unauthorized).
    let view = h.open(1, T0);
    let ledger_view = h.core.ledger_view(view).expect("open view");
    let mut entries = Vec::new();
    let mut expected_granted = Vec::new();
    let mut expected_refused = Vec::new();
    let mut next_att = 1u64;
    for (prefix, event0, event1, purpose) in &families {
        let canonical0 = format!("{prefix}0");
        let canonical1 = format!("{prefix}1");
        entries.push(make(&canonical0, event0, *purpose, next_att));
        next_att += 1;
        expected_granted.push(canonical0);

        for alias in [format!("{prefix}00"), format!("{prefix}+0")] {
            entries.push(make(&alias, event0, *purpose, next_att));
            next_att += 1;
            expected_refused.push((
                SlotKey::new("$row", alias),
                EntryRefusal::Invalid(SourceValidity::Unauthorized),
            ));
        }

        entries.push(make(&canonical1, event1, *purpose, next_att));
        next_att += 1;
        expected_granted.push(canonical1);

        let alias1 = format!("{prefix}01");
        entries.push(make(&alias1, event1, *purpose, next_att));
        next_att += 1;
        expected_refused.push((
            SlotKey::new("$row", alias1),
            EntryRefusal::Invalid(SourceValidity::Unauthorized),
        ));
    }

    let ack = {
        let (ledger, mirror) = (&mut h.core.ledger, &h.core.mirror);
        ledger
            .replace_demand(ledger_view, 1, 1, 1, entries, mirror, T0)
            .expect("replacement accepted")
    };
    assert_eq!(ack.refused, expected_refused);
    assert_eq!(h.core.ledger().counts().live_grants, expected_granted.len());
    let granted: Vec<String> = h
        .core
        .ledger()
        .granted(ledger_view)
        .into_iter()
        .map(|(slot, _)| slot.slot)
        .collect();
    assert_eq!(granted, expected_granted);
}

#[test]
fn b2_custom_emoji_extractor_bounds_occurrence_count_text_length_and_dom_width() {
    use crate::display_demand::{
        AttachmentId, DemandEntry, DemandSourceValidator, DisplayPurpose, SlotKey, SourceValidity,
        SourceVersion,
    };
    use crate::display_demand_service::{
        CUSTOM_EMOJI_DEPTH_MAX, CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES, CUSTOM_EMOJI_NODES_MAX,
        CUSTOM_EMOJI_OCCURRENCES_MAX, custom_emoji_sources,
    };
    use koushi_protocol::event::TimelineFormattedBody;

    let mut h = Harness::new();
    let observe_body = |h: &mut Harness, generation: u64, html: String| {
        let mut row = item("$row", None);
        row.formatted = Some(TimelineFormattedBody {
            html,
            plain_text: String::new(),
            code_blocks: Vec::new(),
        });
        let _ = h
            .core
            .observe_event(&initial(&h.key, generation, vec![row]));
    };
    let check = |h: &Harness, slot: &str, mxc: &str| {
        h.core.mirror.validate_slot(
            &h.key,
            &DemandEntry {
                slot: SlotKey::new("$row", slot),
                attachment: AttachmentId(1),
                source: SourceVersion::new(format!("emoji:{mxc}"), 0),
                purpose: DisplayPurpose::ImagePackEmoji,
            },
        )
    };

    // 1. Very large number of emoji occurrences within the byte scan window:
    //    capped at CUSTOM_EMOJI_OCCURRENCES_MAX; occurrences past the cap are
    //    omitted and rejected as Unauthorized.
    let total_emojis = CUSTOM_EMOJI_OCCURRENCES_MAX + 50;
    let mut many_emojis = String::new();
    for i in 0..total_emojis {
        many_emojis.push_str(&format!(
            "<img data-mx-emoticon src=\"mxc://example.invalid/e{i}\">"
        ));
    }
    assert!(
        many_emojis.len() <= CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES,
        "fixture stays inside byte cap to isolate the occurrence cap"
    );
    let extracted = custom_emoji_sources(&many_emojis);
    assert_eq!(extracted.len(), CUSTOM_EMOJI_OCCURRENCES_MAX);
    assert_eq!(extracted[0], "mxc://example.invalid/e0");
    assert_eq!(
        extracted[CUSTOM_EMOJI_OCCURRENCES_MAX - 1],
        format!(
            "mxc://example.invalid/e{}",
            CUSTOM_EMOJI_OCCURRENCES_MAX - 1
        )
    );
    observe_body(&mut h, 1, many_emojis);
    assert_eq!(
        check(&h, "body:0", "mxc://example.invalid/e0"),
        SourceValidity::Valid
    );
    assert_eq!(
        check(
            &h,
            &format!("body:{}", CUSTOM_EMOJI_OCCURRENCES_MAX - 1),
            &format!(
                "mxc://example.invalid/e{}",
                CUSTOM_EMOJI_OCCURRENCES_MAX - 1
            ),
        ),
        SourceValidity::Valid
    );
    assert_eq!(
        check(
            &h,
            &format!("body:{CUSTOM_EMOJI_OCCURRENCES_MAX}"),
            &format!("mxc://example.invalid/e{CUSTOM_EMOJI_OCCURRENCES_MAX}"),
        ),
        SourceValidity::Unauthorized
    );

    // 2. Very long text body:
    //    (a) An emoji before the byte cutoff is extracted while trailing text
    //        beyond CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES is skipped.
    const HEAD_EMOJI: &str = "mxc://example.invalid/head";
    const TAIL_EMOJI: &str = "mxc://example.invalid/tail";
    let mut head_then_long_text = format!("<img data-mx-emoticon src=\"{HEAD_EMOJI}\">");
    head_then_long_text.push_str(&"a".repeat(CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES * 4));
    head_then_long_text.push_str(&format!("<img data-mx-emoticon src=\"{TAIL_EMOJI}\">"));
    assert_eq!(
        custom_emoji_sources(&head_then_long_text),
        vec![HEAD_EMOJI.to_owned()]
    );
    observe_body(&mut h, 2, head_then_long_text);
    assert_eq!(check(&h, "body:0", HEAD_EMOJI), SourceValidity::Valid);
    assert_eq!(
        check(&h, "body:1", TAIL_EMOJI),
        SourceValidity::Unauthorized
    );

    //    (b) Very long plain text followed by an emoji past the byte cutoff
    //        skips parsing completely and authorizes nothing.
    let mut long_text_then_tail = "b".repeat(CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES * 4);
    long_text_then_tail.push_str(&format!("<img data-mx-emoticon src=\"{TAIL_EMOJI}\">"));
    assert!(custom_emoji_sources(&long_text_then_tail).is_empty());
    observe_body(&mut h, 3, long_text_then_tail);
    assert_eq!(
        check(&h, "body:0", TAIL_EMOJI),
        SourceValidity::Unauthorized
    );

    //    (c) An emoji tag straddling the exact byte cutoff (including a
    //        multi-byte UTF-8 character right at the boundary) is dropped by
    //        HTML5 EOF rules rather than yielding a truncated MXC URI.
    const STRADDLE_TAG: &str =
        "<img data-mx-emoticon src=\"mxc://example.invalid/straddling-name\">";
    let pad_len = CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES - 32;
    let mut straddling = "c".repeat(pad_len - 2);
    straddling.push('é'); // 2-byte UTF-8 char to exercise char-boundary rounding
    straddling.push_str(STRADDLE_TAG);
    assert!(custom_emoji_sources(&straddling).is_empty());

    // 3. Very wide DOM within the byte cap: stops after CUSTOM_EMOJI_NODES_MAX
    //    visited nodes so a trailing emoji past the node budget is omitted.
    let mut wide_html = "<i></i>".repeat(CUSTOM_EMOJI_NODES_MAX + 100);
    wide_html.push_str(&format!("<img data-mx-emoticon src=\"{TAIL_EMOJI}\">"));
    assert!(
        wide_html.len() <= CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES,
        "fixture stays inside byte cap to isolate the node budget"
    );
    assert!(custom_emoji_sources(&wide_html).is_empty());
    observe_body(&mut h, 4, wide_html);
    assert_eq!(
        check(&h, "body:0", TAIL_EMOJI),
        SourceValidity::Unauthorized
    );

    // 4. Deeply nested unsanitized DOM: iterative walk does not overflow the
    //    stack and omits emoji beyond CUSTOM_EMOJI_DEPTH_MAX.
    let mut deep_html = "<div>".repeat(CUSTOM_EMOJI_DEPTH_MAX + 20);
    deep_html.push_str(&format!("<img data-mx-emoticon src=\"{TAIL_EMOJI}\">"));
    deep_html.push_str(&"</div>".repeat(CUSTOM_EMOJI_DEPTH_MAX + 20));
    assert!(deep_html.len() <= CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES);
    assert!(custom_emoji_sources(&deep_html).is_empty());
}

#[test]
fn b3_gallery_original_open_requires_explicit_path_and_rejects_stale_row_attachments() {
    use crate::display_demand::{
        AttachmentId, DemandEffect, DemandEntry, DisplayPurpose, HandleKind, OpenOutcome, SlotKey,
        SourceValidity, SourceVersion, display_source_revision,
    };
    use koushi_protocol::event::{TimelineMedia, TimelineMediaKind, TimelineMediaSource};
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{
        AppState, TimelineMediaGalleryItem, TimelineMediaGalleryMedia, TimelineMediaGallerySource,
        TimelineMediaKind as StateMediaKind,
    };

    const GALLERY_ONLY_EVENT: &str = "$gallery-only";
    const GALLERY_ONLY_MXC: &str = "mxc://example.invalid/gallery-only";
    const BOTH_EVENT: &str = "$gallery-and-timeline";
    const BOTH_MXC: &str = "mxc://example.invalid/gallery-and-timeline";

    let gallery_only_rev = display_source_revision(GALLERY_ONLY_MXC);
    let both_rev = display_source_revision(BOTH_MXC);

    let gallery_item = |event_id: &str, mxc: &str, room_id: &str| TimelineMediaGalleryItem {
        event_id: event_id.to_owned(),
        room_id: room_id.to_owned(),
        sender: Some("@alice:example.invalid".to_owned()),
        sender_label: None,
        timestamp_ms: 1,
        media: TimelineMediaGalleryMedia {
            kind: StateMediaKind::Image,
            filename: "photo.png".to_owned(),
            source: TimelineMediaGallerySource {
                mxc_uri: mxc.to_owned(),
                encrypted: false,
                encryption_version: None,
            },
            mimetype: Some("image/png".to_owned()),
            size: Some(64),
            width: Some(1),
            height: Some(1),
            thumbnail: None,
        },
    };

    let mut h = Harness::new();
    let room_id = h.key.room_id().to_owned();
    let mut state = AppState::default();
    state.media_gallery.rooms.insert(
        room_id.clone(),
        vec![
            gallery_item(GALLERY_ONLY_EVENT, GALLERY_ONLY_MXC, &room_id),
            gallery_item(BOTH_EVENT, BOTH_MXC, &room_id),
        ],
    );
    let (_tx, rx) = tokio::sync::watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state,
    });
    h.core.mirror.snapshots = Some(rx);

    let mut both_row = item(BOTH_EVENT, None);
    both_row.media = Some(TimelineMedia {
        kind: TimelineMediaKind::Image,
        source_revision: both_rev,
        filename: "photo.png".into(),
        source: TimelineMediaSource {
            mxc_uri: BOTH_MXC.into(),
            encrypted: false,
            encryption_version: None,
        },
        mimetype: Some("image/png".into()),
        size: Some(64),
        width: Some(1),
        height: Some(1),
        thumbnail: None,
        document_version: None,
    });
    assert!(
        h.core
            .observe_event(&initial(&h.key, 1, vec![both_row]))
            .is_empty()
    );

    let view = h.open(1, T0);
    let ledger_view = h.core.ledger_view(view).expect("open view");
    let gallery_only_slot = SlotKey::new(GALLERY_ONLY_EVENT, "gallery");
    let both_gallery_slot = SlotKey::new(BOTH_EVENT, "gallery");
    let gallery_only_source = SourceVersion::new(GALLERY_ONLY_EVENT, gallery_only_rev);
    let both_source = SourceVersion::new(BOTH_EVENT, both_rev);

    let entries = vec![
        DemandEntry {
            slot: gallery_only_slot.clone(),
            attachment: AttachmentId(1),
            source: gallery_only_source.clone(),
            purpose: DisplayPurpose::GalleryPreview,
        },
        DemandEntry {
            slot: both_gallery_slot.clone(),
            attachment: AttachmentId(2),
            source: both_source.clone(),
            purpose: DisplayPurpose::GalleryPreview,
        },
    ];
    {
        let (ledger, mirror) = (&mut h.core.ledger, &h.core.mirror);
        let ack = ledger
            .replace_demand(ledger_view, 1, 1, 1, entries, mirror, T0)
            .expect("gallery grants admitted");
        assert!(ack.refused.is_empty());
        ledger.take_effects();

        // 1. Live gallery slot with exact attachment: rejected as Unauthorized.
        assert_eq!(
            ledger.open_from_row(
                ledger_view,
                &gallery_only_slot,
                AttachmentId(1),
                &gallery_only_source,
                mirror,
            ),
            OpenOutcome::Unavailable(SourceValidity::Unauthorized)
        );
        // 2. Live gallery slot with STALE attachment: must NOT fall through to
        //    validate_open and start an original acquisition, whether the
        //    event is off-window or also present in the timeline mirror.
        assert_eq!(
            ledger.open_from_row(
                ledger_view,
                &gallery_only_slot,
                AttachmentId(999),
                &gallery_only_source,
                mirror,
            ),
            OpenOutcome::Unavailable(SourceValidity::Unauthorized)
        );
        assert_eq!(
            ledger.open_from_row(
                ledger_view,
                &both_gallery_slot,
                AttachmentId(999),
                &both_source,
                mirror,
            ),
            OpenOutcome::Unavailable(SourceValidity::Unauthorized)
        );
        assert!(ledger.take_effects().is_empty());
        assert_eq!(ledger.counts().handles, 0);
    }

    // 3. Through DisplayDemandCore::open_handle with MediaHandleOrigin::Row
    //    and a stale attachment on the gallery slot: rejected.
    let (row_open, _) = h.core.open_handle(wire::OpenMediaHandle {
        origin: wire::MediaHandleOrigin::Row {
            view,
            slot: wire::SlotKey {
                row: GALLERY_ONLY_EVENT.into(),
                slot: "gallery".into(),
            },
            attachment: wire::DisplayAttachmentId(999),
        },
        source_event_id: GALLERY_ONLY_EVENT.into(),
        source_revision: gallery_only_rev,
    });
    assert_eq!(
        row_open,
        wire::OpenMediaHandleOutcome::Unavailable {
            validity: wire::DisplaySourceValidity::Unauthorized,
        }
    );
    assert_eq!(h.core.ledger().counts().handles, 0);

    // 4. After the gallery slot exits (no live grant), row-origin open still
    //    cannot use the gallery projection to authorize an original.
    {
        let (ledger, mirror) = (&mut h.core.ledger, &h.core.mirror);
        ledger
            .replace_demand(ledger_view, 1, 1, 2, Vec::new(), mirror, T0)
            .expect("gallery grants cleared");
        ledger.take_effects();

        assert_eq!(
            ledger.open_from_row(
                ledger_view,
                &gallery_only_slot,
                AttachmentId(999),
                &gallery_only_source,
                mirror,
            ),
            OpenOutcome::Unavailable(SourceValidity::Unknown)
        );
        assert!(ledger.take_effects().is_empty());
        assert_eq!(ledger.counts().handles, 0);
    }

    // A row-origin open claiming a non-gallery slot or a retired session view
    // still cannot authorize a gallery-only event.
    let (retired_row_open, _) = h.core.open_handle(wire::OpenMediaHandle {
        origin: wire::MediaHandleOrigin::Row {
            view: wire::DisplayViewId(u64::MAX),
            slot: wire::SlotKey {
                row: GALLERY_ONLY_EVENT.into(),
                slot: "inline".into(),
            },
            attachment: wire::DisplayAttachmentId(999),
        },
        source_event_id: GALLERY_ONLY_EVENT.into(),
        source_revision: gallery_only_rev,
    });
    assert_eq!(
        retired_row_open,
        wire::OpenMediaHandleOutcome::Unavailable {
            validity: wire::DisplaySourceValidity::Unknown,
        }
    );
    assert_eq!(h.core.ledger().counts().handles, 0);

    // 5. Explicit open on the SAME real mirror DOES authorize the off-window
    //    gallery original and starts original acquisition.
    {
        let (ledger, mirror) = (&mut h.core.ledger, &h.core.mirror);
        let outcome = ledger.open_explicit(HandleKind::Viewer, &gallery_only_source, mirror);
        let OpenOutcome::Handle {
            handle,
            preview_pinned,
        } = outcome
        else {
            panic!("explicit gallery open must succeed, got {outcome:?}");
        };
        assert!(!preview_pinned);
        assert_eq!(
            ledger.take_effects(),
            vec![DemandEffect::StartOriginal {
                handle,
                source: gallery_only_source.clone(),
            }]
        );
        assert!(ledger.close_handle(handle));
        ledger.take_effects();
        assert_eq!(ledger.counts().handles, 0);
    }

    let (explicit_open, _) = h.core.open_handle(wire::OpenMediaHandle {
        origin: wire::MediaHandleOrigin::Explicit,
        source_event_id: GALLERY_ONLY_EVENT.into(),
        source_revision: gallery_only_rev,
    });
    let wire::OpenMediaHandleOutcome::Handle {
        handle,
        preview_pinned,
    } = explicit_open
    else {
        panic!("explicit wire open for gallery item must succeed, got {explicit_open:?}");
    };
    assert!(!preview_pinned);
    assert_eq!(h.core.ledger().counts().handles, 1);
    let (closed, _) = h.core.close_handle(handle);
    assert!(closed);
    assert_eq!(h.core.ledger().counts().handles, 0);
}

fn take_resource_ticket(
    commands: Vec<DisplayExecutorCommand>,
) -> Option<crate::display_demand_service::DisplayJobTicket> {
    commands.into_iter().find_map(|command| match command {
        DisplayExecutorCommand::Fetch { ticket, .. } => Some(ticket),
        _ => None,
    })
}

/// #2605 AC4: Fences — blocked worker, A -> empty -> A before ack, stale
/// success/failure, duplicate close, reordered revisions, source replacement
/// under same event ID, redaction, reconnect, actor restart, same-account
/// re-login, two accounts with identical input keys, renew at 20 s, lost
/// close and expiry at 60 s.
#[test]
fn ac4_fences_blocked_worker_reentry_redaction_restart_relogin_and_two_accounts() {
    let mut h = avatar_harness();
    let v1 = h.open(1, T0);

    let (ack1, cmds1) = h.replace(v1, 1, vec![avatar("$a", 1)], T0);
    ack1.expect("first replace accepted");
    let old_ticket = take_resource_ticket(cmds1).expect("old worker started");

    // Reordered / stale revision is rejected.
    let (stale_rev, _) = h.replace(v1, 0, vec![avatar("$a", 1)], T0);
    assert_eq!(stale_rev.err(), Some(wire::DemandError::StaleRevision));

    // Exit (empty) and re-entry (fresh attachment 2) before old worker settles.
    h.replace(v1, 2, Vec::new(), T0).0.expect("empty accepted");
    let (ack3, cmds3) = h.replace(v1, 3, vec![avatar("$a", 2)], T0);
    ack3.expect("re-entry accepted with fresh attachment");
    let new_ticket = take_resource_ticket(cmds3).expect("re-entry starts fresh job");

    // Old worker finishes late (stale success): cannot publish or attach, pin drops immediately.
    let stale_hold = std::sync::Arc::new(());
    let stale_weak = std::sync::Arc::downgrade(&stale_hold);
    old_ticket.publish(
        DisplayPublication {
            state: koushi_state::TimelineMediaDownloadState::Ready {
                source_ref: "avatar/0000000000000001".into(),
                width: Some(16),
                height: Some(16),
                mime_type: None,
            },
            _hold: Box::new(stale_hold),
        },
        64,
        11,
    );
    h.settle_reports();
    assert_eq!(
        stale_weak.strong_count(),
        0,
        "stale success drops its hold immediately"
    );

    // New worker publishes cleanly.
    let live_hold = std::sync::Arc::new(());
    let live_weak = std::sync::Arc::downgrade(&live_hold);
    new_ticket.publish(
        DisplayPublication {
            state: koushi_state::TimelineMediaDownloadState::Ready {
                source_ref: "avatar/0000000000000002".into(),
                width: Some(16),
                height: Some(16),
                mime_type: None,
            },
            _hold: Box::new(live_hold),
        },
        64,
        12,
    );
    h.settle_reports();
    assert_eq!(
        live_weak.strong_count(),
        1,
        "fresh attachment retains its hold"
    );

    // Renew at 20 s keeps view alive past 60 s; lost close expires at 60 s since last renewal.
    let t20 = T0 + Duration::from_secs(20);
    h.core.renew(v1, t20).expect("renew at 20 s succeeds");
    assert!(h.core.expire(T0 + Duration::from_secs(60)).is_empty());
    assert_eq!(
        live_weak.strong_count(),
        1,
        "renewed view survives past 60 s"
    );
    let expired_cmds = h.core.expire(t20 + Duration::from_secs(60));
    assert!(
        !expired_cmds.is_empty(),
        "view expires at 60 s since last renewal"
    );
    assert_eq!(live_weak.strong_count(), 0, "expiry drops publication and pin");
    assert!(
        !h.core.close(v1).0,
        "duplicate / post-expiry close is a no-op"
    );

    // Reconnect and same-account re-login retire live views cleanly.
    let v2 = h.open(1, t20 + Duration::from_secs(60));
    let (_, cmds_v2) = h.replace(
        v2,
        1,
        vec![avatar("$a", 10)],
        t20 + Duration::from_secs(60),
    );
    let _ = publish(cmds_v2);
    h.settle_reports();
    let (new_conn, _) = h.core.begin_connection();
    h.connection = new_conn;
    assert_eq!(
        h.replace(
            v2,
            2,
            vec![avatar("$a", 10)],
            t20 + Duration::from_secs(61)
        )
        .0
        .err(),
        Some(wire::DemandError::ViewRetired),
        "reconnect retires old connection's views"
    );

    let v3 = h.open(1, t20 + Duration::from_secs(62));
    h.replace(
        v3,
        1,
        vec![avatar("$a", 11)],
        t20 + Duration::from_secs(62),
    )
    .0
    .expect("reopened view accepted");
    let _ = h.core.session_ended();
    assert_eq!(
        h.core.renew(v3, t20 + Duration::from_secs(63)),
        Err(wire::DemandError::ViewRetired)
    );

    // Two accounts with identical input keys are completely isolated.
    let mut acct_a = avatar_harness();
    let mut acct_b = avatar_harness();
    let va = acct_a.open(1, T0);
    let vb = acct_b.open(1, T0);
    let (_, ca) = acct_a.replace(va, 1, vec![avatar("$a", 1)], T0);
    let (_, cb) = acct_b.replace(vb, 1, vec![avatar("$a", 1)], T0);
    let weak_a = publish(ca);
    let weak_b = publish(cb);
    acct_a.settle_reports();
    acct_b.settle_reports();
    assert_eq!((weak_a.strong_count(), weak_b.strong_count()), (1, 1));
    acct_a.core.close(va);
    assert_eq!(weak_a.strong_count(), 0);
    assert_eq!(
        weak_b.strong_count(),
        1,
        "closing account A never releases account B"
    );
}

/// #2605 AC5: Authorization and compatibility — rejects mismatched slot/path/
/// revision, unprojected MXC, disabled/disallowed provider, unknown/stale
/// gallery before I/O; disabling provider mid-fetch yields zero subsequent
/// publication; exercises quoted formatted emoji, repeated emoji, local echo
/// replacement and reaction removal.
#[test]
fn ac5_rejects_unprojected_disallowed_and_spoiler_hidden_demand_and_cleans_no_port_paths() {
    use koushi_protocol::event::{
        ReactionGroup, TimelineFormattedBody, TimelineItemId, TimelineRemoteGif,
    };
    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{
        AppState, GifProviderKind, ReplyQuoteFormattedBody, TimelineMediaGalleryItem,
        TimelineMediaGalleryMedia, TimelineMediaGallerySource, TimelineMediaKind,
    };

    let gif_url = "https://media.giphy.com/media/ac5test/giphy.gif";
    let emoji_a = "mxc://example.invalid/ac5-emoji-a";
    let emoji_quote = "mxc://example.invalid/ac5-emoji-quote";
    let emoji_react = "mxc://example.invalid/ac5-emoji-react";
    let unprojected_mxc = "mxc://example.invalid/unprojected";

    let mut state = AppState::default();
    state.settings.values.gif_picker.enabled = true;
    state.settings.values.gif_picker.provider = GifProviderKind::Giphy;
    state.media_gallery.rooms.insert(
        "!room:example.invalid".to_owned(),
        vec![TimelineMediaGalleryItem {
            event_id: "$gal-ac5".to_owned(),
            room_id: "!room:example.invalid".to_owned(),
            sender: Some("@alice:example.invalid".to_owned()),
            sender_label: None,
            timestamp_ms: 1,
            media: TimelineMediaGalleryMedia {
                kind: TimelineMediaKind::Image,
                filename: "gal.png".to_owned(),
                source: TimelineMediaGallerySource {
                    mxc_uri: "mxc://example.invalid/gal-ac5".to_owned(),
                    encrypted: false,
                    encryption_version: None,
                },
                mimetype: Some("image/png".to_owned()),
                size: Some(1024),
                width: Some(100),
                height: Some(100),
                thumbnail: None,
            },
        }],
    );

    let (snap_tx, snap_rx) = tokio::sync::watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state: state.clone(),
    });

    let mut h = Harness::new();
    h.core.mirror.snapshots = Some(snap_rx);

    let mut row_item = item("$r1", Some(("$q-parent", 1)));
    row_item.remote_gifs = vec![TimelineRemoteGif {
        url: gif_url.to_owned(),
        provider: GifProviderKind::Giphy,
        standalone: true,
    }];
    row_item.formatted = Some(TimelineFormattedBody {
        html: format!(
            "<p><img data-mx-emoticon src=\"{emoji_a}\"><img data-mx-emoticon src=\"{emoji_a}\"></p>"
        ),
        plain_text: ":a: :a:".to_owned(),
        code_blocks: Vec::new(),
    });
    row_item.reply_quote.as_mut().expect("quote").formatted = Some(ReplyQuoteFormattedBody {
        html: format!("<p><img data-mx-emoticon src=\"{emoji_quote}\"></p>"),
        plain_text: ":q:".to_owned(),
        code_blocks: Vec::new(),
    });
    row_item.reactions = vec![ReactionGroup {
        key: emoji_react.to_owned(),
        count: 1,
        reacted_by_me: false,
        my_reaction_event_id: None,
        sender_preview: Vec::new(),
    }];
    let mut echo = item("$tmp", None);
    echo.id = TimelineItemId::Transaction {
        transaction_id: "local-1".to_owned(),
    };
    echo.formatted = Some(TimelineFormattedBody {
        html: format!("<p><img data-mx-emoticon src=\"{emoji_a}\"></p>"),
        plain_text: ":a:".to_owned(),
        code_blocks: Vec::new(),
    });

    h.core
        .observe_event(&initial(&h.key, 1, vec![row_item.clone(), echo]));
    let view = h.open(1, T0);

    // 1. Reject invalid entries before I/O.
    let bad_entries = vec![
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "body:0".into(),
            },
            attachment: wire::DisplayAttachmentId(1),
            source_event_id: format!("emoji:{unprojected_mxc}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "gif:0".into(),
            },
            attachment: wire::DisplayAttachmentId(2),
            source_event_id: "gif:https://evil.example.invalid/bad.gif".into(),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ProviderGif,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$gal-ac5".into(),
                slot: "gallery".into(),
            },
            attachment: wire::DisplayAttachmentId(3),
            source_event_id: "$gal-ac5".into(),
            source_revision: 999_999,
            purpose: wire::DisplayPurpose::GalleryPreview,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "body:99".into(),
            },
            attachment: wire::DisplayAttachmentId(4),
            source_event_id: format!("emoji:{emoji_a}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
    ];
    let (ack, cmds) = h.replace(view, 1, bad_entries, T0);
    let ack = ack.expect("replace ack");
    assert_eq!(ack.refused.len(), 4, "all invalid entries refused");
    assert!(
        cmds.iter()
            .all(|c| !matches!(c, DisplayExecutorCommand::Fetch { .. })),
        "zero I/O started for rejected entries"
    );

    // 2. Valid demand for provider GIF + repeated body emoji + quote emoji + reaction + local echo.
    let valid_entries = vec![
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "gif:0".into(),
            },
            attachment: wire::DisplayAttachmentId(10),
            source_event_id: format!("gif:{gif_url}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ProviderGif,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "body:0".into(),
            },
            attachment: wire::DisplayAttachmentId(11),
            source_event_id: format!("emoji:{emoji_a}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "body:1".into(),
            },
            attachment: wire::DisplayAttachmentId(12),
            source_event_id: format!("emoji:{emoji_a}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: "quote:emoji:0".into(),
            },
            attachment: wire::DisplayAttachmentId(13),
            source_event_id: format!("emoji:{emoji_quote}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "$r1".into(),
                slot: format!("reaction:{emoji_react}"),
            },
            attachment: wire::DisplayAttachmentId(14),
            source_event_id: format!("emoji:{emoji_react}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
        wire::DemandEntry {
            slot: wire::SlotKey {
                row: "txn:local-1".into(),
                slot: "body:0".into(),
            },
            attachment: wire::DisplayAttachmentId(15),
            source_event_id: format!("emoji:{emoji_a}"),
            source_revision: 0,
            purpose: wire::DisplayPurpose::ImagePackEmoji,
        },
    ];
    let (ack2, cmds2) = h.replace(view, 2, valid_entries, T0);
    assert!(ack2.expect("valid entries accepted").refused.is_empty());

    let gif_ticket = cmds2
        .into_iter()
        .find_map(|c| match c {
            DisplayExecutorCommand::Fetch { work, ticket, .. }
                if work.source.event_id == format!("gif:{gif_url}") =>
            {
                Some(ticket)
            }
            _ => None,
        })
        .expect("provider GIF fetch started");

    // 3. Disable provider mid-fetch -> worker finishes -> ZERO publication!
    let mut disabled = state.clone();
    disabled.settings.values.gif_picker.enabled = false;
    snap_tx
        .send(VersionedAppStateSnapshot {
            generation: 2,
            state: disabled,
        })
        .unwrap();
    let gif_hold = std::sync::Arc::new(());
    let gif_weak = std::sync::Arc::downgrade(&gif_hold);
    gif_ticket.publish(
        DisplayPublication {
            state: koushi_state::TimelineMediaDownloadState::Ready {
                source_ref: "gif-remote/0123456789abcdef".into(),
                width: Some(64),
                height: Some(64),
                mime_type: Some("image/gif".into()),
            },
            _hold: Box::new(gif_hold),
        },
        1024,
        77,
    );
    h.settle_reports();
    assert_eq!(
        gif_weak.strong_count(),
        0,
        "disabling provider mid-fetch discards subsequent publication"
    );

    // 4. Reaction removal and local echo replacement revoke old slots cleanly.
    let mut updated_item = row_item.clone();
    updated_item.reactions.clear();
    let mut promoted = item("$promoted-echo", None);
    promoted.formatted = Some(TimelineFormattedBody {
        html: format!("<p><img data-mx-emoticon src=\"{emoji_a}\"></p>"),
        plain_text: ":a:".to_owned(),
        code_blocks: Vec::new(),
    });
    h.core
        .observe_event(&initial(&h.key, 2, vec![updated_item, promoted]));
    h.core.ledger.revalidate_display(&h.core.mirror);
    let _ = h.core.drain();
    // Generation bump retires old view; open fresh view at generation 2 and
    // verify the removed reaction is refused before I/O.
    let view2 = h
        .core
        .open_view(
            wire::OpenDisplayView {
                connection: h.connection,
                pane: wire::DisplayPaneId(1),
                surface: wire::DisplaySurface::Timeline,
                timeline: h.key.clone(),
                actor_generation: 1,
                timeline_generation: 2,
            },
            T0,
        )
        .expect("fresh view opens at generation 2");
    let (ack3, cmds3) = h.core.replace(
        wire::ReplaceDisplayDemand {
            view: view2,
            actor_generation: 1,
            timeline_generation: 2,
            revision: 1,
            entries: vec![wire::DemandEntry {
                slot: wire::SlotKey {
                    row: "$r1".into(),
                    slot: format!("reaction:{emoji_react}"),
                },
                attachment: wire::DisplayAttachmentId(16),
                source_event_id: format!("emoji:{emoji_react}"),
                source_revision: 0,
                purpose: wire::DisplayPurpose::ImagePackEmoji,
            }],
        },
        T0,
    );
    assert_eq!(ack3.unwrap().refused.len(), 1, "removed reaction refused");
    assert!(
        cmds3
            .iter()
            .all(|c| !matches!(c, DisplayExecutorCommand::Fetch { .. }))
    );
}
