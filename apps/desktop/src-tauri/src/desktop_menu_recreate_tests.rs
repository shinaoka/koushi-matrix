//! #2626: placement of the experimental Recreate WebView menu item.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{
    AppMenuEntry, MENU_ID_RECREATE_WEBVIEW, MenuEntry, MenuToggleItem, app_menu_layout,
    desktop_menu_action_id, desktop_menu_items, set_recreate_webview_enabled_in,
};
use crate::webview_recreate::{
    BeginRejection, DeferReason, MAX_HANDOFF_BYTES, RecreateMenuSink, RendererCompletion,
    RendererHandoff, SwapHost, SwapOutcome, ViewportRestore, WebviewRecreateCoordinator,
    apply_swap_outcome, sync_menu_state,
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

#[derive(Clone)]
struct FakeToggleItem {
    enabled: Rc<Cell<bool>>,
}

impl MenuToggleItem for FakeToggleItem {
    fn set_enabled_state(&self, enabled: bool) {
        self.enabled.set(enabled);
    }
}

#[derive(Clone)]
struct FakeMenuEntry {
    id: &'static str,
    item: Option<FakeToggleItem>,
    children: Vec<FakeMenuEntry>,
}

impl MenuEntry for FakeMenuEntry {
    type Item = FakeToggleItem;

    fn entry_id(&self) -> &str {
        self.id
    }

    fn take_item(self) -> Option<Self::Item> {
        self.item
    }

    fn into_children(self) -> Option<Vec<Self>> {
        (!self.children.is_empty()).then_some(self.children)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MenuBridgeEvent {
    MenuEnabled(bool),
    NotifyFailedBeforeTeardown(u64),
}

struct FakeMenuBar {
    recreate_enabled: Rc<Cell<bool>>,
    entries: Vec<FakeMenuEntry>,
    events: RefCell<Vec<MenuBridgeEvent>>,
}

impl FakeMenuBar {
    fn with_recreate_item() -> Self {
        let recreate_enabled = Rc::new(Cell::new(true));
        let entries = vec![FakeMenuEntry {
            id: "app",
            item: None,
            children: vec![FakeMenuEntry {
                id: MENU_ID_RECREATE_WEBVIEW,
                item: Some(FakeToggleItem {
                    enabled: Rc::clone(&recreate_enabled),
                }),
                children: Vec::new(),
            }],
        }];
        Self {
            recreate_enabled,
            entries,
            events: RefCell::new(Vec::new()),
        }
    }

    fn is_enabled(&self) -> bool {
        self.recreate_enabled.get()
    }

    fn take_events(&self) -> Vec<MenuBridgeEvent> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}

impl RecreateMenuSink for FakeMenuBar {
    fn set_recreate_webview_enabled(&self, enabled: bool) {
        assert!(set_recreate_webview_enabled_in(
            self.entries.clone(),
            enabled
        ));
        self.events
            .borrow_mut()
            .push(MenuBridgeEvent::MenuEnabled(enabled));
    }

    fn notify_failed_before_teardown(&self, attempt: u64) {
        self.events
            .borrow_mut()
            .push(MenuBridgeEvent::NotifyFailedBeforeTeardown(attempt));
    }
}

struct ScriptedHost {
    retire_err: Cell<Option<&'static str>>,
    create_err: Cell<Option<&'static str>>,
}

impl SwapHost for ScriptedHost {
    fn retire_main_webview(&self) -> Result<(), &'static str> {
        self.retire_err.take().map_or(Ok(()), Err)
    }

    fn create_main_webview(&self) -> Result<(), &'static str> {
        self.create_err.get().map_or(Ok(()), Err)
    }
}

#[test]
fn sync_menu_disables_recreate_item_during_attempts_and_reenables_when_idle() {
    let coordinator = WebviewRecreateCoordinator::new(true);
    let menu = FakeMenuBar::with_recreate_item();
    let host = ScriptedHost {
        retire_err: Cell::new(None),
        create_err: Cell::new(None),
    };
    let completion = RendererCompletion {
        selection_matched: true,
        viewport_restore: ViewportRestore::LiveEdge,
        viewport_entries: 0,
        reveal_ms: 1,
    };

    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());

    // Claim -> disabled; defer -> re-enabled.
    let attempt = coordinator.claim().unwrap();
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert!(coordinator.record_deferred(attempt, DeferReason::DraftPersistencePending));
    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());

    // Oversized handoff rejects before teardown and returns to idle -> re-enabled.
    let attempt = coordinator.claim().unwrap();
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    let oversized = RendererHandoff {
        viewport: serde_json::Value::String("x".repeat(MAX_HANDOFF_BYTES + 1)),
        ..RendererHandoff::default()
    };
    assert_eq!(
        coordinator.begin(attempt, oversized),
        Err(BeginRejection::HandoffTooLarge)
    );
    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());

    // Normal swap stays disabled across preparing, tearing down, creating, and awaiting renderer.
    let attempt = coordinator.claim().unwrap();
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert_eq!(
        coordinator.begin(attempt, RendererHandoff::default()),
        Ok(attempt)
    );
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::Created { attempt }
    );
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert!(coordinator.take_handoff().is_some());
    assert!(coordinator.complete(completion));
    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());

    // Failure after teardown keeps the item disabled until retry succeeds and completes.
    host.create_err.set(Some("create_failed"));
    let attempt = coordinator.claim().unwrap();
    assert_eq!(
        coordinator.begin(attempt, RendererHandoff::default()),
        Ok(attempt)
    );
    assert_eq!(
        coordinator.run_swap(attempt, &host),
        SwapOutcome::FailedAfterTeardown
    );
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    host.create_err.set(None);
    assert_eq!(
        coordinator.retry_after_teardown(&host),
        SwapOutcome::Created { attempt }
    );
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert!(coordinator.take_handoff().is_some());
    assert!(coordinator.complete(completion));
    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());

    // Unsupported platform keeps the item disabled; a menu without the item is a no-op.
    let unsupported = WebviewRecreateCoordinator::new(false);
    sync_menu_state(&menu, &unsupported);
    assert!(!menu.is_enabled());
    assert!(!set_recreate_webview_enabled_in(
        Vec::<FakeMenuEntry>::new(),
        true
    ));
}

#[test]
fn retire_failure_notifies_surviving_renderer_before_reenabling_and_admits_retry() {
    let coordinator = WebviewRecreateCoordinator::new(true);
    let menu = FakeMenuBar::with_recreate_item();
    let host = ScriptedHost {
        retire_err: Cell::new(Some("close_failed")),
        create_err: Cell::new(None),
    };
    let completion = RendererCompletion {
        selection_matched: true,
        viewport_restore: ViewportRestore::LiveEdge,
        viewport_entries: 0,
        reveal_ms: 1,
    };

    // First attempt is claimed and admitted, then retire_main_webview() fails.
    let first = coordinator.claim().unwrap();
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert_eq!(
        coordinator.begin(first, RendererHandoff::default()),
        Ok(first)
    );
    menu.take_events();

    let outcome = coordinator.run_swap(first, &host);
    assert_eq!(
        outcome,
        SwapOutcome::FailedBeforeTeardown { attempt: first }
    );
    apply_swap_outcome(&menu, &coordinator, outcome);

    // Surviving renderer is notified BEFORE the menu item is re-enabled.
    assert_eq!(
        menu.take_events(),
        vec![
            MenuBridgeEvent::NotifyFailedBeforeTeardown(first),
            MenuBridgeEvent::MenuEnabled(true),
        ]
    );
    assert!(menu.is_enabled());

    // Claim is immediately free: a subsequent menu pick is admitted and completes.
    let second = coordinator
        .claim()
        .expect("next attempt claims immediately");
    assert_eq!(second, first + 1);
    sync_menu_state(&menu, &coordinator);
    assert!(!menu.is_enabled());
    assert_eq!(
        coordinator.begin(second, RendererHandoff::default()),
        Ok(second)
    );
    let second_outcome = coordinator.run_swap(second, &host);
    assert_eq!(second_outcome, SwapOutcome::Created { attempt: second });
    apply_swap_outcome(&menu, &coordinator, second_outcome);
    assert!(!menu.is_enabled());
    assert!(coordinator.take_handoff().is_some());
    assert!(coordinator.complete(completion));
    sync_menu_state(&menu, &coordinator);
    assert!(menu.is_enabled());
}
