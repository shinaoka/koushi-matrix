//! What the right column can show besides a thread.
//!
//! `open` puts a panel there (from any view), replacing a thread or another
//! panel. The window owns the header with the title and the close button; a
//! panel is only its body and scrolls by itself. Panels of a room close when
//! another room is opened.

use gpui_kit::*;

use crate::{shortcuts::Target, store::Store};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Panel {}

impl Panel {
    /// The room the panel belongs to; `None` for account-wide ones.
    pub fn room_id(&self) -> Option<&str> {
        match *self {}
    }

    pub fn title(&self) -> SharedString {
        match *self {}
    }

    pub fn build(&self, _store: Entity<Store>, _window: &mut Window, _cx: &mut App) -> AnyView {
        match *self {}
    }
}

/// Shows `panel` in the right column of the window.
pub fn open(panel: Panel, cx: &mut App) {
    with_app(cx, move |app, window, cx| app.open_panel(panel, window, cx));
}

pub fn close(cx: &mut App) {
    with_app(cx, |app, _, cx| app.close_panel(cx));
}

/// Deferred, because the caller may be a view the window is updating.
fn with_app(
    cx: &mut App,
    run: impl FnOnce(&mut crate::app::KoushiApp, &mut Window, &mut Context<crate::app::KoushiApp>)
    + 'static,
) {
    cx.defer(move |cx| {
        let Some(target) = cx.try_global::<Target>() else {
            return;
        };
        let (window, app) = (target.window, target.app.clone());
        let _ = window.update(cx, |_, window, cx| {
            let _ = app.update(cx, |app, cx| run(app, window, cx));
        });
    });
}
