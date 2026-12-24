//! The delete-confirmation alert dialog opens from a row's toolbar and displays
//! the localized explanation text.

extern crate gpui_kit as gpui;

use std::sync::Arc;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Role, SharedString,
    Styled as _, TestAppContext, VisualTestContext, Window, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    protocol::{
        AccountKey, TimelineEvent, TimelineGeneration, TimelineItem, TimelineItemId, TimelineKey,
    },
    state::{AppState, LocaleSettings},
};
use koushi_gpui_client::{
    i18n::{self, tf_in},
    media::MediaCache,
    store::{Store, StoreEvent},
    timeline_view::TimelineView,
};

struct Frame(Entity<TimelineView>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(800.)).h(px(600.)).flex().child(self.0.clone())
    }
}

fn event_id(n: u32) -> String {
    format!("$e{n}:example.invalid")
}

fn date_divider() -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Synthetic { synthetic_id: "date-divider-1".into() },
        "timestamp_ms": 1_700_000_000_000u64,
        "in_reply_to_event_id": null,
    }))
    .unwrap()
}

fn message(n: u32, can_redact: bool) -> TimelineItem {
    serde_json::from_value(serde_json::json!({
        "id": TimelineItemId::Event { event_id: event_id(n) },
        "sender": "@me:example.invalid",
        "sender_label": "Me",
        "body": format!("Message {n}"),
        "timestamp_ms": 1_700_000_000_000u64 + u64::from(n) * 60_000,
        "in_reply_to_event_id": null,
        "can_react": true,
        "can_redact": can_redact,
    }))
    .unwrap()
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..4 {
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
}

#[gpui::test]
fn delete_confirmation_dialog_displays_localized_explanation(cx: &mut TestAppContext) {
    let en_title = tf_in("en", "timeline.redactMessage", &[]);
    let en_confirm = tf_in("en", "timeline.redactMessageConfirm", &[]);
    let ja_title = tf_in("ja", "timeline.redactMessage", &[]);
    let ja_confirm = tf_in("ja", "timeline.redactMessageConfirm", &[]);
    assert_ne!(ja_title, en_title);
    assert_ne!(ja_confirm, en_confirm);

    i18n::set_locale(&LocaleSettings {
        language_tag: Some("ja".into()),
        ..Default::default()
    });
    assert_eq!(i18n::language_tag(), "ja");

    cx.update(gpui_kit::init);
    // Core wakes tasks from threads of its own.
    cx.executor().allow_parking();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-delete-confirm-{}", std::process::id()));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let mut state = AppState::default();
    state.settings.values.locale.language_tag = Some("ja".into());
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(state))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    cx.run_until_parked();
    let media = cx.new(|_| MediaCache::new(store.clone()));
    let key = TimelineKey::room(
        AccountKey("@me:example.invalid".into()),
        "!room:example.invalid",
    );
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let timeline = cx.new(|cx| TimelineView::new(store.clone(), media, key.clone(), cx));
        let frame = cx.new(|_| Frame(timeline));
        Root::new(frame, window, cx)
    });
    // Put a date divider above the target message so "row" unambiguously names
    // it and its floating toolbar (top -10px) sits cleanly inside the viewport.
    let target_id = event_id(1);
    vcx.update(|window, cx| {
        store.update(cx, |_, cx| {
            cx.emit(StoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: None,
                key,
                actor_generation: 1,
                generation: TimelineGeneration(1),
                items: vec![date_divider(), message(1, true)],
            }))
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    // Hover the redactable row so its toolbar renders, then click the delete button.
    let row_center = vcx
        .debug_bounds("row")
        .expect("target row is drawn")
        .center();
    vcx.simulate_mouse_move(row_center, None, Default::default());
    settle(vcx);

    let delete_id = SharedString::from(format!("{target_id}:delete"));
    vcx.update(|window, cx| window.click(delete_id.clone(), cx));
    settle(vcx);

    assert!(
        vcx.debug_bounds("dialog-0").is_some(),
        "the delete confirmation alert dialog should be painted"
    );
    let alerts: Vec<_> = vcx.update(|window, _| {
        window
            .elements()
            .into_iter()
            .filter(|node| node.role() == Some(Role::AlertDialog))
            .collect()
    });
    assert_eq!(alerts.len(), 1, "expected one alert dialog: {alerts:?}");
    let alert = &alerts[0];
    assert!(alert.visible(), "alert dialog should be visible: {alert:?}");
    assert_eq!(alert.label(), Some(ja_title.as_ref()));
    assert_eq!(alert.description(), Some(ja_confirm.as_ref()));
}
