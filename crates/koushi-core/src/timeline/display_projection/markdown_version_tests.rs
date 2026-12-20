//! #2097: Rust-owned version chain projection for `.md` attachments in a thread.
//!
//! All fixtures are synthetic and drive the production display projection path
//! (`DisplayProjectionState::from_canonical_window` -> `reproject`).

use koushi_protocol::event::{
    MarkdownDocumentVersion, TimelineItem, TimelineItemId, TimelineMedia, TimelineMediaKind,
    TimelineMediaSource, TimelineViewportObservation,
};

use super::super::test_support::{room_key, thread_key, timeline_item};
use super::*;

const SENDER: &str = "@member:example.invalid";

fn file_attachment(
    event_id: &str,
    filename: &str,
    mimetype: Option<&str>,
    thread_root: Option<&str>,
    ts: u64,
) -> TimelineItem {
    let mut item = timeline_item(event_id, Some(filename), SENDER, false);
    item.timestamp_ms = Some(ts);
    item.thread_root = thread_root.map(ToOwned::to_owned);
    item.media = Some(TimelineMedia {
        source_revision: 0,
        kind: TimelineMediaKind::File,
        filename: filename.to_owned(),
        source: TimelineMediaSource {
            mxc_uri: format!("mxc://example.invalid/{event_id}"),
            encrypted: false,
            encryption_version: None,
        },
        mimetype: mimetype.map(ToOwned::to_owned),
        size: Some(512),
        width: None,
        height: None,
        thumbnail: None,
        document_version: None,
    });
    item
}

fn project_room(canonical: &[TimelineItem]) -> Vec<TimelineItem> {
    let observation = TimelineViewportObservation::default();
    let context = DisplayProjectionContext::for_timeline(&room_key().kind, &observation);
    let mut state = DisplayProjectionState::from_canonical_window(canonical, 0..canonical.len());
    state.reproject(&context);
    state.display_items().to_vec()
}

fn project_thread(canonical: &[TimelineItem]) -> Vec<TimelineItem> {
    let observation = TimelineViewportObservation::default();
    let context = DisplayProjectionContext::for_timeline(&thread_key().kind, &observation);
    let mut state = DisplayProjectionState::from_canonical_window(canonical, 0..canonical.len());
    state.reproject(&context);
    state.display_items().to_vec()
}

fn version_of(items: &[TimelineItem], event_id: &str) -> Option<MarkdownDocumentVersion> {
    items
        .iter()
        .find(|item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id))
        .unwrap_or_else(|| panic!("missing item {event_id}"))
        .media
        .as_ref()
        .and_then(|media| media.document_version.clone())
}

#[test]
fn chains_two_markdown_versions_in_same_thread_including_root() {
    let root = "$root:example.invalid";
    let v2 = "$v2:example.invalid";
    let v3 = "$v3:example.invalid";
    let canonical = vec![
        file_attachment(root, "plan.md", Some("text/markdown"), None, 1_000),
        file_attachment(v2, "plan.md", Some("text/markdown"), Some(root), 2_000),
        file_attachment(
            v3,
            "plan.md",
            Some("application/octet-stream"),
            Some(root),
            3_000,
        ),
    ];

    for projected in [project_thread(&canonical), project_room(&canonical)] {
        assert_eq!(
            version_of(&projected, root),
            Some(MarkdownDocumentVersion {
                version: 1,
                previous_event_id: None,
            })
        );
        assert_eq!(
            version_of(&projected, v2),
            Some(MarkdownDocumentVersion {
                version: 2,
                previous_event_id: Some(root.to_owned()),
            })
        );
        assert_eq!(
            version_of(&projected, v3),
            Some(MarkdownDocumentVersion {
                version: 3,
                previous_event_id: Some(v2.to_owned()),
            })
        );
    }
}

#[test]
fn chains_two_markdown_replies_under_a_plain_text_thread_root() {
    let root = "$text-root:example.invalid";
    let r1 = "$r1:example.invalid";
    let r2 = "$r2:example.invalid";
    let mut root_item = timeline_item(root, Some("Spec discussion"), SENDER, false);
    root_item.timestamp_ms = Some(1_000);
    let canonical = vec![
        root_item,
        file_attachment(
            r1,
            "spec.markdown",
            Some("text/x-markdown"),
            Some(root),
            2_000,
        ),
        file_attachment(r2, "spec.markdown", None, Some(root), 3_000),
    ];

    let projected = project_thread(&canonical);
    assert_eq!(
        version_of(&projected, r1),
        Some(MarkdownDocumentVersion {
            version: 1,
            previous_event_id: None,
        })
    );
    assert_eq!(
        version_of(&projected, r2),
        Some(MarkdownDocumentVersion {
            version: 2,
            previous_event_id: Some(r1.to_owned()),
        })
    );
}

#[test]
fn does_not_chain_non_version_pairs_across_exact_identity_rules() {
    let root = "$thread-a:example.invalid";
    let other_thread = "$thread-b:example.invalid";

    // Case sensitivity: plan.md vs Plan.md in the same thread must not chain.
    let case_mismatch = project_thread(&[
        file_attachment(root, "plan.md", Some("text/markdown"), None, 1_000),
        file_attachment(
            "$case-reply:example.invalid",
            "Plan.md",
            Some("text/markdown"),
            Some(root),
            2_000,
        ),
    ]);
    assert_eq!(version_of(&case_mismatch, root), None);
    assert_eq!(
        version_of(&case_mismatch, "$case-reply:example.invalid"),
        None
    );

    // Path / prefix differences: plan.md vs docs/plan.md or ./plan.md must not chain.
    let prefix_mismatch = project_thread(&[
        file_attachment(root, "plan.md", Some("text/markdown"), None, 1_000),
        file_attachment(
            "$path-reply:example.invalid",
            "docs/plan.md",
            Some("text/markdown"),
            Some(root),
            2_000,
        ),
        file_attachment(
            "$dot-reply:example.invalid",
            "./plan.md",
            Some("text/markdown"),
            Some(root),
            3_000,
        ),
    ]);
    assert_eq!(version_of(&prefix_mismatch, root), None);
    assert_eq!(
        version_of(&prefix_mismatch, "$path-reply:example.invalid"),
        None
    );
    assert_eq!(
        version_of(&prefix_mismatch, "$dot-reply:example.invalid"),
        None
    );

    // Non-.md attachments (txt, pdf, .md dotfile, pdf-mime .md, image) must not chain.
    let mut image_md = file_attachment(
        "$img-2:example.invalid",
        "diagram.md",
        Some("image/png"),
        Some(root),
        6_000,
    );
    image_md.media.as_mut().unwrap().kind = TimelineMediaKind::Image;
    let non_md = project_thread(&[
        file_attachment(
            "$txt-1:example.invalid",
            "notes.txt",
            Some("text/plain"),
            None,
            1_000,
        ),
        file_attachment(
            "$txt-2:example.invalid",
            "notes.txt",
            Some("text/plain"),
            Some("$txt-1:example.invalid"),
            2_000,
        ),
        file_attachment(
            "$pdf-1:example.invalid",
            "plan.md",
            Some("application/pdf"),
            Some(root),
            3_000,
        ),
        file_attachment(
            "$pdf-2:example.invalid",
            "plan.md",
            Some("application/pdf"),
            Some(root),
            4_000,
        ),
        file_attachment(
            "$dot-1:example.invalid",
            ".md",
            Some("text/plain"),
            Some(root),
            5_000,
        ),
        file_attachment(
            "$dot-2:example.invalid",
            ".md",
            Some("text/plain"),
            Some(root),
            5_500,
        ),
        image_md,
    ]);
    for id in [
        "$txt-1:example.invalid",
        "$txt-2:example.invalid",
        "$pdf-1:example.invalid",
        "$pdf-2:example.invalid",
        "$dot-1:example.invalid",
        "$dot-2:example.invalid",
        "$img-2:example.invalid",
    ] {
        assert_eq!(version_of(&non_md, id), None, "{id} must not be chained");
    }

    // Different threads: two top-level room .md messages and replies in two different threads.
    let diff_threads = project_room(&[
        file_attachment(
            "$top-1:example.invalid",
            "plan.md",
            Some("text/markdown"),
            None,
            1_000,
        ),
        file_attachment(
            "$top-2:example.invalid",
            "plan.md",
            Some("text/markdown"),
            None,
            2_000,
        ),
        file_attachment(
            "$rep-a:example.invalid",
            "plan.md",
            Some("text/markdown"),
            Some(root),
            3_000,
        ),
        file_attachment(
            "$rep-b:example.invalid",
            "plan.md",
            Some("text/markdown"),
            Some(other_thread),
            4_000,
        ),
    ]);
    for id in [
        "$top-1:example.invalid",
        "$top-2:example.invalid",
        "$rep-a:example.invalid",
        "$rep-b:example.invalid",
    ] {
        assert_eq!(
            version_of(&diff_threads, id),
            None,
            "{id} must not chain across threads"
        );
    }

    // Edited (not re-attached) message stays unversioned on its own, and does not
    // inflate the version number when a real second attachment arrives.
    let mut edited_lone = file_attachment(root, "plan.md", Some("text/markdown"), None, 1_000);
    edited_lone.is_edited = true;
    let edited_only = project_thread(std::slice::from_ref(&edited_lone));
    assert_eq!(version_of(&edited_only, root), None);

    let edited_then_v2 = project_thread(&[
        edited_lone,
        file_attachment(
            "$v2:example.invalid",
            "plan.md",
            Some("text/markdown"),
            Some(root),
            2_000,
        ),
    ]);
    assert_eq!(
        version_of(&edited_then_v2, root),
        Some(MarkdownDocumentVersion {
            version: 1,
            previous_event_id: None,
        })
    );
    assert_eq!(
        version_of(&edited_then_v2, "$v2:example.invalid"),
        Some(MarkdownDocumentVersion {
            version: 2,
            previous_event_id: Some(root.to_owned()),
        })
    );
}

#[test]
fn skips_redacted_hidden_and_pending_items_in_version_chains() {
    let root = "$root:example.invalid";
    let mut redacted_v2 = file_attachment(
        "$redacted:example.invalid",
        "plan.md",
        Some("text/markdown"),
        Some(root),
        2_000,
    );
    redacted_v2.is_redacted = true;
    let mut hidden_v2 = file_attachment(
        "$hidden:example.invalid",
        "plan.md",
        Some("text/markdown"),
        Some(root),
        2_250,
    );
    hidden_v2.is_hidden = true;
    let mut pending = file_attachment(
        "$ignored",
        "plan.md",
        Some("text/markdown"),
        Some(root),
        2_500,
    );
    pending.id = TimelineItemId::Transaction {
        transaction_id: "txn-1".to_owned(),
    };
    let live_v2 = file_attachment(
        "$live-v2:example.invalid",
        "plan.md",
        Some("text/markdown"),
        Some(root),
        3_000,
    );

    let projected = project_thread(&[
        file_attachment(root, "plan.md", Some("text/markdown"), None, 1_000),
        redacted_v2,
        hidden_v2,
        pending,
        live_v2,
    ]);
    assert_eq!(
        version_of(&projected, root),
        Some(MarkdownDocumentVersion {
            version: 1,
            previous_event_id: None,
        })
    );
    assert_eq!(version_of(&projected, "$redacted:example.invalid"), None);
    assert_eq!(version_of(&projected, "$hidden:example.invalid"), None);
    assert_eq!(
        projected
            .iter()
            .find(|item| matches!(
                &item.id,
                TimelineItemId::Transaction { transaction_id } if transaction_id == "txn-1"
            ))
            .expect("missing pending item")
            .media
            .as_ref()
            .and_then(|media| media.document_version.clone()),
        None
    );
    assert_eq!(
        version_of(&projected, "$live-v2:example.invalid"),
        Some(MarkdownDocumentVersion {
            version: 2,
            previous_event_id: Some(root.to_owned()),
        })
    );
}
