//! #2626: placement of the experimental Recreate WebView menu item.

use super::{
    AppMenuEntry, MENU_ID_RECREATE_WEBVIEW, app_menu_layout, desktop_menu_action_id,
    desktop_menu_items,
};

#[cfg(target_os = "macos")]
#[test]
fn macos_app_menu_offers_recreate_webview_above_quit() {
    use super::{localized, native_menu_label_ids};

    let layout = app_menu_layout();
    let item = layout
        .iter()
        .position(|entry| *entry == AppMenuEntry::Item(MENU_ID_RECREATE_WEBVIEW))
        .expect("Recreate WebView is in the app (Koushi) menu");
    let quit = layout
        .iter()
        .position(|entry| *entry == AppMenuEntry::Quit)
        .expect("Quit is in the app menu");
    assert!(item < quit);
    assert_eq!(layout.first(), Some(&AppMenuEntry::About));

    let declared = desktop_menu_items()
        .into_iter()
        .find(|item| item.id == MENU_ID_RECREATE_WEBVIEW)
        .expect("declared menu item");
    // The app menu only, never Help or Window.
    assert_eq!(declared.menu, "app");
    assert_eq!(declared.label_key, "menu.recreateWebview");
    assert_eq!(declared.label, "Recreate WebView (Experimental)");
    assert!(declared.accelerator.is_empty(), "never fired by a shortcut");
    assert!(native_menu_label_ids().contains(&"menu.recreateWebview".to_owned()));
    assert_eq!(
        localized(&Default::default(), "menu.recreateWebview"),
        "Recreate WebView (Experimental)"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn other_platforms_do_not_offer_recreate_webview() {
    assert!(!app_menu_layout().contains(&AppMenuEntry::Item(MENU_ID_RECREATE_WEBVIEW)));
    assert!(
        desktop_menu_items()
            .iter()
            .all(|item| item.id != MENU_ID_RECREATE_WEBVIEW)
    );
}

#[test]
fn the_pick_is_handled_natively_not_as_a_plain_menu_action() {
    // The menu handler claims the attempt before the renderer hears of it, so
    // the generic action mapping must not forward the pick a second time.
    assert_eq!(desktop_menu_action_id(MENU_ID_RECREATE_WEBVIEW), None);
}

#[test]
fn every_app_menu_item_is_declared_in_the_app_menu() {
    for entry in app_menu_layout() {
        if let AppMenuEntry::Item(id) = entry {
            let declared = desktop_menu_items()
                .into_iter()
                .find(|item| item.id == id)
                .unwrap_or_else(|| panic!("{id} is declared"));
            assert_eq!(declared.menu, "app", "{id}");
        }
    }
}
