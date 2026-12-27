//! Timeline notice lines resolve their catalog ids in every language (#2749).

extern crate gpui_kit as gpui;

use std::sync::{Arc, Mutex};

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, base::test_support::texts, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineEvent, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::AppState,
};
use koushi_gpui_client::{
    i18n::{self, tf},
    media::MediaCache,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};
use koushi_state::{
    CatalogLocale, LocaleSettings, TimelineNoticeI18nKey, TimelineNoticeValues,
    timeline_notice_text,
};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

struct Frame(Entity<TimelineView>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(800.)).h(px(1200.)).flex().child(self.0.clone())
    }
}

const MEMBERSHIP_KEYS: [TimelineNoticeI18nKey; 15] = [
    TimelineNoticeI18nKey::MemberJoined,
    TimelineNoticeI18nKey::MemberLeft,
    TimelineNoticeI18nKey::MemberInvitationRejected,
    TimelineNoticeI18nKey::MemberKnocked,
    TimelineNoticeI18nKey::MemberKnockRetracted,
    TimelineNoticeI18nKey::MemberUpdated,
    TimelineNoticeI18nKey::MemberChanged,
    TimelineNoticeI18nKey::MemberInvited,
    TimelineNoticeI18nKey::MemberInvitationRevoked,
    TimelineNoticeI18nKey::MemberKnockAccepted,
    TimelineNoticeI18nKey::MemberKnockDenied,
    TimelineNoticeI18nKey::MemberKicked,
    TimelineNoticeI18nKey::MemberKickedAndBanned,
    TimelineNoticeI18nKey::MemberBanned,
    TimelineNoticeI18nKey::MemberUnbanned,
];

const LOCALES: [CatalogLocale; 5] = [
    CatalogLocale::En,
    CatalogLocale::Ja,
    CatalogLocale::Ko,
    CatalogLocale::ZhHans,
    CatalogLocale::ZhHant,
];

const VALUES: TimelineNoticeValues<'static> = TimelineNoticeValues {
    sender: "Alice",
    value: "Bob",
    old_name: "Room A",
    new_name: "Room B",
};

fn notice_item(
    index: usize,
    key: TimelineNoticeI18nKey,
    value: Option<&str>,
    old_name: Option<&str>,
    new_name: Option<&str>,
) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: format!("$notice-{index}:example.invalid") },
        "sender": "@alice:example.invalid",
        "sender_label": "Alice",
        "body": "Alice fallback",
        "message_kind": "notice",
        "notice_i18n": {
            "key": key.catalog_id(),
            "value": value,
            "old_name": old_name,
            "new_name": new_name,
        },
        "timestamp_ms": 1_700_000_000_000u64 + index as u64 * 60_000,
        "in_reply_to_event_id": null,
    }))
    .unwrap()
}

fn open(
    cx: &mut TestAppContext,
    items: Vec<TimelineItem>,
) -> (&mut VisualTestContext, std::path::PathBuf) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!("koushi-gpui-notice-lines-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir.clone()).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(AppState::default()))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline =
            cx.new(|cx| TimelineView::new(store.clone(), media.clone(), key.clone(), cx));
        let frame = cx.new(|_| Frame(timeline));
        Root::new(frame, window, cx)
    });
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: None,
                key,
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items,
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    (vcx, dir)
}

fn painted_texts(vcx: &mut VisualTestContext) -> Vec<String> {
    vcx.update(|window, _| {
        texts(window)
            .iter()
            .map(|line| line.text().to_string())
            .collect()
    })
}

#[gpui_kit::test]
fn every_membership_line_resolves_in_every_language(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap();
    for locale in LOCALES {
        let tag = serde_json::to_value(locale).unwrap();
        let tag = tag.as_str().unwrap();
        let _ = i18n::set_locale(&LocaleSettings {
            language_tag: Some(tag.to_owned()),
            ..Default::default()
        });
        for key in MEMBERSHIP_KEYS {
            let id = key.catalog_id();
            let expected = timeline_notice_text(locale, key, VALUES);
            let rendered = tf(
                id,
                &[
                    ("sender", "Alice"),
                    ("value", "Bob"),
                    ("oldName", "Room A"),
                    ("newName", "Room B"),
                ],
            );
            assert_eq!(rendered.as_ref(), expected, "{id} in {tag}");
        }
    }
    let _ = i18n::set_locale(&LocaleSettings::default());
    let _ = cx;
}

#[gpui_kit::test]
fn japanese_membership_lines_render_as_full_sentences(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap();
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("ja".into()),
        ..Default::default()
    });
    let items = MEMBERSHIP_KEYS
        .into_iter()
        .enumerate()
        .map(|(index, key)| {
            let value = (key.subject_is_value()
                || matches!(
                    key,
                    TimelineNoticeI18nKey::MemberInvited
                        | TimelineNoticeI18nKey::MemberInvitationRevoked
                        | TimelineNoticeI18nKey::MemberKnockAccepted
                        | TimelineNoticeI18nKey::MemberKnockDenied
                        | TimelineNoticeI18nKey::MemberKicked
                        | TimelineNoticeI18nKey::MemberKickedAndBanned
                        | TimelineNoticeI18nKey::MemberBanned
                        | TimelineNoticeI18nKey::MemberUnbanned
                ))
            .then_some("Bob");
            notice_item(index, key, value, None, None)
        })
        .collect();
    let (vcx, _dir) = open(cx, items);
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let shown = painted_texts(vcx);
    let expected = MEMBERSHIP_KEYS
        .into_iter()
        .flat_map(|key| {
            let full = timeline_notice_text(CatalogLocale::Ja, key, VALUES);
            let subject = if key.subject_is_value() {
                "Bob"
            } else {
                "Alice"
            };
            assert!(full.starts_with(subject), "{full}");
            let rest = full.strip_prefix(subject).unwrap().trim_start();
            [subject.to_owned(), rest.to_owned()]
        })
        .collect::<Vec<_>>();
    assert_eq!(shown, expected);
    assert!(
        !shown.iter().any(|text| text.contains("Bob was invited")),
        "{shown:#?}"
    );
    let _ = i18n::set_locale(&LocaleSettings::default());
}

#[gpui_kit::test]
fn japanese_room_and_profile_lines_read_as_sentences(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap();
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("ja".into()),
        ..Default::default()
    });
    let cases = [
        (
            TimelineNoticeI18nKey::RoomCreate,
            None,
            None,
            None,
            "Aliceがルームを作成しました",
        ),
        (
            TimelineNoticeI18nKey::RoomUpgraded,
            None,
            None,
            None,
            "Aliceがこのルームを新しいルームに置き換えました",
        ),
        (
            TimelineNoticeI18nKey::RoomNameChangedGeneric,
            None,
            None,
            None,
            "Aliceがルーム名を変更しました",
        ),
        (
            TimelineNoticeI18nKey::RoomNameChanged,
            None,
            Some("Room A"),
            Some("Room B"),
            "Aliceがルーム名を「Room A」から「Room B」に変更しました",
        ),
        (
            TimelineNoticeI18nKey::RoomTopicSet,
            Some("Topic A"),
            None,
            None,
            "Aliceがトピックを「Topic A」に設定しました",
        ),
        (
            TimelineNoticeI18nKey::RoomThirdPartyInvite,
            Some("Carol"),
            None,
            None,
            "AliceがCarolを招待しました",
        ),
        (
            TimelineNoticeI18nKey::ProfileDisplayNameChanged,
            None,
            None,
            None,
            "Aliceが表示名を変更しました",
        ),
    ];
    let items = cases
        .iter()
        .enumerate()
        .map(|(index, (key, value, old, new, _))| notice_item(index, *key, *value, *old, *new))
        .collect();
    let (vcx, _dir) = open(cx, items);
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let shown = painted_texts(vcx);
    let expected = cases
        .into_iter()
        .flat_map(|(_, _, _, _, full)| {
            let rest = full.strip_prefix("Alice").unwrap().trim_start();
            ["Alice".to_owned(), rest.to_owned()]
        })
        .collect::<Vec<_>>();
    assert_eq!(shown, expected);
    let _ = i18n::set_locale(&LocaleSettings::default());
}

#[gpui_kit::test]
fn pseudo_locale_does_not_repeat_the_actor_name(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap();
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("en-XA".into()),
        ..Default::default()
    });
    let items = vec![notice_item(
        0,
        TimelineNoticeI18nKey::MemberInvited,
        Some("Bob"),
        None,
        None,
    )];
    let (vcx, _dir) = open(cx, items);
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let shown = painted_texts(vcx);
    assert_eq!(shown.len(), 2, "{shown:#?}");
    assert_eq!(shown[0], "Alice");
    assert!(!shown[1].contains("Alice"), "{shown:#?}");
    let _ = i18n::set_locale(&LocaleSettings::default());
}
