extern crate gpui_kit as gpui;

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Context, Entity,
    ExternalPaths, FileDropEvent, InputEvent as _, IntoElement, ParentElement as _, Render,
    TestAppContext, VisualTestContext, Window,
    component::{Root, v_flex},
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg, IsolatedCore,
    drafts::{MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES, MAX_LOCAL_UPLOAD_TOTAL_BYTES},
    protocol::{AccountKey, TimelineKey, TimelineKind},
    state::{
        AppAction, AppState, ComposerDocument, CurrentDeviceTrustState, MentionCandidatesState,
        RoomSummary, SecureBackupGateState, SessionInfo, SessionState, StagedUploadItem,
        StagedUploadPreparation, ThreadOpenIntent, ThreadPaneState,
    },
};
use koushi_gpui_client::{
    composer::{Composer, field},
    store::Store,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("koushi-gpui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// A file of `len` bytes that takes no disk space.
    fn sparse(&self, name: &str, len: u64) -> PathBuf {
        let path = self.0.join(name);
        std::fs::File::create(&path).unwrap().set_len(len).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    scratch: &Scratch,
) -> (Entity<Composer>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let (bridge, rx) = Bridge::start(scratch.0.join("data")).unwrap();
    drop(rx);
    let store = cx.new(|cx| Store::new(bridge, futures::stream::pending(), cx));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut composer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Composer::new(store, key, "Message".into(), window, cx));
        view.update(cx, |c, cx| c.focus(window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (composer.unwrap(), vcx)
}

const THREAD_ROOT: &str = "$root:example.invalid";

fn ready_actions(room: &str, thread_root: Option<&str>) -> Vec<AppAction> {
    let room_summary: RoomSummary = serde_json::from_value(serde_json::json!({
        "room_id": room,
        "display_name": "Room",
        "display_label": "Room",
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
    }))
    .unwrap();
    let mut actions = vec![
        AppAction::RestoreSessionRequested,
        AppAction::RestoreSessionSucceeded(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: "@me:example.invalid".into(),
            device_id: "DEVICE".into(),
            authentication_method: Default::default(),
        }),
        AppAction::CurrentDeviceTrustChanged(CurrentDeviceTrustState::Verified),
        AppAction::SecureBackupGateChanged(SecureBackupGateState::Ready),
        AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms: vec![room_summary],
        },
        AppAction::SelectRoom {
            room_id: room.to_owned(),
        },
    ];
    if let Some(root) = thread_root {
        actions.push(AppAction::OpenThread {
            room_id: room.to_owned(),
            root_event_id: root.to_owned(),
            intent: ThreadOpenIntent::NewThreadDraft,
        });
        actions.push(AppAction::ThreadSubscribed {
            room_id: room.to_owned(),
            root_event_id: root.to_owned(),
        });
    }
    actions
}

/// A real Core with isolated stores and an open room (and optionally thread),
/// so staging goes through the normal bridge path without a homeserver.
fn live_store(
    cx: &mut TestAppContext,
    scratch: &Scratch,
    room: &str,
    thread_root: Option<&str>,
) -> (Entity<Store>, IsolatedCore) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let (bridge, rx, core) = Bridge::start_isolated(scratch.0.join("data")).unwrap();
    core.inject_actions(ready_actions(room, thread_root));
    let store = cx.new(|cx| Store::new(bridge, rx, cx));
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx.read(|cx| {
            let state = store.read(cx).state();
            state.timeline.room_id.as_deref() == Some(room)
                && matches!(state.session, SessionState::Ready(_))
                && thread_root.is_none_or(|root| {
                    matches!(
                        &state.thread,
                        ThreadPaneState::Open { root_event_id, .. } if root_event_id == root
                    )
                })
        });
        if ready {
            return (store, core);
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for Core's room and session"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open_live(
    cx: &mut TestAppContext,
    store: Entity<Store>,
    key: TimelineKey,
) -> (Entity<Composer>, &mut VisualTestContext) {
    let mut composer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Composer::new(store, key, "Message".into(), window, cx));
        view.update(cx, |c, cx| c.focus(window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (composer.unwrap(), vcx)
}

fn wait_state(
    vcx: &mut VisualTestContext,
    store: &Entity<Store>,
    what: &str,
    mut done: impl FnMut(&AppState) -> bool,
) -> AppState {
    let start = Instant::now();
    loop {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let state = vcx.read(|cx| (**store.read(cx).state()).clone());
        if done(&state) {
            return state;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_room_ready(vcx: &mut VisualTestContext, store: &Entity<Store>, count: usize) -> AppState {
    wait_state(vcx, store, "the staged files to be ready", |state| {
        state.timeline.staged_uploads.len() == count
            && state
                .timeline
                .staged_uploads
                .iter()
                .all(|item| matches!(item.preparation, StagedUploadPreparation::Ready { .. }))
    })
}

fn wait_caption(
    composer: &Entity<Composer>,
    vcx: &mut VisualTestContext,
) -> Entity<field::MessageField> {
    let composer_field = vcx.update(|_, cx| composer.read(cx).field().clone());
    let start = Instant::now();
    loop {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(focused) = vcx.update(|window, cx| field::focused(window, cx))
            && focused != composer_field
        {
            return focused;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out waiting for a focused caption"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn caption_text(caption: &Entity<field::MessageField>, vcx: &mut VisualTestContext) -> String {
    caption.read_with(vcx, |c, cx| c.document(cx).plain_body())
}

fn pick(vcx: &mut VisualTestContext, composer: &Entity<Composer>, paths: Vec<PathBuf>) {
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.attach(window, cx)));
    assert!(vcx.did_prompt_for_paths(), "the file picker was not opened");
    vcx.simulate_path_prompt_response(|_| Some(paths));
    vcx.run_until_parked();
}

fn cancel_staging(vcx: &mut VisualTestContext, store: &Entity<Store>, room: &str) {
    vcx.update(|window, cx| window.press("escape", cx));
    wait_state(vcx, store, "the staging to be cleared", |state| {
        state.timeline.room_id.as_deref() == Some(room) && state.timeline.staged_uploads.is_empty()
    });
    settle(vcx);
}

struct TwoComposers {
    room: Entity<Composer>,
    thread: Entity<Composer>,
}

impl Render for TwoComposers {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex().child(self.room.clone()).child(self.thread.clone())
    }
}

fn replace_text(composer: &Entity<Composer>, text: &str, vcx: &mut VisualTestContext) {
    use gpui_kit::component::input::InputContent;
    vcx.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.field().update(cx, |field, cx| {
                field.set_content(InputContent::new(text.to_owned()), window, cx)
            });
        });
    });
}

/// Drops `paths` on the composer the way the platform reports a file drop.
fn drop_files(vcx: &mut VisualTestContext, paths: &[&Path]) {
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let size = window.viewport_size();
        // The composer is the only view, laid out at the top of the window.
        let at = gpui_kit::point(size.width / 2., gpui_kit::px(30.));
        let paths = ExternalPaths(paths.iter().map(|p| p.to_path_buf()).collect());
        for event in [
            FileDropEvent::Entered {
                position: at,
                paths,
            },
            FileDropEvent::Pending { position: at },
            FileDropEvent::Submit { position: at },
        ] {
            window.dispatch_event(event.to_platform_input(), cx);
        }
        window.draw(cx).clear(cx);
    });
}

/// Files that passed the limits. Without a session no room is open, so none is
/// handed to Core's staging (the bridge tests stage them for real); the
/// composer says so instead.
fn handed(composer: &Entity<Composer>, vcx: &mut VisualTestContext) -> u64 {
    vcx.update(|_, cx| composer.read(cx).files_handed_to_staging())
}

fn notice(composer: &Entity<Composer>, vcx: &mut VisualTestContext) -> Option<String> {
    vcx.update(|_, cx| composer.read(cx).notice().map(|n| n.to_string()))
}

fn paste(vcx: &mut VisualTestContext, item: ClipboardItem) {
    vcx.update(|_, cx| cx.write_to_clipboard(item));
    vcx.update(|window, cx| window.press("secondary-v", cx));
}

fn draft(composer: &Entity<Composer>, vcx: &mut VisualTestContext) -> String {
    vcx.update(|_, cx| composer.read(cx).text(cx))
}

fn external_path(path: &Path) -> ClipboardEntry {
    ClipboardEntry::ExternalPaths(ExternalPaths([path.to_path_buf()].into_iter().collect()))
}

/// A small PDF header and trailer; enough to be a PDF file for paste handling.
fn synthetic_pdf() -> Vec<u8> {
    b"%PDF-1.4\n% SYNTHETIC-PDF-RAW-BYTES\n1 0 obj\n<< /Type /Catalog >>\nendobj\n\
      trailer\n<< /Root 1 0 R >>\nstartxref\n0\n%%EOF\n"
        .to_vec()
}

#[gpui_kit::test]
fn dropped_files_pass_the_limits_and_are_never_deleted(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-drop");
    let (first, second) = (scratch.file("a.txt", b"one"), scratch.file("b.txt", b"two"));
    let (composer, vcx) = open(cx, &scratch);
    assert_eq!(handed(&composer, vcx), 0);

    drop_files(vcx, &[&first, &second]);
    assert_eq!(handed(&composer, vcx), 2);
    // Staging reads the files; it must leave the user's own files alone.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(first.exists() && second.exists());
}

#[gpui_kit::test]
fn pasted_files_and_images_pass_the_limits_and_the_private_copy_goes(cx: &mut TestAppContext) {
    use gpui_kit::{Image, ImageFormat};
    let scratch = Scratch::new("attach-paste");
    let file = scratch.file("c.txt", b"three");
    let (composer, vcx) = open(cx, &scratch);

    vcx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                [file.clone()].into_iter().collect(),
            ))],
        })
    });
    vcx.update(|window, cx| window.press("secondary-v", cx));
    assert_eq!(handed(&composer, vcx), 1);

    vcx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                vec![1, 2, 3],
            ))],
        })
    });
    vcx.update(|window, cx| window.press("secondary-v", cx));
    assert_eq!(handed(&composer, vcx), 2);

    // Core's staging reads the pasted copy and Koushi deletes it; a real file
    // is never deleted.
    let stashed = scratch.0.join("data/pasted");
    let start = std::time::Instant::now();
    while std::fs::read_dir(&stashed).unwrap().count() > 0 {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "the pasted copy was not released"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(file.exists());
}

#[gpui_kit::test]
fn files_over_the_limits_are_refused_before_staging(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-limits");
    let too_big = scratch.sparse("huge.bin", MAX_LOCAL_UPLOAD_FILE_BYTES + 1);
    let empty = scratch.file("empty.txt", b"");
    let missing = scratch.0.join("missing.txt");
    let folder = scratch.0.join("folder");
    std::fs::create_dir(&folder).unwrap();
    let fine = scratch.file("fine.txt", b"ok");
    let (composer, vcx) = open(cx, &scratch);

    drop_files(vcx, &[&too_big, &empty, &missing, &folder]);
    assert_eq!(handed(&composer, vcx), 0, "none of these can be sent");
    assert!(notice(&composer, vcx).is_some());
    drop_files(vcx, &[&too_big, &fine]);
    assert_eq!(
        handed(&composer, vcx),
        1,
        "a refused file must not stop the others"
    );

    // A file at exactly the limit is fine.
    let at_limit = scratch.sparse("limit.bin", MAX_LOCAL_UPLOAD_FILE_BYTES);
    drop_files(vcx, &[&at_limit]);
    assert_eq!(handed(&composer, vcx), 2);

    // The total is limited as well: each file fits, the third pushes it over.
    let each = MAX_LOCAL_UPLOAD_TOTAL_BYTES / 5 * 2;
    assert!(each <= MAX_LOCAL_UPLOAD_FILE_BYTES);
    let three: Vec<PathBuf> = (0..3)
        .map(|n| scratch.sparse(&format!("t{n}.bin"), each))
        .collect();
    drop_files(vcx, &[&three[0], &three[1], &three[2]]);
    assert_eq!(
        handed(&composer, vcx),
        4,
        "the third file would exceed the total"
    );

    // And so is their number.
    let many: Vec<PathBuf> = (0..MAX_LOCAL_UPLOAD_FILES + 2)
        .map(|n| scratch.file(&format!("n{n}.txt"), b"x"))
        .collect();
    let refs: Vec<&Path> = many.iter().map(PathBuf::as_path).collect();
    drop_files(vcx, &refs);
    assert_eq!(handed(&composer, vcx), 4 + MAX_LOCAL_UPLOAD_FILES as u64);
}

#[gpui_kit::test]
fn a_pasted_synthetic_pdf_is_one_attachment_and_keeps_the_draft(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-pdf");
    let pdf = scratch.file("paper.pdf", &synthetic_pdf());
    let (composer, vcx) = open(cx, &scratch);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("existing draft", window, cx)));

    paste(
        vcx,
        ClipboardItem {
            entries: vec![external_path(&pdf)],
        },
    );
    assert_eq!(handed(&composer, vcx), 1, "the PDF is one attachment");
    assert_eq!(draft(&composer, vcx), "existing draft");
    let text = draft(&composer, vcx);
    assert!(!text.contains("%PDF") && !text.contains("SYNTHETIC-PDF-RAW-BYTES"));
}

#[gpui_kit::test]
fn a_pasted_pdf_with_a_text_representation_adds_only_the_attachment(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-pdf-text");
    let bytes = synthetic_pdf();
    let pdf = scratch.file("paper.pdf", &bytes);
    let (composer, vcx) = open(cx, &scratch);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("existing draft", window, cx)));

    // The file name as the clipboard's text representation.
    paste(
        vcx,
        ClipboardItem {
            entries: vec![
                external_path(&pdf),
                ClipboardEntry::String(ClipboardString::new("paper.pdf".into())),
            ],
        },
    );
    assert_eq!(handed(&composer, vcx), 1);
    assert_eq!(draft(&composer, vcx), "existing draft");

    // The PDF bytes themselves as the clipboard's text representation.
    let pdf_text = String::from_utf8(bytes).unwrap();
    paste(
        vcx,
        ClipboardItem {
            entries: vec![
                ClipboardEntry::String(ClipboardString::new(pdf_text)),
                external_path(&pdf),
            ],
        },
    );
    assert_eq!(handed(&composer, vcx), 2, "each paste adds one attachment");
    assert_eq!(draft(&composer, vcx), "existing draft");
    assert!(!draft(&composer, vcx).contains("%PDF"));
}

#[gpui_kit::test]
fn plain_text_copied_from_a_pdf_viewer_still_pastes_as_text(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-pdf-viewer-text");
    let (composer, vcx) = open(cx, &scratch);
    let copied = "Lemma 1. Text copied from a PDF viewer.";

    paste(vcx, ClipboardItem::new_string(copied.into()));
    assert_eq!(handed(&composer, vcx), 0);
    assert_eq!(draft(&composer, vcx), copied);
}

#[gpui_kit::test]
fn refused_or_failed_pasted_pdf_keeps_the_draft_and_reports_it(cx: &mut TestAppContext) {
    use koushi_gpui_client::i18n::t;
    let scratch = Scratch::new("attach-pdf-refused");
    let empty = scratch.file("empty.pdf", b"");
    let missing = scratch.0.join("missing.pdf");
    let (composer, vcx) = open(cx, &scratch);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("existing draft", window, cx)));

    paste(
        vcx,
        ClipboardItem {
            entries: vec![external_path(&empty)],
        },
    );
    assert_eq!(handed(&composer, vcx), 0);
    assert_eq!(draft(&composer, vcx), "existing draft");
    assert_eq!(
        notice(&composer, vcx).as_deref(),
        Some(t("upload.preparationFailure.empty").as_ref())
    );

    paste(
        vcx,
        ClipboardItem {
            entries: vec![external_path(&missing)],
        },
    );
    assert_eq!(handed(&composer, vcx), 0);
    assert_eq!(draft(&composer, vcx), "existing draft");
    assert_eq!(
        notice(&composer, vcx).as_deref(),
        Some(t("upload.preparationFailed").as_ref())
    );
}

const ROOM: &str = "!room:example.invalid";

/// The window's state with these files staged in the open room.
fn staged(files: &[(&str, bool)]) -> BridgeMsg {
    BridgeMsg::State(staged_state(files))
}

fn staged_state(files: &[(&str, bool)]) -> std::sync::Arc<AppState> {
    let mut state = AppState::default();
    state.timeline.room_id = Some(ROOM.into());
    state.timeline.staged_uploads = files
        .iter()
        .enumerate()
        .map(|(n, (name, picture))| {
            let kind = if *picture {
                serde_json::json!({"kind": "image", "width": 1600, "height": 900})
            } else {
                serde_json::json!({"kind": "file"})
            };
            serde_json::from_value::<StagedUploadItem>(serde_json::json!({
                "staged_id": format!("file-{n}"),
                "room_id": ROOM,
                "position": n,
                "filename": name,
                "mime_type": if *picture { "image/png" } else { "text/plain" },
                "byte_count": 2048,
                "kind": kind,
                "caption": null,
                "compression_choice": {"kind": "notApplicable"},
                "preparation": {
                    "kind": "ready",
                    "variants": [],
                    "selected": {"resize": "original", "format": "keep"},
                },
            }))
            .unwrap()
        })
        .collect();
    std::sync::Arc::new(state)
}

/// What Core offers for `@` in the open room.
fn candidates() -> MentionCandidatesState {
    serde_json::from_value(serde_json::json!({"targets": [{
        "room_id": ROOM,
        "generation": 1,
        "request_id": 1,
        "query": "mem",
        "surface": "main",
        "completeness": "complete",
        "candidates": [{
            "user_id": "@member1:example.invalid",
            "display_label": "Member 1",
            "original_display_label": null,
            "avatar": null,
            "membership": "joined",
        }],
        "room_mention_allowed": "denied",
        "failure_kind": null,
    }]}))
    .unwrap()
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

#[gpui_kit::test]
fn staged_files_open_a_dialog_that_fills_the_window(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-dialog");
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let (bridge, rx) = Bridge::start(scratch.0.join("data")).unwrap();
    drop(rx);
    let (tx, msgs) = futures::channel::mpsc::unbounded();
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let key = TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM);
    let mut composer = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| Composer::new(store, key, "Message".into(), window, cx));
        composer = Some(view.clone());
        Root::new(view, window, cx)
    });
    let composer = composer.unwrap();
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("a draft", window, cx)));
    settle(vcx);
    let shown = |vcx: &mut VisualTestContext, id: &'static str| {
        vcx.update(|window, _| window.try_find(id).is_some())
    };
    let open = |vcx: &mut VisualTestContext| shown(vcx, "upload-dialog");
    assert!(!open(vcx));

    // One picture gets nearly the whole window, and everything stays inside.
    tx.unbounded_send(staged(&[("photo.png", true)])).unwrap();
    settle(vcx);
    assert!(open(vcx));
    let (window_size, surface, picture, send) = vcx.update(|window, _| {
        (
            window.viewport_size(),
            window.find("surface").bounds(),
            window.find(("staged-picture", 0usize)).bounds(),
            window.find("upload-send").bounds(),
        )
    });
    assert!(surface.size.width >= window_size.width - gpui_kit::px(40.));
    assert!(surface.size.height >= window_size.height - gpui_kit::px(70.));
    assert!(
        picture.size.height >= window_size.height / 2.5,
        "the picture is small: {picture:?} in {window_size:?}"
    );
    assert!(send.bottom() <= surface.bottom() && picture.bottom() < send.top());

    // Letters go to the caption; the message under the dialog keeps its text.
    vcx.simulate_input("a caption");
    settle(vcx);
    let caption = vcx.update(|window, cx| field::focused(window, cx).expect("a caption"));
    let written = |vcx: &mut VisualTestContext| caption.read_with(vcx, |c, cx| c.document(cx));
    assert_eq!(written(vcx).plain_body(), "a caption");

    // It completes names and emoji as the message does, and Enter chooses.
    let mut state = (*staged_state(&[("photo.png", true)])).clone();
    state.mention_candidates = candidates();
    tx.unbounded_send(BridgeMsg::State(std::sync::Arc::new(state)))
        .unwrap();
    vcx.simulate_input(" :tada");
    settle(vcx);
    let list = vcx.update(|window, _| window.find("mention-list").bounds());
    assert!(list.top() >= gpui_kit::px(0.) && list.bottom() <= window_size.height);
    vcx.update(|window, cx| window.press("enter", cx));
    vcx.simulate_input(" @mem");
    settle(vcx);
    // A click chooses as well.
    let list = vcx.update(|window, _| window.find("mention-list").bounds());
    vcx.simulate_click(list.center(), Default::default());
    settle(vcx);
    assert!(!shown(vcx, "mention-list") && open(vcx));
    assert_eq!(
        written(vcx).mention_intent().user_ids(),
        vec!["@member1:example.invalid".to_owned()]
    );
    assert!(written(vcx).plain_body().starts_with("a caption 🎉"));

    // Its preview is its own too; Escape leaves that, not the dialog.
    caption.update_in(vcx, |c, window, cx| c.toggle_preview(window, cx));
    settle(vcx);
    vcx.update(|window, cx| window.press("escape", cx));
    settle(vcx);
    assert!(open(vcx) && !caption.read_with(vcx, |c, _| c.previewing()));
    let draft = |vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| {
            composer
                .read(cx)
                .field()
                .read(cx)
                .input()
                .read(cx)
                .value()
                .to_string()
        })
    };
    assert_eq!(draft(vcx), "a draft");

    // The files went out: the dialog goes by itself.
    tx.unbounded_send(staged(&[])).unwrap();
    settle(vcx);
    assert!(!open(vcx));

    // Files that are no pictures need no large dialog.
    tx.unbounded_send(staged(&[("a.txt", false), ("b.txt", false)]))
        .unwrap();
    settle(vcx);
    let surface = vcx.update(|window, _| window.find("surface").bounds());
    assert!(surface.size.width <= gpui_kit::px(560.));

    // Escape drops the files, and the dialog does not come back for them.
    vcx.update(|window, cx| window.press("escape", cx));
    settle(vcx);
    assert!(!open(vcx));
    tx.unbounded_send(staged(&[("a.txt", false)])).unwrap();
    settle(vcx);
    assert!(!open(vcx));
    assert_eq!(draft(vcx), "a draft");
}

/// #2882: the picker stages a single attachment with the live room draft
/// already in the Preparing caption, keeps it to Ready, and leaves the draft
/// in the composer when staging is canceled.
#[gpui_kit::test]
fn a_picked_file_takes_the_live_room_draft_before_persistence(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-picker");
    let picked = scratch.file("picked.txt", b"picked");
    let (store, core) = live_store(cx, &scratch, ROOM, None);
    let (composer, vcx) = open_live(
        cx,
        store.clone(),
        TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM),
    );
    let text = "Notes for the attachment";
    let seeded = ComposerDocument::from_plain_text(text);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text(text, window, cx)));

    let barrier = core.install_preparation_barrier();
    pick(vcx, &composer, vec![picked]);
    let preparing = wait_state(vcx, &store, "the attachment preparing", |state| {
        state.timeline.staged_uploads.len() == 1
            && matches!(
                state.timeline.staged_uploads[0].preparation,
                StagedUploadPreparation::Preparing
            )
    });
    assert_eq!(
        preparing.timeline.staged_uploads[0].caption,
        Some(seeded.clone())
    );
    assert!(
        preparing
            .composer_drafts
            .rooms
            .get(ROOM)
            .is_none_or(|stored| stored != &seeded),
        "the caption must come from the live composer before draft persistence"
    );
    let caption = wait_caption(&composer, vcx);
    assert_eq!(caption_text(&caption, vcx), text);
    assert_eq!(draft(&composer, vcx), text);

    barrier.release();
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, Some(seeded));
    assert_eq!(caption_text(&caption, vcx), text);
    assert_eq!(draft(&composer, vcx), text);
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), text);
}

/// #2882: the drop path uses the live room draft for a single attachment.
#[gpui_kit::test]
fn a_dropped_file_takes_the_live_room_draft(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-drop");
    let dropped = scratch.file("dropped.txt", b"dropped");
    let (store, _core) = live_store(cx, &scratch, ROOM, None);
    let (composer, vcx) = open_live(
        cx,
        store.clone(),
        TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM),
    );
    let text = "Draft for the dropped file";
    let seeded = ComposerDocument::from_plain_text(text);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text(text, window, cx)));

    drop_files(vcx, &[&dropped]);
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, Some(seeded));
    let caption = wait_caption(&composer, vcx);
    assert_eq!(caption_text(&caption, vcx), text);
    assert_eq!(draft(&composer, vcx), text);
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), text);
}

/// #2882: the paste path uses the live room draft for a single attachment.
#[gpui_kit::test]
fn a_pasted_file_takes_the_live_room_draft(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-paste");
    let pasted = scratch.file("pasted.txt", b"pasted");
    let (store, _core) = live_store(cx, &scratch, ROOM, None);
    let (composer, vcx) = open_live(
        cx,
        store.clone(),
        TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM),
    );
    let text = "Draft for the pasted file";
    let seeded = ComposerDocument::from_plain_text(text);
    vcx.update(|window, cx| {
        composer.update(cx, |c, cx| {
            c.focus(window, cx);
            c.type_text(text, window, cx);
        });
    });

    paste(
        vcx,
        ClipboardItem {
            entries: vec![external_path(&pasted)],
        },
    );
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, Some(seeded));
    let caption = wait_caption(&composer, vcx);
    assert_eq!(caption_text(&caption, vcx), text);
    assert_eq!(draft(&composer, vcx), text);
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), text);
}

/// #2882: a room attachment and a thread attachment each take their own live
/// composer draft, and neither draft leaks into the other target.
#[gpui_kit::test]
fn room_and_thread_composers_seed_their_own_drafts(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-isolation");
    let room_file = scratch.file("room.txt", b"room");
    let thread_file = scratch.file("thread.txt", b"thread");
    let (store, _core) = live_store(cx, &scratch, ROOM, Some(THREAD_ROOT));
    let account = AccountKey("@me:example.invalid".into());
    let room_key = TimelineKey::room(account.clone(), ROOM);
    let thread_key = TimelineKey {
        account_key: account,
        kind: TimelineKind::Thread {
            room_id: ROOM.into(),
            root_event_id: THREAD_ROOT.into(),
        },
    };
    let mut room = None;
    let mut thread = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let room_view =
            cx.new(|cx| Composer::new(store.clone(), room_key, "Message".into(), window, cx));
        let thread_view =
            cx.new(|cx| Composer::new(store.clone(), thread_key, "Reply".into(), window, cx));
        room = Some(room_view.clone());
        thread = Some(thread_view.clone());
        let view = cx.new(|_| TwoComposers {
            room: room_view,
            thread: thread_view,
        });
        Root::new(view, window, cx)
    });
    let room = room.unwrap();
    let thread = thread.unwrap();
    vcx.update(|window, cx| {
        room.update(cx, |c, cx| c.type_text("room draft", window, cx));
        thread.update(cx, |c, cx| c.focus(window, cx));
        thread.update(cx, |c, cx| c.type_text("thread draft", window, cx));
    });
    assert_eq!(draft(&room, vcx), "room draft");
    assert_eq!(draft(&thread, vcx), "thread draft");

    pick(vcx, &room, vec![room_file]);
    let staged = wait_room_ready(vcx, &store, 1);
    assert_eq!(
        staged.timeline.staged_uploads[0].caption,
        Some(ComposerDocument::from_plain_text("room draft"))
    );
    assert!(matches!(
        &staged.thread,
        ThreadPaneState::Open { staged_uploads, .. } if staged_uploads.is_empty()
    ));
    assert_eq!(draft(&room, vcx), "room draft");
    assert_eq!(draft(&thread, vcx), "thread draft");
    let caption = wait_caption(&room, vcx);
    assert_eq!(caption_text(&caption, vcx), "room draft");

    pick(vcx, &thread, vec![thread_file]);
    let staged = wait_state(vcx, &store, "the thread attachment ready", |state| {
        matches!(
            &state.thread,
            ThreadPaneState::Open { staged_uploads, .. }
                if staged_uploads.len() == 1
                    && matches!(
                        staged_uploads[0].preparation,
                        StagedUploadPreparation::Ready { .. }
                    )
        )
    });
    let ThreadPaneState::Open { staged_uploads, .. } = &staged.thread else {
        unreachable!();
    };
    assert_eq!(
        staged_uploads[0].caption,
        Some(ComposerDocument::from_plain_text("thread draft"))
    );
    assert_eq!(staged.timeline.staged_uploads.len(), 1);
    assert_eq!(
        staged.timeline.staged_uploads[0].caption,
        Some(ComposerDocument::from_plain_text("room draft"))
    );
    assert_eq!(draft(&room, vcx), "room draft");
    assert_eq!(draft(&thread, vcx), "thread draft");
}

/// #2882: Core's existing caption guards stay in force: empty or whitespace
/// drafts, multi-file batches, and files added to an already-populated list
/// are not seeded, and the draft stays in the composer.
#[gpui_kit::test]
fn staging_keeps_core_rules_for_empty_whitespace_batches_and_later_files(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-guards");
    let one = scratch.file("one.txt", b"one");
    let two = scratch.file("two.txt", b"two");
    let (store, _core) = live_store(cx, &scratch, ROOM, None);
    let (composer, vcx) = open_live(
        cx,
        store.clone(),
        TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM),
    );

    // Empty draft.
    pick(vcx, &composer, vec![one.clone()]);
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, None);
    let caption = wait_caption(&composer, vcx);
    assert_eq!(caption_text(&caption, vcx), "");
    cancel_staging(vcx, &store, ROOM);

    // Whitespace-only draft.
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("   ", window, cx)));
    pick(vcx, &composer, vec![one.clone()]);
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, None);
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), "   ");
    replace_text(&composer, "", vcx);

    // Several files in one batch.
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text("batch draft", window, cx)));
    pick(vcx, &composer, vec![one.clone(), two.clone()]);
    let ready = wait_room_ready(vcx, &store, 2);
    assert!(
        ready
            .timeline
            .staged_uploads
            .iter()
            .all(|item| item.caption.is_none())
    );
    assert_eq!(draft(&composer, vcx), "batch draft");
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), "batch draft");

    // Files added to an already-populated staging list are not seeded.
    pick(vcx, &composer, vec![one]);
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(
        ready.timeline.staged_uploads[0].caption,
        Some(ComposerDocument::from_plain_text("batch draft"))
    );
    pick(vcx, &composer, vec![two]);
    let ready = wait_room_ready(vcx, &store, 2);
    assert_eq!(
        ready.timeline.staged_uploads[0].caption,
        Some(ComposerDocument::from_plain_text("batch draft"))
    );
    assert_eq!(ready.timeline.staged_uploads[1].caption, None);
    assert_eq!(draft(&composer, vcx), "batch draft");
    cancel_staging(vcx, &store, ROOM);
    assert_eq!(draft(&composer, vcx), "batch draft");
}

/// #2882: a caption edited while the attachment is still preparing is not
/// overwritten when preparation settles.
#[gpui_kit::test]
fn a_caption_edited_while_preparing_is_preserved(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-live-caption-edit");
    let file = scratch.file("fixture.txt", b"fixture");
    let (store, core) = live_store(cx, &scratch, ROOM, None);
    let (composer, vcx) = open_live(
        cx,
        store.clone(),
        TimelineKey::room(AccountKey("@me:example.invalid".into()), ROOM),
    );
    let text = "Notes for the attachment";
    let seeded = ComposerDocument::from_plain_text(text);
    vcx.update(|window, cx| composer.update(cx, |c, cx| c.type_text(text, window, cx)));
    let barrier = core.install_preparation_barrier();
    pick(vcx, &composer, vec![file]);
    let preparing = wait_state(vcx, &store, "the attachment preparing", |state| {
        state.timeline.staged_uploads.len() == 1
            && matches!(
                state.timeline.staged_uploads[0].preparation,
                StagedUploadPreparation::Preparing
            )
            && state.timeline.staged_uploads[0].caption.is_some()
    });
    assert_eq!(
        preparing.timeline.staged_uploads[0].caption,
        Some(seeded.clone())
    );
    let caption = wait_caption(&composer, vcx);
    assert_eq!(caption_text(&caption, vcx), text);

    vcx.simulate_input(" edited");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(
        caption_text(&caption, vcx),
        "Notes for the attachment edited"
    );

    barrier.release();
    let ready = wait_room_ready(vcx, &store, 1);
    assert_eq!(ready.timeline.staged_uploads[0].caption, Some(seeded));
    assert_eq!(
        caption_text(&caption, vcx),
        "Notes for the attachment edited"
    );
    assert_eq!(draft(&composer, vcx), text);
}
