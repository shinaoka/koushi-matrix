extern crate gpui_kit as gpui;

use std::path::{Path, PathBuf};

use gpui_kit::{
    AppContext as _, ClipboardEntry, ClipboardItem, ClipboardString, Entity, ExternalPaths,
    FileDropEvent, InputEvent as _, TestAppContext, VisualTestContext, component::Root,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    drafts::{MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES, MAX_LOCAL_UPLOAD_TOTAL_BYTES},
    protocol::{AccountKey, TimelineKey},
    state::{AppState, MentionCandidatesState, StagedUploadItem},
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
