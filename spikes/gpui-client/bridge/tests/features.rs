//! Feature checks of the bridge against the disposable local homeserver. Each
//! test signs in its own fresh viewer. Run them all with
//!
//!   node scripts/sandbox.mjs serve --root=ROOT          # leave running
//!   KOUSHI_GPUI_SANDBOX=ROOT cargo test -p koushi-gpui-bridge -- --include-ignored

mod common;

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use common::{Client, Draft, TempDir, fresh_viewer, member_ids, png};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, AppCommand, CoreCommand, DirectMessageMissingPolicy, PaginationDirection,
        PaginationState, RoomCommand, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
        TimelineKind, TimelineMediaKind, TimelineMessageKind, TimelineSendState,
        command::SetAvatarRequest,
    },
    state::{
        AppState, ComposerDocument, ProfileUpdateState, RoomManagementOperationState,
        RoomSettingChange, SessionState, StagedUploadKind, StagedUploadPreparation,
        ThreadOpenIntent, ThreadPaneState,
    },
};

/// Signs in a fresh viewer and opens a room, ready to send.
fn start(tag: &str, room: &str) -> (Client, TempDir, AppState, TimelineKey) {
    let dir = TempDir::new(tag);
    let mut client = Client::start(&dir.0);
    let (state, _) = client.sign_in_new(&fresh_viewer(tag));
    let key = client.open(&state, room);
    client.until("room loaded", |client, _| client.views[&key].model.loaded);
    (client, dir, state, key)
}

fn my_id(state: &AppState) -> String {
    match &state.session {
        SessionState::Ready(info) => info.user_id.clone(),
        _ => panic!("not signed in"),
    }
}

/// A conversation of these two alone, open on both sides. A test that sends a
/// lot would push the seeded messages out of everyone's window otherwise.
fn conversation(client: &mut Client, other: &mut Client) -> (TimelineKey, TimelineKey) {
    let peer = my_id(&other.bridge.snapshot());
    client.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::StartDirectMessage {
            request_id,
            user_id: peer.clone(),
            missing: DirectMessageMissingPolicy::Create,
        })
    });
    let with = |state: &AppState, user: &str| {
        let mut rooms = state.rooms.iter();
        rooms
            .find(|room| room.dm_user_ids.iter().any(|id| id == user))
            .map(|room| room.room_id.clone())
    };
    let state = client.until("conversation made", |_, state| with(state, &peer).is_some());
    let room = with(&state, &peer).unwrap();
    let key = client.open_id(&state, &room);
    client.until("conversation open", |client, _| {
        client.views[&key].model.loaded
    });
    other.until("invited by the peer", |_, state| {
        state.invites.iter().any(|invite| invite.room_id == room)
    });
    other.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::AcceptInvite {
            request_id,
            room_id: room.clone(),
        })
    });
    let state = other.until("the peer joined", |_, state| {
        state.rooms.iter().any(|r| r.room_id == room)
    });
    let other_key = other.open_id(&state, &room);
    other.until("conversation open for the peer", |other, _| {
        other.views[&other_key].model.loaded
    });
    client.until("both are in", |_, state| {
        let mut rooms = state.rooms.iter();
        rooms.any(|r| r.room_id == room && r.joined_members >= 2)
    });
    (key, other_key)
}

fn event_id(item: &TimelineItem) -> String {
    match &item.id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        _ => panic!("not an event"),
    }
}

/// The result of a composer submission or upload, read without blocking.
struct Handed(
    futures_channel::oneshot::Receiver<Result<(), koushi_gpui_bridge::drafts::SendFailure>>,
    bool,
);

impl Handed {
    fn new(
        rx: futures_channel::oneshot::Receiver<Result<(), koushi_gpui_bridge::drafts::SendFailure>>,
    ) -> Self {
        Self(rx, false)
    }

    /// True once Core accepted the command.
    fn accepted(&mut self) -> bool {
        if !self.1 {
            match self.0.try_recv() {
                Ok(Some(result)) => {
                    assert_eq!(result, Ok(()));
                    self.1 = true;
                }
                Ok(None) => {}
                Err(_) => panic!("submission dropped"),
            }
        }
        self.1
    }
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn send_reply_edit_react_and_redact() {
    let (mut client, _dir, state, key) = start("msg", "General");
    let me = my_id(&state);
    let mut draft = Draft::open(&mut client, &key);

    // Send through the composer's submit path.
    // The room is shared by every viewer of the sandbox: bodies must be ours.
    let who = me.split(':').next().unwrap().trim_start_matches('@');
    let first = format!("First message from the bridge test {who}");
    let first = first.as_str();
    let mut rx = Handed::new(draft.submit(&client, first, None));
    client.until("sent", |client, _| {
        // What may be done with it can arrive a moment after the message.
        rx.accepted()
            && client
                .sent(&key, first)
                .is_some_and(|(item, _)| item.can_edit)
    });
    let (item, first_id) = client.sent(&key, first).unwrap();
    assert_eq!(item.sender.as_deref(), Some(me.as_str()));
    assert_eq!(item.message_kind, TimelineMessageKind::Text);
    assert!(item.can_edit && item.can_redact && item.can_react);
    assert!(!item.is_edited && !item.is_redacted);
    assert_eq!(item.in_reply_to_event_id, None);
    assert!(item.reactions.is_empty());
    client.until("draft cleared", |_, state| draft.stored(state).is_none());

    // Reply.
    let reply = format!("A reply from the bridge test {who}");
    let reply = reply.as_str();
    let mut rx = Handed::new(draft.submit(&client, reply, Some(first_id.clone())));
    client.until("reply sent", |client, _| {
        rx.accepted() && client.sent(&key, reply).is_some()
    });
    let (item, reply_id) = client.sent(&key, reply).unwrap();
    assert_eq!(
        item.in_reply_to_event_id.as_deref(),
        Some(first_id.as_str())
    );
    let quote = item
        .reply_quote
        .as_ref()
        .expect("a reply carries its quote");
    assert!(!format!("{quote:?}").is_empty());

    // Edit.
    let edited = format!("First message, edited {who}");
    let edited = edited.as_str();
    client.bridge.edit_message(
        key.clone(),
        first_id.clone(),
        ComposerDocument::from_plain_text(edited),
    );
    client.until("edited", |client, _| {
        client
            .item_by_event(&key, &first_id)
            .is_some_and(|item| item.body.as_deref() == Some(edited) && item.is_edited)
    });
    assert!(
        client.by_body(&key, first).is_none(),
        "the old text is gone"
    );

    // React and un-react.
    let thumbs = "👍";
    client.timeline_command(|request_id| TimelineCommand::SendReaction {
        request_id,
        key: key.clone(),
        event_id: first_id.clone(),
        reaction_key: thumbs.to_owned(),
    });
    client.until("reacted", |client, _| {
        client.item_by_event(&key, &first_id).is_some_and(|item| {
            item.reactions
                .iter()
                .any(|g| g.key == thumbs && g.count == 1 && g.reacted_by_me)
        })
    });
    // The reaction's own event id is what un-reacting needs; the row code
    // sends a second reaction instead when it is missing.
    let mut mine = None;
    client.until("the reaction has an event id", |client, _| {
        mine = client
            .item_by_event(&key, &first_id)
            .and_then(|item| item.reactions.iter().find(|g| g.key == thumbs))
            .and_then(|group| group.my_reaction_event_id.clone());
        mine.is_some()
    });
    let mine = mine.unwrap();
    client.timeline_command(|request_id| TimelineCommand::RedactReaction {
        request_id,
        key: key.clone(),
        event_id: first_id.clone(),
        reaction_key: thumbs.to_owned(),
        reaction_event_id: mine,
    });
    client.until("un-reacted", |client, _| {
        client
            .item_by_event(&key, &first_id)
            .is_some_and(|item| item.reactions.iter().all(|g| g.key != thumbs))
    });

    // Redact the reply.
    client.timeline_command(|request_id| TimelineCommand::Redact {
        request_id,
        key: key.clone(),
        event_id: reply_id.clone(),
    });
    client.until("redacted", |client, _| {
        client
            .item_by_event(&key, &reply_id)
            .is_none_or(|item| item.is_redacted)
    });
    if let Some(item) = client.item_by_event(&key, &reply_id) {
        assert!(item.is_redacted);
        assert_ne!(
            item.body.as_deref(),
            Some(reply),
            "redacted text must not stay"
        );
    }
    // The edited message is untouched by the redaction of its reply.
    assert!(client.item_by_event(&key, &first_id).is_some());
    client.bridge.shutdown();
}

/// Where a thread open spends its time, measured the way the GUI opens one:
/// `OpenThread`, then a replay subscription once the pane state is `Open`.
struct OpenTimes {
    pane_open: Duration,
    loaded: Duration,
    all_replies: Duration,
}

fn open_thread(
    client: &mut Client,
    state: &AppState,
    room_id: &str,
    root: &str,
    replies: usize,
) -> (TimelineKey, OpenTimes) {
    let key = TimelineKey {
        account_key: koushi_gpui_bridge::account_key(state).unwrap(),
        kind: TimelineKind::Thread {
            room_id: room_id.to_owned(),
            root_event_id: root.to_owned(),
        },
    };
    client.follow(&key);
    let start = Instant::now();
    let (room, root_id) = (room_id.to_owned(), root.to_owned());
    client.bridge.send(|request_id| {
        CoreCommand::App(AppCommand::OpenThread {
            request_id,
            room_id: room,
            root_event_id: root_id,
            intent: ThreadOpenIntent::ExistingThread,
        })
    });
    let (mut pane_open, mut loaded, mut all) = (None, None, None);
    let mut seen = (0usize, 0usize);
    let done = client.try_until("thread open", Duration::from_secs(30), |client, state| {
        if pane_open.is_none() && matches!(state.thread, ThreadPaneState::Open { .. }) {
            pane_open = Some(start.elapsed());
            // What a freshly drawn timeline view does.
            client.bridge.subscribe(key.clone());
        }
        let view = &client.views[&key];
        if loaded.is_none() && view.model.loaded {
            loaded = Some(start.elapsed());
        }
        // Core shows a partly cached thread at once; the view asks for the rest
        // while its window is not full.
        if view.model.loaded && view.model.back == PaginationState::Idle {
            client
                .bridge
                .paginate(key.clone(), PaginationDirection::Backward);
        }
        let count = view
            .model
            .items
            .iter()
            .filter(|item| {
                item.thread_root.is_some() && (item.body.is_some() || item.media.is_some())
            })
            .count();
        seen = (count, view.model.items.len());
        if all.is_none() && count >= replies {
            all = Some(start.elapsed());
        }
        assert!(
            !matches!(state.thread, ThreadPaneState::Failed { .. }),
            "thread failed to open"
        );
        all.is_some() && pane_open.is_some()
    });
    assert!(
        done.is_some(),
        "thread did not open: pane open {}, loaded {}, {} of {replies} replies among {} rows",
        pane_open.is_some(),
        loaded.is_some(),
        seen.0,
        seen.1
    );
    let times = OpenTimes {
        pane_open: pane_open.unwrap(),
        loaded: loaded.unwrap(),
        all_replies: all.unwrap(),
    };
    (key, times)
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn open_a_thread_read_and_reply() {
    let (mut client, _dir, state, room_key) = start("thread", "General");
    // The summary is filled in a moment after the root row appears.
    client.until("thread root with its summary", |client, _| {
        client
            .by_body(&room_key, "Thread root: shall we discuss this in a thread?")
            .and_then(|item| item.thread_summary.as_ref())
            .is_some_and(|summary| summary.reply_count >= 5)
    });
    let root_item = client
        .by_body(&room_key, "Thread root: shall we discuss this in a thread?")
        .unwrap()
        .clone();
    // Earlier runs against the same sandbox may have added replies.
    let before = root_item.thread_summary.as_ref().unwrap().reply_count;
    assert!(
        before >= 5,
        "summary of the thread root counts {before} replies"
    );
    let root = event_id(&root_item);
    let room_id = room_key.room_id().to_owned();

    let (key, first) = open_thread(&mut client, &state, &room_id, &root, before as usize);
    eprintln!(
        "first open: pane Open after {} ms, rows loaded after {} ms, all replies after {} ms",
        first.pane_open.as_millis(),
        first.loaded.as_millis(),
        first.all_replies.as_millis()
    );
    let bodies: Vec<_> = client
        .items(&key)
        .iter()
        .filter(|item| item.thread_root.is_some())
        .filter_map(|item| item.body.clone())
        .collect();
    for n in [1, 2, 4, 5] {
        assert!(bodies.contains(&format!("Thread reply {n}")), "reply {n}");
    }
    // Tests run side by side may have replied since the summary was read. Not
    // every reply has a text: some are files.
    let replies = client
        .items(&key)
        .iter()
        .filter(|item| item.thread_root.is_some())
        .count();
    assert!(replies >= before as usize, "{replies} of {before}");

    // Reply inside the thread through the composer.
    let mut draft = Draft::open(&mut client, &key);
    let text = format!("A reply sent into the thread {}", my_id(&state));
    let text = text.as_str();
    let mut rx = Handed::new(draft.submit(&client, text, None));
    client.until("thread reply sent", |client, _| {
        rx.accepted() && client.sent(&key, text).is_some()
    });
    let (item, _) = client.sent(&key, text).unwrap();
    assert_eq!(item.thread_root.as_deref(), Some(root.as_str()));
    client.until("summary counts the reply", |client, _| {
        client
            .item_by_event(&room_key, &root)
            .and_then(|item| item.thread_summary.as_ref())
            .is_some_and(|summary| summary.reply_count > before)
    });
    // Core projects thread replies into the room timeline too, marked with
    // their thread; the root's summary is what links the two.
    if let Some(row) = client.by_body(&room_key, text) {
        assert_eq!(row.thread_root.as_deref(), Some(root.as_str()));
    }

    // Close, then open again.
    drop(draft);
    client
        .bridge
        .send(|request_id| CoreCommand::App(AppCommand::CloseThread { request_id }));
    client.until("thread closed", |_, state| {
        matches!(state.thread, ThreadPaneState::Closed)
    });
    let (_, second) = open_thread(&mut client, &state, &room_id, &root, before as usize + 1);
    eprintln!(
        "second open: pane Open after {} ms, rows loaded after {} ms, all replies after {} ms",
        second.pane_open.as_millis(),
        second.loaded.as_millis(),
        second.all_replies.as_millis()
    );
    client.bridge.shutdown();
}

/// The first open of a thread takes about three seconds on loopback and almost
/// nothing the second time: with an empty thread cache the SDK waits for a
/// pagination token that only a sync can deliver, and gives up after its
/// fixed 3 s (`DEFAULT_WAIT_FOR_TOKEN_DURATION` in the vendored matrix-sdk's
/// `event_cache/caches/pagination.rs`).
#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn the_first_thread_open_is_prompt() {
    let (mut client, _dir, state, room_key) = start("latency", "General");
    client.until("thread root in the room", |client, _| {
        client
            .by_body(&room_key, "Thread root: shall we discuss this in a thread?")
            .is_some()
    });
    let root = event_id(
        client
            .by_body(&room_key, "Thread root: shall we discuss this in a thread?")
            .unwrap(),
    );
    let (_, first) = open_thread(&mut client, &state, room_key.room_id(), &root, 5);
    assert!(
        // Far below the 3 s wait, with room for a busy machine.
        first.all_replies < Duration::from_secs(2),
        "the first open took {} ms",
        first.all_replies.as_millis()
    );
    client.bridge.shutdown();
}

/// Stages `files` in the room's composer and waits until Core has prepared
/// them all.
fn stage(client: &mut Client, key: &TimelineKey, files: Vec<(&str, std::path::PathBuf)>) {
    use koushi_gpui_bridge::drafts::composer_target;
    let drafts = client.bridge.drafts().unwrap();
    let count = files.len();
    let files = files
        .into_iter()
        .map(|(id, path)| (id.to_owned(), path))
        .collect();
    let mut done = drafts.stage_files(composer_target(key).unwrap(), 0, files, Vec::new(), None);
    let mut staged = false;
    client.until("files staged", |_, _| {
        if !staged {
            match done.try_recv() {
                Ok(Some(result)) => {
                    assert_eq!(result, Ok(()));
                    staged = true;
                }
                Ok(None) => {}
                Err(_) => panic!("staging dropped"),
            }
        }
        staged
    });
    client.until("files prepared", |_, state| {
        state.timeline.staged_uploads.len() == count
            && koushi_gpui_bridge::state::staged_uploads_are_sendable(
                &state.timeline.staged_uploads,
            )
    });
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn upload_an_image_and_a_file_and_download_them() {
    let (mut client, dir, state, key) = start("upload", "General");
    let image = png(64, 48);
    let text = b"Plain text attachment for the bridge test.\n".to_vec();
    let image_path = dir.0.join("gradient.png");
    let text_path = dir.0.join("notes.txt");
    std::fs::write(&image_path, &image).unwrap();
    std::fs::write(&text_path, &text).unwrap();

    stage(&mut client, &key, vec![("a", image_path), ("b", text_path)]);
    // The picture is a picture to Core, and its bytes can be shown.
    let item = client.bridge.snapshot().timeline.staged_uploads[0].clone();
    assert!(
        matches!(item.kind, StagedUploadKind::Image { .. }),
        "{:?}",
        item.kind
    );
    let StagedUploadPreparation::Ready { variants, .. } = &item.preparation else {
        panic!("not prepared");
    };
    let mut preview = client.bridge.drafts().unwrap().staged_preview(
        koushi_gpui_bridge::drafts::composer_target(&key).unwrap(),
        item.staged_id.clone(),
        variants[0].variant_id.clone(),
    );
    client.until("preview of the picture", |_, _| match preview.try_recv() {
        Ok(Some(bytes)) => {
            assert!(bytes.is_some_and(|b| !b.is_empty()), "no preview");
            true
        }
        _ => false,
    });
    let draft = Draft::open(&mut client, &key);
    let mut sent = draft.lease.send_staged(None, Vec::new());
    let media = |client: &Client, name: &str| {
        client
            .items(&key)
            .iter()
            .find(|item| item.media.as_ref().is_some_and(|m| m.filename == name))
            .cloned()
    };
    client.until("send accepted", |_, _| match sent.try_recv() {
        Ok(Some(result)) => {
            assert!(result.is_ok(), "send refused: {result:?}");
            true
        }
        _ => false,
    });
    client.until("both uploads are rows", |client, _| {
        [("gradient.png"), ("notes.txt")].iter().all(|name| {
            media(client, name).is_some_and(|item| matches!(item.id, TimelineItemId::Event { .. }))
        })
    });
    client.until("staging is empty after the send", |_, state| {
        state.timeline.staged_uploads.is_empty()
    });

    let image_item = media(&client, "gradient.png").unwrap();
    let info = image_item.media.as_ref().unwrap();
    assert_eq!(info.kind, TimelineMediaKind::Image);
    // Core's staging path may leave the dimensions out of the event info; when
    // it states them they must be right.
    if let (Some(width), Some(height)) = (info.width, info.height) {
        assert_eq!((width, height), (64, 48));
    }
    assert_eq!(info.size, Some(image.len() as u64));
    assert_eq!(info.mimetype.as_deref(), Some("image/png"));
    assert!(matches!(
        image_item.send_state,
        None | Some(TimelineSendState::Sent)
    ));
    let file_item = media(&client, "notes.txt").unwrap();
    let info = file_item.media.as_ref().unwrap();
    assert_eq!(info.kind, TimelineMediaKind::File);
    assert_eq!(info.size, Some(text.len() as u64));
    assert!(
        info.mimetype
            .as_deref()
            .is_some_and(|m| m.starts_with("text/plain"))
    );

    for (item, expected) in [(&image_item, &image), (&file_item, &text)] {
        let (tx, rx) = mpsc::channel();
        client.bridge.fetch_attachment(
            key.room_id().to_owned(),
            event_id(item),
            false,
            move |result| {
                let _ = tx.send(result.map(|f| (std::fs::read(&f.path).unwrap(), f.size_bytes)));
            },
        );
        let fetched = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("fetch finished")
            .expect("fetch succeeded");
        assert_eq!(fetched.1, expected.len() as u64);
        assert!(fetched.0 == *expected, "downloaded bytes differ");
    }
    let _ = state;
    client.bridge.shutdown();
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn accept_an_invitation_and_start_a_direct_message() {
    let dir = TempDir::new("invite");
    let mut client = Client::start(&dir.0);
    let (state, _) = client.sign_in_new(&fresh_viewer("invite"));
    let invite = state
        .invites
        .iter()
        .find(|invite| invite.display_name == "Pending invitation")
        .expect("the seeded invitation")
        .room_id
        .clone();
    assert!(state.rooms.iter().all(|room| room.room_id != invite));

    client.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::AcceptInvite {
            request_id,
            room_id: invite.clone(),
        })
    });
    let state = client.until("invitation accepted", |_, state| {
        state.rooms.iter().any(|room| room.room_id == invite)
            && state.invites.iter().all(|i| i.room_id != invite)
    });
    let rooms_before = state.rooms.len();
    let opened = Instant::now();
    let key = client.open_id(&state, &invite);
    client.until("accepted room loaded", |client, _| {
        client.views[&key].model.loaded
    });
    let open_time = opened.elapsed();
    client.say(&key, "Hello from the new member");
    client.until("can send into the accepted room", |client, _| {
        client.sent(&key, "Hello from the new member").is_some()
    });

    // A direct message with someone not yet talked to makes one room.
    let members = member_ids();
    let start_dm = |client: &Client, user: &str| {
        let user = user.to_owned();
        client.bridge.send(|request_id| {
            CoreCommand::Room(RoomCommand::StartDirectMessage {
                request_id,
                user_id: user,
                missing: DirectMessageMissingPolicy::Create,
            })
        });
    };
    start_dm(&client, &members[1]);
    let state = client.until("new direct message listed", |_, state| {
        state
            .rooms
            .iter()
            .any(|room| room.is_dm && room.dm_user_ids.contains(&members[1]))
    });
    let dms = state.rooms.iter().filter(|room| room.is_dm).count();
    assert_eq!(state.rooms.len(), rooms_before + 1);

    // Asking again, or for the seeded direct message, reuses what exists.
    start_dm(&client, &members[1]);
    start_dm(&client, &members[0]);
    std::thread::sleep(Duration::from_secs(4));
    client.pump();
    let state = client.bridge.snapshot();
    assert_eq!(state.rooms.iter().filter(|room| room.is_dm).count(), dms);
    assert_eq!(state.rooms.len(), rooms_before + 1);
    // Last, so that its failure does not hide the checks above.
    assert!(
        open_time < Duration::from_secs(1),
        "the room just joined took {} ms to show its first rows",
        open_time.as_millis()
    );
    client.bridge.shutdown();
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn drafts_survive_a_restart() {
    let (mut client, dir, state, key) = start("drafts", "General");
    let (room_id, text) = (key.room_id().to_owned(), "Half-written thought 下書き");
    let mut draft = Draft::open(&mut client, &key);
    draft.write(&client, text);
    client.until("room draft stored", |_, state| {
        draft.stored(state).as_deref() == Some(text)
    });

    // A thread draft too.
    client.until("thread root", |client, _| {
        client
            .by_body(&key, "Thread root: shall we discuss this in a thread?")
            .is_some()
    });
    let root = event_id(
        client
            .by_body(&key, "Thread root: shall we discuss this in a thread?")
            .unwrap(),
    );
    let (thread_key, _) = open_thread(&mut client, &state, &room_id, &root, 5);
    let mut thread_draft = Draft::open(&mut client, &thread_key);
    thread_draft.write(&client, "Half-written reply");
    client.until("thread draft stored", |_, state| {
        thread_draft.stored(state).as_deref() == Some("Half-written reply")
    });
    thread_draft.lease.close(None);
    draft.lease.close(None);
    // Let the closing writes reach Core's store before it stops.
    std::thread::sleep(Duration::from_millis(500));
    client.bridge.shutdown();
    drop(client);

    let mut client = Client::start(&dir.0);
    client.bridge.restore_last_session();
    client.until("restored", |_, state| {
        matches!(state.session, SessionState::Ready(_)) && state.rooms.len() >= 4
    });
    let state = client.until("drafts restored", |_, state| {
        state.composer_drafts.rooms.contains_key(&room_id)
            && state
                .composer_drafts
                .threads
                .get(&room_id)
                .is_some_and(|threads| threads.contains_key(&root))
    });
    assert_eq!(state.composer_drafts.rooms[&room_id].plain_body(), text);
    assert_eq!(
        state.composer_drafts.threads[&room_id][&root].plain_body(),
        "Half-written reply"
    );
    client.bridge.shutdown();
}

/// Files staged with a caption each reach the other member of the room as
/// two captioned uploads; cancelling the staging sends nothing and leaves
/// nothing staged.
#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn staged_files_with_captions_reach_the_other_user_and_cancel_leaves_nothing() {
    let (mut client, dir, _state, _) = start("stage-a", "General");
    let other_dir = TempDir::new("stage-b");
    let mut other = Client::start(&other_dir.0);
    other.sign_in_new(&fresh_viewer("stage-b"));
    let (key, other_key) = conversation(&mut client, &mut other);

    // Names of this run only: the room keeps what earlier runs sent.
    let run = std::process::id();
    let (one, two) = (format!("one-{run}.png"), format!("two-{run}.txt"));
    let (first, second) = (dir.0.join(&one), dir.0.join(&two));
    std::fs::write(&first, png(32, 24)).unwrap();
    std::fs::write(&second, b"second file\n").unwrap();
    let target = koushi_gpui_bridge::drafts::composer_target(&key).unwrap();

    // Cancel: stage, then clear. Nothing is sent and nothing stays staged.
    stage(
        &mut client,
        &key,
        vec![("c1", first.clone()), ("c2", second.clone())],
    );
    client
        .bridge
        .drafts()
        .unwrap()
        .clear_staging(target.clone());
    client.until("staging cleared", |_, state| {
        state.timeline.staged_uploads.is_empty()
    });
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_secs(2) {
        other.pump();
        client.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !other.items(&other_key).iter().any(|item| item
            .media
            .as_ref()
            .is_some_and(|m| m.filename == one || m.filename == two)),
        "a cancelled upload must not be sent"
    );

    // Many events pass while nothing is staged. Staging attaches its own
    // connection when it has a file, so none of them is waiting for it.
    for n in 0..40 {
        let text = format!("burst {n}");
        client.say(&key, &text);
        client.until("the message arrived", |client, _| client.has(&key, &text));
        other.pump();
    }

    // The same ids can be staged again, so the cancel left no state behind.
    stage(&mut client, &key, vec![("c1", first), ("c2", second)]);
    let captions = vec![
        (
            "c1".to_owned(),
            Some(ComposerDocument::from_plain_text("The first picture")),
        ),
        (
            "c2".to_owned(),
            Some(ComposerDocument::from_plain_text("The second file")),
        ),
    ];
    let draft = Draft::open(&mut client, &key);
    let mut sent = draft.lease.send_staged(None, captions);
    client.until("send accepted", |_, _| match sent.try_recv() {
        Ok(Some(result)) => {
            assert!(result.is_ok(), "send refused: {result:?}");
            true
        }
        _ => false,
    });
    for (name, caption) in [(&one, "The first picture"), (&two, "The second file")] {
        other.until("the upload reaches the other user", |other, _| {
            other.items(&other_key).iter().any(|item| {
                item.media.as_ref().is_some_and(|m| m.filename == *name)
                    && item.body.as_deref() == Some(caption)
            })
        });
    }
    client.until("staging is empty after the send", |_, state| {
        state.timeline.staged_uploads.is_empty()
    });
    other.bridge.shutdown();
    client.bridge.shutdown();
}

/// The usual upload: a picture made smaller, no captions, and words typed in
/// the message box. The send ends, and the words are still there to send.
#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn files_without_captions_are_sent_beside_a_half_written_message() {
    use koushi_gpui_bridge::state::{StagedUploadOutputSelection, StagedUploadResizeChoice};
    let (mut client, dir, _state, key) = start("stage-plain", "General");
    let (first, second) = (dir.0.join("plain.png"), dir.0.join("plain.txt"));
    std::fs::write(&first, png(64, 48)).unwrap();
    std::fs::write(&second, b"second file\n").unwrap();
    stage(&mut client, &key, vec![("c1", first), ("c2", second)]);
    let drafts = client.bridge.drafts().unwrap();
    drafts.select_staged_output(
        koushi_gpui_bridge::drafts::composer_target(&key).unwrap(),
        "c1".into(),
        StagedUploadOutputSelection {
            resize: StagedUploadResizeChoice::Half,
            ..Default::default()
        },
    );
    client.until("the smaller picture is ready", |_, state| {
        let items = &state.timeline.staged_uploads;
        matches!(
            &items[0].preparation,
            StagedUploadPreparation::Ready { selected, pending: None, .. }
                if selected.resize == StagedUploadResizeChoice::Half
        )
    });
    let mut draft = Draft::open(&mut client, &key);
    draft.write(&client, "half-written");
    client.until("the words are stored", |_, state| {
        draft.stored(state).as_deref() == Some("half-written")
    });
    // Nothing else happens in the room: Core announces a step only when it
    // changes the state, so a step that changes nothing would never end.
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_secs(3) {
        client.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    let words = Some(ComposerDocument::from_plain_text("half-written"));
    let captions = vec![("c1".to_owned(), None), ("c2".to_owned(), None)];
    let mut sent = draft.lease.send_staged(words, captions);
    client.until("send accepted", |_, _| match sent.try_recv() {
        Ok(Some(result)) => {
            assert_eq!(result, Ok(false), "the words are not a caption here");
            true
        }
        _ => false,
    });
    client.until("staging is empty after the send", |_, state| {
        state.timeline.staged_uploads.is_empty()
    });
    client.bridge.shutdown();
}

#[test]
#[ignore = "needs scripts/sandbox.mjs"]
fn pictures_of_a_room_and_of_the_account_are_set_and_removed() {
    let dir = TempDir::new("pictures");
    let mut me = Client::start(&dir.0);
    me.sign_in_new(&fresh_viewer("pictures"));
    let peer_dir = TempDir::new("pictures-peer");
    let mut peer = Client::start(&peer_dir.0);
    peer.sign_in_new(&fresh_viewer("pictures-peer"));
    let (key, _) = conversation(&mut me, &mut peer);
    let TimelineKind::Room { room_id } = &key.kind else {
        panic!("not a room");
    };
    let room = room_id.clone();
    let of = |state: &AppState| {
        let mut rooms = state.rooms.iter();
        rooms
            .find(|r| r.room_id == room)
            .and_then(|r| r.avatar.as_ref())
            .map(|avatar| avatar.mxc_uri.clone())
    };
    let change = |client: &Client, change: RoomSettingChange| {
        let room_id = room.clone();
        client.bridge.send(|request_id| {
            CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                request_id,
                room_id,
                change,
            })
        });
    };
    let load = room.clone();
    me.bridge.send(|request_id| {
        CoreCommand::Room(RoomCommand::LoadRoomSettings {
            request_id,
            room_id: load,
        })
    });
    me.until("room settings", |_, state| {
        let settings = state.room_management.settings.as_ref();
        settings.is_some_and(|s| s.room_id == room && s.permissions.can_edit_settings)
    });
    change(
        &me,
        RoomSettingChange::AvatarImage {
            mime_type: "image/png".into(),
            bytes: png(32, 32),
        },
    );
    peer.until("the peer sees the picture", |_, state| {
        of(state).is_some_and(|uri| uri.starts_with("mxc://"))
    });
    me.until("the setting settled", |_, state| {
        of(state).is_some()
            && matches!(
                state.room_management.operation,
                RoomManagementOperationState::Idle
            )
    });
    change(&me, RoomSettingChange::AvatarUrl(None));
    peer.until("the peer sees it gone", |_, state| of(state).is_none());

    let own = |state: &AppState| state.profile.own.avatar.is_some();
    me.bridge.send(|request_id| {
        CoreCommand::Account(AccountCommand::SetAvatar {
            request_id,
            request: SetAvatarRequest {
                mime_type: "image/png".into(),
                bytes: png(32, 32),
            },
        })
    });
    me.until("own picture", |_, state| own(state));
    me.bridge
        .send(|request_id| CoreCommand::Account(AccountCommand::RemoveAvatar { request_id }));
    me.until("own picture gone", |_, state| {
        !own(state) && matches!(state.profile.update, ProfileUpdateState::Idle)
    });
    me.bridge.shutdown();
    peer.bridge.shutdown();
}
