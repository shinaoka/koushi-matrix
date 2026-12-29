//! Message source dialog: Megolm session rotation reason and fingerprint copy
//! button (Area 7 of #2664).

extern crate gpui_kit as gpui;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, base::test_support::texts, component::Root, div, px,
    test::TestWindowExt as _,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, CoreFailure, RequestId, TimelineEvent, TimelineFailureKind, TimelineKey,
        TimelineMegolmSessionReason, TimelineMessageSource,
    },
    state::{AppState, LocaleSettings},
};
use koushi_gpui_client::{
    i18n,
    row::{SourceDialog, megolm_rotation_reason_id},
    store::{Store, StoreEvent},
};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

const LOCALES: [&str; 5] = ["en", "ja", "ko", "zh-Hans", "zh-Hant"];

const ALL_REASONS: [(TimelineMegolmSessionReason, &str); 14] = [
    (
        TimelineMegolmSessionReason::Initial,
        "timeline.megolmReasonInitial",
    ),
    (
        TimelineMegolmSessionReason::ExpiredTime,
        "timeline.megolmReasonExpiredTime",
    ),
    (
        TimelineMegolmSessionReason::ExpiredMessageCount,
        "timeline.megolmReasonExpiredMessageCount",
    ),
    (
        TimelineMegolmSessionReason::MembershipOrDeviceChange,
        "timeline.megolmReasonMembershipOrDeviceChange",
    ),
    (
        TimelineMegolmSessionReason::EncryptionSettingsChanged,
        "timeline.megolmReasonEncryptionSettingsChanged",
    ),
    (
        TimelineMegolmSessionReason::ExplicitDiscard,
        "timeline.megolmReasonExplicitDiscard",
    ),
    (
        TimelineMegolmSessionReason::FullMemberListReload,
        "timeline.megolmReasonFullMemberListReload",
    ),
    (
        TimelineMegolmSessionReason::RoomSubscription,
        "timeline.megolmReasonRoomSubscription",
    ),
    (
        TimelineMegolmSessionReason::LimitedSyncResponse,
        "timeline.megolmReasonLimitedSyncResponse",
    ),
    (
        TimelineMegolmSessionReason::KeyShareFailure,
        "timeline.megolmReasonKeyShareFailure",
    ),
    (
        TimelineMegolmSessionReason::StoreMissing,
        "timeline.megolmReasonStoreMissing",
    ),
    (
        TimelineMegolmSessionReason::Invalidated,
        "timeline.megolmReasonInvalidated",
    ),
    (
        TimelineMegolmSessionReason::Unknown,
        "timeline.megolmReasonUnknown",
    ),
    (
        TimelineMegolmSessionReason::NotRetained,
        "timeline.megolmReasonNotRetained",
    ),
];

struct LocaleGuard<'a>(std::sync::MutexGuard<'a, ()>);

impl LocaleGuard<'_> {
    fn lock() -> Self {
        let guard = LOCALE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = i18n::set_locale(&LocaleSettings::default());
        Self(guard)
    }
}

impl Drop for LocaleGuard<'_> {
    fn drop(&mut self) {
        let _ = i18n::set_locale(&LocaleSettings::default());
        let _ = &self.0;
    }
}

struct Frame(Entity<SourceDialog>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(560.)).h(px(720.)).p_4().child(self.0.clone())
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
) -> (
    Entity<Store>,
    Entity<SourceDialog>,
    TimelineKey,
    &'a mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-message-source-{tag}-{}",
        std::process::id()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(AppState::default()))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let mut dialog = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            SourceDialog::new(
                store.clone(),
                key.clone(),
                "$event:example.invalid".into(),
                cx,
            )
        });
        dialog = Some(view.clone());
        let frame = cx.new(|_| Frame(view));
        Root::new(frame, window, cx)
    });
    draw(vcx);
    (store, dialog.expect("source dialog created"), key, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    for _ in 0..3 {
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

fn painted_texts(vcx: &mut VisualTestContext) -> Vec<String> {
    vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

fn emit_source(
    vcx: &mut VisualTestContext,
    store: &Entity<Store>,
    key: &TimelineKey,
    request_id: RequestId,
    source: TimelineMessageSource,
) {
    vcx.update(|_, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::MessageSourceLoaded {
                request_id,
                key: key.clone(),
                source: Box::new(source),
            }));
        });
    });
    draw(vcx);
}

fn sample_source(
    fingerprint: Option<&str>,
    index: Option<u32>,
    reason: Option<TimelineMegolmSessionReason>,
) -> TimelineMessageSource {
    TimelineMessageSource {
        event_id: "$event:example.invalid".into(),
        sender: Some("@member:example.invalid".into()),
        timestamp_ms: Some(1_700_000_000_000),
        body: Some("Synthetic message body".into()),
        in_reply_to_event_id: None,
        thread_root: None,
        is_redacted: false,
        is_edited: false,
        has_media: false,
        megolm_session_fingerprint: fingerprint.map(str::to_owned),
        megolm_message_index: index,
        megolm_session_rotation_reason: reason,
        original_json: None,
    }
}

#[test]
fn area7_catalogue_ids_resolve_in_every_shipped_language() {
    let _guard = LocaleGuard::lock();
    let mut reason_ids = HashSet::new();
    for (reason, expected_id) in ALL_REASONS {
        let actual = megolm_rotation_reason_id(reason);
        assert_eq!(actual, expected_id);
        assert!(reason_ids.insert(actual), "duplicate reason id {actual}");
    }

    let mut all_ids = vec![
        "timeline.copyMegolmSessionFingerprint",
        "timeline.megolmRotationReason",
    ];
    all_ids.extend(ALL_REASONS.iter().map(|(_, id)| *id));

    for id in all_ids {
        let en = i18n::tf_in("en", id, &[]);
        assert!(!en.trim().is_empty(), "en: empty text for {id}");
        assert_ne!(en.as_ref(), id, "en: missing catalogue id {id}");
        for tag in LOCALES {
            let localized = i18n::tf_in(tag, id, &[]);
            assert!(!localized.trim().is_empty(), "{tag}: empty text for {id}");
            assert_ne!(localized.as_ref(), id, "{tag}: missing catalogue id {id}");
            if tag != "en" {
                assert_ne!(
                    localized.as_ref(),
                    en.as_ref(),
                    "{tag}: fell back to English for {id}"
                );
            }
        }
    }
}

#[gpui::test]
fn source_dialog_copies_megolm_fingerprint_and_hides_absent_fields(cx: &mut TestAppContext) {
    let _guard = LocaleGuard::lock();
    let (store, dialog, key, vcx) = open(cx, "copy-and-visibility");
    let request_id = vcx.read(|cx| dialog.read(cx).request_id());

    // Starts in Loading state.
    let loading = painted_texts(vcx);
    assert!(
        loading
            .iter()
            .any(|s| s == i18n::t("timeline.loading").as_ref()),
        "expected loading text in {loading:?}"
    );

    // Mismatched request_id is ignored.
    emit_source(
        vcx,
        &store,
        &key,
        RequestId {
            connection_id: request_id.connection_id,
            sequence: request_id.sequence + 99,
        },
        sample_source(
            Some("IgnoredFp"),
            Some(1),
            Some(TimelineMegolmSessionReason::Initial),
        ),
    );
    assert!(
        painted_texts(vcx)
            .iter()
            .any(|s| s == i18n::t("timeline.loading").as_ref()),
        "stale response must not overwrite loading state"
    );

    // Unencrypted message: no Megolm fingerprint, copy button, index, or rotation reason.
    emit_source(
        vcx,
        &store,
        &key,
        request_id,
        sample_source(None, None, None),
    );
    let unencrypted = painted_texts(vcx);
    for hidden_id in [
        "timeline.megolmSessionFingerprint",
        "timeline.copyMegolmSessionFingerprint",
        "timeline.megolmMessageIndex",
        "timeline.megolmRotationReason",
    ] {
        let text = i18n::t(hidden_id);
        assert!(
            !unencrypted.iter().any(|s| s == text.as_ref()),
            "unencrypted source should not render {hidden_id}: {unencrypted:?}"
        );
    }
    assert!(
        vcx.update(|window, _| window.find_all("source-copy-megolm-fingerprint").is_empty()),
        "copy fingerprint button should not exist when fingerprint is absent"
    );

    // Empty fingerprint string is treated as absent.
    emit_source(
        vcx,
        &store,
        &key,
        request_id,
        sample_source(Some(""), Some(0), None),
    );
    let empty_fp = painted_texts(vcx);
    for hidden_id in [
        "timeline.megolmSessionFingerprint",
        "timeline.copyMegolmSessionFingerprint",
    ] {
        let text = i18n::t(hidden_id);
        assert!(
            !empty_fp.iter().any(|s| s == text.as_ref()),
            "empty fingerprint should not render {hidden_id}: {empty_fp:?}"
        );
    }
    assert!(
        vcx.update(|window, _| window.find_all("source-copy-megolm-fingerprint").is_empty()),
        "copy fingerprint button should not exist when fingerprint is empty"
    );

    // Encrypted message from another device: fingerprint + copy button + index, no rotation reason.
    let fp = "AbCdEfGhIjKl";
    emit_source(
        vcx,
        &store,
        &key,
        request_id,
        sample_source(Some(fp), Some(7), None),
    );
    let encrypted = painted_texts(vcx);
    for expected in [
        i18n::t("timeline.megolmSessionFingerprint").to_string(),
        fp.to_owned(),
        i18n::t("timeline.copyMegolmSessionFingerprint").to_string(),
        i18n::t("timeline.megolmMessageIndex").to_string(),
        "7".to_owned(),
    ] {
        assert!(
            encrypted.iter().any(|s| s == &expected),
            "missing {expected:?} in {encrypted:?}"
        );
    }
    assert!(
        !encrypted
            .iter()
            .any(|s| s == i18n::t("timeline.megolmRotationReason").as_ref()),
        "rotation reason should be hidden when None: {encrypted:?}"
    );

    // Clicking the copy button copies the exact Megolm session fingerprint.
    vcx.update(|window, cx| window.click("source-copy-megolm-fingerprint", cx));
    draw(vcx);
    let clipboard = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some(fp));

    // Failure event for the matching request switches to the error message.
    vcx.update(|_, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Failed {
                request_id,
                failure: CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::NotFound,
                },
            });
        });
    });
    draw(vcx);
    let failed = painted_texts(vcx);
    assert!(
        failed
            .iter()
            .any(|s| s == i18n::t("room.operationFailed").as_ref()),
        "expected failure text in {failed:?}"
    );
}

#[gpui::test]
fn source_dialog_renders_every_megolm_rotation_reason_in_every_language(cx: &mut TestAppContext) {
    let _guard = LocaleGuard::lock();
    let (store, dialog, key, vcx) = open(cx, "rotation-reasons");
    let request_id = vcx.read(|cx| dialog.read(cx).request_id());

    let en_copy = i18n::tf_in("en", "timeline.copyMegolmSessionFingerprint", &[]);
    let en_reason_label = i18n::tf_in("en", "timeline.megolmRotationReason", &[]);

    for (reason, reason_id) in ALL_REASONS {
        let en_reason = i18n::tf_in("en", reason_id, &[]);
        emit_source(
            vcx,
            &store,
            &key,
            request_id,
            sample_source(Some("Fp1234567890"), Some(3), Some(reason)),
        );

        for tag in LOCALES {
            let _ = i18n::set_locale(&LocaleSettings {
                language_tag: Some(tag.to_owned()),
                ..Default::default()
            });
            assert_eq!(i18n::language_tag(), tag);
            dialog.update(vcx, |_, cx| cx.notify());
            draw(vcx);

            let shown = painted_texts(vcx);
            let copy_text = i18n::t("timeline.copyMegolmSessionFingerprint");
            let reason_label = i18n::t("timeline.megolmRotationReason");
            let reason_text = i18n::t(reason_id);

            assert!(
                shown.iter().any(|s| s == copy_text.as_ref()),
                "{tag} ({reason:?}): missing copy button label {copy_text:?} in {shown:?}"
            );
            assert!(
                shown.iter().any(|s| s == reason_label.as_ref()),
                "{tag} ({reason:?}): missing rotation reason label {reason_label:?} in {shown:?}"
            );
            assert!(
                shown.iter().any(|s| s == reason_text.as_ref()),
                "{tag} ({reason:?}): missing rotation reason value {reason_text:?} in {shown:?}"
            );

            if tag != "en" {
                assert!(
                    !shown.iter().any(|s| s == en_copy.as_ref()),
                    "{tag} ({reason:?}): English copy label leaked into {shown:?}"
                );
                assert!(
                    !shown.iter().any(|s| s == en_reason_label.as_ref()),
                    "{tag} ({reason:?}): English rotation reason label leaked into {shown:?}"
                );
                assert!(
                    !shown.iter().any(|s| s == en_reason.as_ref()),
                    "{tag} ({reason:?}): English rotation reason value leaked into {shown:?}"
                );
            }
        }
    }

    // Pseudo-locale stretches the labels rather than keeping raw English.
    emit_source(
        vcx,
        &store,
        &key,
        request_id,
        sample_source(
            Some("Fp1234567890"),
            Some(3),
            Some(TimelineMegolmSessionReason::ExpiredTime),
        ),
    );
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("en-XA".to_owned()),
        ..Default::default()
    });
    dialog.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    let shown = painted_texts(vcx);
    for id in [
        "timeline.copyMegolmSessionFingerprint",
        "timeline.megolmRotationReason",
        "timeline.megolmReasonExpiredTime",
    ] {
        let pseudo = i18n::t(id);
        let en = i18n::tf_in("en", id, &[]);
        assert_ne!(pseudo.as_ref(), en.as_ref(), "en-XA did not stretch {id}");
        assert!(
            shown.iter().any(|s| s == pseudo.as_ref()),
            "en-XA: missing {pseudo:?} in {shown:?}"
        );
    }
}
