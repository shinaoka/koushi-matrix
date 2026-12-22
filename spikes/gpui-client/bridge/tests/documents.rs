//! A Markdown attachment as a document: uploaded, opened and compared with a
//! second version, against the disposable local homeserver. Run like
//! `features.rs` (see there).

mod common;

use std::{sync::mpsc, time::Duration};

use common::{Client, Draft, TempDir, fresh_viewer};
use koushi_gpui_bridge::{
    documents::{DocumentFailure, MARKDOWN_QUOTE_MAX_CHARS, format_markdown_block_quote},
    protocol::{TimelineItemId, TimelineKey},
};

fn stage(client: &mut Client, key: &TimelineKey, id: &str, path: std::path::PathBuf) {
    use koushi_gpui_bridge::drafts::composer_target;
    let drafts = client.bridge.drafts().unwrap();
    let mut done = drafts.stage_files(
        composer_target(key).unwrap(),
        0,
        vec![(id.to_owned(), path)],
        Vec::new(),
        None,
    );
    let mut staged = false;
    client.until("file staged", |_, _| {
        if !staged {
            if let Ok(Some(result)) = done.try_recv() {
                assert_eq!(result, Ok(()));
                staged = true;
            }
        }
        staged
    });
    client.until("file prepared", |_, state| {
        state.timeline.staged_uploads.len() == 1
            && koushi_gpui_bridge::state::staged_uploads_are_sendable(
                &state.timeline.staged_uploads,
            )
    });
}

/// Sends the staged file and returns the event of its row, the `ordinal`th
/// one named `name`.
fn send(client: &mut Client, key: &TimelineKey, name: &str, ordinal: usize) -> String {
    let draft = Draft::open(client, key);
    let mut sent = draft.lease.send_staged(None, Vec::new());
    client.until("send accepted", |_, _| match sent.try_recv() {
        Ok(Some(result)) => {
            assert!(result.is_ok(), "send refused: {result:?}");
            true
        }
        _ => false,
    });
    let find = |client: &Client| {
        let mut rows = client.items(key).iter().filter(|item| {
            item.media.as_ref().is_some_and(|m| m.filename == name)
                && matches!(item.id, TimelineItemId::Event { .. })
        });
        rows.nth(ordinal).map(|item| match &item.id {
            TimelineItemId::Event { event_id } => event_id.clone(),
            _ => unreachable!(),
        })
    };
    client.until("the file is a row", |client, _| find(client).is_some());
    client.until("staging is empty", |_, state| {
        state.timeline.staged_uploads.is_empty()
    });
    find(client).unwrap()
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn upload_open_and_compare_markdown_documents() {
    let dir = TempDir::new("document");
    let mut client = Client::start(&dir.0);
    let login = fresh_viewer("document");
    let (state, _) = client.sign_in_new(&login);
    // The room keeps the files of earlier runs.
    let name = format!("plan-{}.md", login.username);
    let key = client.open(&state, "General");
    client.until("room loaded", |client, _| client.views[&key].model.loaded);

    let first = "# Plan\n\nIntro paragraph.\n\n## Steps\n\nDo the first thing.\n";
    let second = "# Plan\n\nIntro paragraph.\n\n## Steps\n\nDo the second thing.\n";
    let path = dir.0.join(&name);
    std::fs::write(&path, first).unwrap();
    stage(&mut client, &key, "a", path.clone());
    let previous = send(&mut client, &key, &name, 0);
    std::fs::write(&path, second).unwrap();
    stage(&mut client, &key, "b", path.clone());
    let current = send(&mut client, &key, &name, 1);
    let room = key.room_id().to_owned();

    // Open: Core's rendering has the headings and the quotable blocks.
    let (tx, rx) = mpsc::channel();
    client
        .bridge
        .fetch_document(room.clone(), current.clone(), move |r| {
            let _ = tx.send(r);
        });
    let document = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("fetch finished")
        .expect("document rendered");
    assert!(
        document
            .rendered
            .formatted
            .html
            .contains("<h1 id=\"md-h0\">Plan")
    );
    assert!(
        document
            .rendered
            .formatted
            .html
            .contains("<h2 id=\"md-h1\">Steps")
    );
    assert_eq!(document.source, second);
    let block = document
        .rendered
        .blocks
        .iter()
        .find(|block| block.quote_text.contains("second thing"))
        .expect("the paragraph is quotable");
    assert_eq!(block.heading_path, ["Plan", "Steps"]);
    let quote = format_markdown_block_quote("plan.md", &block.heading_path, &block.quote_text)
        .expect("quote");
    assert_eq!(
        quote,
        "> plan.md — Plan › Steps\n> Do the second thing.\n\n"
    );
    assert!(block.quote_text.chars().count() <= MARKDOWN_QUOTE_MAX_CHARS);

    // Compare: one line changed.
    let (tx, rx) = mpsc::channel();
    client
        .bridge
        .fetch_document_diff(room.clone(), previous, current, move |r| {
            let _ = tx.send(r);
        });
    let diff = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("diff finished")
        .expect("diff computed");
    assert_eq!((diff.added_lines, diff.removed_lines), (1, 1));

    // A file that is not there is a failure, not a crash.
    let (tx, rx) = mpsc::channel();
    client
        .bridge
        .fetch_document(room, "$missing:example.invalid".into(), move |r| {
            let _ = tx.send(r);
        });
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(30)).unwrap(),
        Err(DocumentFailure::Fetch(_))
    ));
    client.bridge.shutdown();
}
