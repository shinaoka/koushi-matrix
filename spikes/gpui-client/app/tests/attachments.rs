extern crate gpui_kit as gpui;

use std::path::{Path, PathBuf};

use gpui_kit::{
    AppContext as _, Entity, ExternalPaths, FileDropEvent, InputEvent as _, TestAppContext,
    VisualTestContext, component::Root, test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge,
    drafts::{MAX_LOCAL_UPLOAD_FILE_BYTES, MAX_LOCAL_UPLOAD_FILES, MAX_LOCAL_UPLOAD_TOTAL_BYTES},
    protocol::{AccountKey, TimelineKey},
};
use koushi_gpui_client::{composer::Composer, store::Store};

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

/// How many pending attachment chips the composer shows.
fn chips(vcx: &mut VisualTestContext) -> usize {
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        (0..64usize)
            .take_while(|index| window.try_find(("remove-attachment", *index)).is_some())
            .count()
    })
}

fn remove(vcx: &mut VisualTestContext, index: usize) {
    vcx.update(|window, cx| window.click(("remove-attachment", index), cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui_kit::test]
fn dropped_files_become_pending_items_that_can_be_removed(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-drop");
    let (first, second) = (scratch.file("a.txt", b"one"), scratch.file("b.txt", b"two"));
    let (_composer, vcx) = open(cx, &scratch);
    assert_eq!(chips(vcx), 0);

    drop_files(vcx, &[&first, &second]);
    assert_eq!(chips(vcx), 2);

    remove(vcx, 0);
    assert_eq!(chips(vcx), 1);
    remove(vcx, 0);
    assert_eq!(chips(vcx), 0);
    assert!(
        first.exists() && second.exists(),
        "removing must not delete the user's file"
    );
}

#[gpui_kit::test]
fn pasted_files_and_images_are_pending_items(cx: &mut TestAppContext) {
    use gpui_kit::{ClipboardEntry, ClipboardItem, Image, ImageFormat};
    let scratch = Scratch::new("attach-paste");
    let file = scratch.file("c.txt", b"three");
    let (_composer, vcx) = open(cx, &scratch);

    vcx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                [file.clone()].into_iter().collect(),
            ))],
        })
    });
    vcx.update(|window, cx| window.press("secondary-v", cx));
    assert_eq!(chips(vcx), 1);

    vcx.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                vec![1, 2, 3],
            ))],
        })
    });
    vcx.update(|window, cx| window.press("secondary-v", cx));
    assert_eq!(chips(vcx), 2);
    let stashed = scratch.0.join("data/pasted");
    assert_eq!(std::fs::read_dir(&stashed).unwrap().count(), 1);

    // Removing a pasted image deletes the copy Koushi made, never a real file.
    remove(vcx, 1);
    assert_eq!(std::fs::read_dir(&stashed).unwrap().count(), 0);
    remove(vcx, 0);
    assert!(file.exists());
    assert_eq!(chips(vcx), 0);
}

#[gpui_kit::test]
fn files_over_the_limits_are_refused(cx: &mut TestAppContext) {
    let scratch = Scratch::new("attach-limits");
    let too_big = scratch.sparse("huge.bin", MAX_LOCAL_UPLOAD_FILE_BYTES + 1);
    let empty = scratch.file("empty.txt", b"");
    let missing = scratch.0.join("missing.txt");
    let folder = scratch.0.join("folder");
    std::fs::create_dir(&folder).unwrap();
    let fine = scratch.file("fine.txt", b"ok");
    let (_composer, vcx) = open(cx, &scratch);

    drop_files(vcx, &[&too_big, &empty, &missing, &folder]);
    assert_eq!(chips(vcx), 0, "none of these can be sent");
    drop_files(vcx, &[&too_big, &fine]);
    assert_eq!(chips(vcx), 1, "a refused file must not stop the others");
    remove(vcx, 0);

    // A file at exactly the limit is fine.
    let at_limit = scratch.sparse("limit.bin", MAX_LOCAL_UPLOAD_FILE_BYTES);
    drop_files(vcx, &[&at_limit]);
    assert_eq!(chips(vcx), 1);
    remove(vcx, 0);

    // The total is limited as well: each file fits, the third pushes it over.
    let each = MAX_LOCAL_UPLOAD_TOTAL_BYTES / 5 * 2;
    assert!(each <= MAX_LOCAL_UPLOAD_FILE_BYTES);
    let three: Vec<PathBuf> = (0..3)
        .map(|n| scratch.sparse(&format!("t{n}.bin"), each))
        .collect();
    drop_files(vcx, &[&three[0], &three[1], &three[2]]);
    assert_eq!(chips(vcx), 2, "the third file would exceed the total");
    remove(vcx, 1);
    remove(vcx, 0);

    // And so is their number.
    let many: Vec<PathBuf> = (0..MAX_LOCAL_UPLOAD_FILES + 2)
        .map(|n| scratch.file(&format!("n{n}.txt"), b"x"))
        .collect();
    let refs: Vec<&Path> = many.iter().map(PathBuf::as_path).collect();
    drop_files(vcx, &refs);
    assert_eq!(chips(vcx), MAX_LOCAL_UPLOAD_FILES);
}
