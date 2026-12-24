//! A new recovery key has to be kept before the user can go on.

extern crate gpui_kit as gpui;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext, component::Root};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, RecoveryKeyDeliveryState, RecoveryKeyMaterial, SecureBackupSetupState},
};
use koushi_gpui_client::{
    i18n::t,
    recovery_key::{KeySaved, RecoveryKeyView},
    store::Store,
};

/// Not a real key.
const KEY: &str = "Test Test Test";

type Saved = Rc<RefCell<Vec<u64>>>;
type LaunchPasswords = fn();

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    delivery: RecoveryKeyDeliveryState,
) -> (Saved, &'a mut VisualTestContext) {
    open_on(cx, tag, delivery, None)
}

fn open_on<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
    delivery: RecoveryKeyDeliveryState,
    macos: Option<Option<LaunchPasswords>>,
) -> (Saved, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-key-{tag}-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.e2ee_trust.key_management.secure_backup_setup =
        SecureBackupSetupState::RecoveryKeyReady {
            request_id: 7,
            recovery_key: RecoveryKeyMaterial::new(KEY),
            delivery,
            confirmation_failed: false,
        };
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let saved = Saved::default();
    let seen = saved.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| match macos {
            Some(launch) => RecoveryKeyView::for_platform_test(store, launch, cx),
            None => RecoveryKeyView::new(store, cx),
        });
        cx.subscribe(&view, move |_, _, event: &KeySaved, _| {
            seen.borrow_mut().push(event.0)
        })
        .detach();
        Root::new(view, window, cx)
    });
    draw(cx);
    (saved, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    cx.update(|window, cx| window.click(id, cx));
    draw(cx);
}

fn painted_texts(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

#[gpui::test]
fn a_key_that_was_not_kept_cannot_be_confirmed(cx: &mut TestAppContext) {
    let (saved, cx) = open(cx, "unkept", RecoveryKeyDeliveryState::NotWritten);
    click(cx, "saved");
    assert!(saved.borrow().is_empty());
    // Looking at it is not keeping it.
    click(cx, "show-key");
    click(cx, "saved");
    assert!(saved.borrow().is_empty());
    click(cx, "copy-key");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(KEY)
    );
    click(cx, "saved");
    assert_eq!(*saved.borrow(), [7]);
}

#[gpui::test]
fn a_key_written_to_a_file_can_be_confirmed(cx: &mut TestAppContext) {
    let (saved, cx) = open(cx, "written", RecoveryKeyDeliveryState::Written);
    click(cx, "saved");
    assert_eq!(*saved.borrow(), [7]);
}

#[gpui::test]
fn a_failed_file_does_not_count(cx: &mut TestAppContext) {
    let (saved, cx) = open(cx, "failed", RecoveryKeyDeliveryState::WriteFailed);
    click(cx, "saved");
    assert!(saved.borrow().is_empty());
}

#[gpui::test]
fn macos_without_passwords_uses_generic_guidance_and_file_primary(cx: &mut TestAppContext) {
    let guide = t("gate.recoveryKeySaveGuide").to_string();
    let paste = t("gate.recoveryKeyPasteNow").to_string();
    let keep_first = t("gate.recoveryKeyKeepFirst").to_string();

    let (_, cx) = open_on(
        cx,
        "guidance-copy",
        RecoveryKeyDeliveryState::NotWritten,
        Some(None),
    );
    let before = painted_texts(cx);
    assert!(before.iter().any(|text| text == "save-key"));
    assert!(!before.iter().any(|text| text == "open-passwords"));
    assert!(before.contains(&guide), "missing guide: {before:?}");
    assert!(
        before.contains(&keep_first),
        "missing keep-first: {before:?}"
    );
    assert!(!before.contains(&paste), "unexpected paste: {before:?}");

    click(cx, "copy-key");
    let after_copy = painted_texts(cx);
    assert!(
        after_copy.contains(&guide),
        "guide vanished after copy: {after_copy:?}"
    );
    assert!(
        after_copy.contains(&paste),
        "missing paste reminder: {after_copy:?}"
    );
}

#[gpui::test]
fn macos_passwords_primary_action_copies_the_key(cx: &mut TestAppContext) {
    let (_, cx) = open_on(
        cx,
        "passwords-primary",
        RecoveryKeyDeliveryState::NotWritten,
        Some(Some(|| {})),
    );
    let before = painted_texts(cx);
    assert!(before.iter().any(|text| text == "open-passwords"));
    assert!(!before.iter().any(|text| text == "save-key"));
    assert!(before.contains(&t("gate.recoveryKeySaveGuideMacos").to_string()));
    click(cx, "open-passwords");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(KEY)
    );
    assert!(painted_texts(cx).contains(&t("gate.recoveryKeyPasteNowMacos").to_string()));
}

#[gpui::test]
fn guidance_remains_visible_after_file_save(cx: &mut TestAppContext) {
    let guide = t("gate.recoveryKeySaveGuide").to_string();
    let saved_note = t("gate.secureBackupRecoveryKeySavedToFile").to_string();

    let (_, cx) = open_on(
        cx,
        "guidance-written",
        RecoveryKeyDeliveryState::Written,
        Some(None),
    );
    let painted = painted_texts(cx);
    assert!(
        painted.contains(&guide),
        "guide vanished after file save: {painted:?}"
    );
    assert!(
        painted.contains(&saved_note),
        "missing file-saved note: {painted:?}"
    );
}
