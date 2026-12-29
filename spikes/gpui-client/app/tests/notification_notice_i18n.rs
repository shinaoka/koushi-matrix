//! The unsupported-platform notification notice resolves through the message
//! catalogue in every shipped language (#2664).

extern crate gpui_kit as gpui;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, base::test_support::texts, component::Root, div, px,
};
use koushi_gpui_bridge::{
    Bridge, BridgeMsg,
    state::{AppState, LocaleSettings},
};
use koushi_gpui_client::{i18n, settings::NotificationsPage, store::Store};

static LOCALE_LOCK: Mutex<()> = Mutex::new(());

const NOTICE_ID: &str = "settings.notificationsOsUnsupported";
const LOCALES: [&str; 5] = ["en", "ja", "ko", "zh-Hans", "zh-Hant"];

struct Frame(Entity<NotificationsPage>);

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(720.)).h(px(640.)).p_4().child(self.0.clone())
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    tag: &str,
) -> (Entity<NotificationsPage>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "koushi-gpui-notifications-i18n-{tag}-{}",
        std::process::id()
    ));
    let (bridge, rx) = Bridge::start(dir).unwrap();
    drop(rx);
    let msgs = futures::stream::iter(vec![BridgeMsg::State(Arc::new(AppState::default()))]);
    let store = cx.new(|cx| Store::new(bridge, msgs, cx));
    let mut page = None;
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| NotificationsPage::new(store.clone(), window, cx));
        page = Some(view.clone());
        let frame = cx.new(|_| Frame(view));
        Root::new(frame, window, cx)
    });
    draw(vcx);
    (page.expect("page created"), vcx)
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

#[gpui::test]
fn unsupported_platform_notice_renders_localized_text_in_every_language(cx: &mut TestAppContext) {
    let _guard = LOCALE_LOCK.lock().unwrap();
    let en_notice = i18n::tf_in("en", NOTICE_ID, &[]);
    assert_ne!(en_notice.as_ref(), NOTICE_ID);

    let (page, vcx) = open(cx, "every-language");
    page.update(vcx, |page, cx| {
        page.set_os_notifications_supported(false, cx);
    });
    draw(vcx);

    let mut seen = HashSet::new();
    for tag in LOCALES {
        let _ = i18n::set_locale(&LocaleSettings {
            language_tag: Some(tag.to_owned()),
            ..Default::default()
        });
        assert_eq!(i18n::language_tag(), tag);
        // Trigger a fresh render with the new locale.
        page.update(vcx, |_, cx| cx.notify());
        draw(vcx);

        let expected = i18n::t(NOTICE_ID);
        assert!(!expected.trim().is_empty(), "{tag}: empty notice");
        assert_ne!(expected.as_ref(), NOTICE_ID, "{tag}: missing catalogue id");
        if tag != "en" {
            assert_ne!(
                expected.as_ref(),
                en_notice.as_ref(),
                "{tag}: fell back to English"
            );
        }
        assert!(seen.insert(expected.to_string()), "{tag}: duplicate text");

        let shown = painted_texts(vcx);
        assert!(
            shown.iter().any(|text| text == expected.as_ref()),
            "{tag}: expected {expected:?} in {shown:?}"
        );
        if tag != "en" {
            assert!(
                !shown.iter().any(|text| text == en_notice.as_ref()),
                "{tag}: English notice leaked into {shown:?}"
            );
        }
    }

    // Pseudo-locale stretches the notice rather than keeping raw English.
    let _ = i18n::set_locale(&LocaleSettings {
        language_tag: Some("en-XA".to_owned()),
        ..Default::default()
    });
    page.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    let pseudo = i18n::t(NOTICE_ID);
    assert_ne!(pseudo.as_ref(), en_notice.as_ref());
    let shown = painted_texts(vcx);
    assert!(
        shown.iter().any(|text| text == pseudo.as_ref()),
        "en-XA: expected {pseudo:?} in {shown:?}"
    );

    // Supported platforms do not paint the unsupported-platform notice.
    let _ = i18n::set_locale(&LocaleSettings::default());
    page.update(vcx, |page, cx| {
        page.set_os_notifications_supported(true, cx);
    });
    draw(vcx);
    let shown = painted_texts(vcx);
    assert!(
        !shown.iter().any(|text| text == en_notice.as_ref()),
        "supported platform should hide notice: {shown:?}"
    );
}
