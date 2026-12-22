//! What the right column can show besides a thread.
//!
//! `open` puts a panel there (from any view), replacing a thread or another
//! panel. The window owns the header with the title and the close button; a
//! panel is only its body and scrolls by itself. Panels of a room close when
//! another room is opened.

use gpui_kit::*;

mod people;
mod room_info;
mod ui;

use crate::{i18n::t, shortcuts::Target, store::Store};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Panel {
    RoomInfo { room_id: String },
    People { room_id: String },
    Member { room_id: String, user_id: String },
    Pinned { room_id: String },
    Files { room_id: String },
    Threads { room_id: String },
    Activity,
    Saved,
    ScheduledSends,
}

impl Panel {
    /// The room the panel belongs to; `None` for account-wide ones.
    pub fn room_id(&self) -> Option<&str> {
        match self {
            Panel::RoomInfo { room_id }
            | Panel::People { room_id }
            | Panel::Member { room_id, .. }
            | Panel::Pinned { room_id }
            | Panel::Files { room_id }
            | Panel::Threads { room_id } => Some(room_id),
            Panel::Activity | Panel::Saved | Panel::ScheduledSends => None,
        }
    }

    pub fn title(&self) -> SharedString {
        match self {
            Panel::RoomInfo { .. } => t("room.roomInfo"),
            Panel::People { .. } | Panel::Member { .. } => t("room.people"),
            Panel::Pinned { .. } => t("timeline.pinnedMessages"),
            Panel::Files { .. } => t("files.title"),
            Panel::Threads { .. } => t("threads.title"),
            Panel::Activity => t("workspace.activity"),
            Panel::Saved => t("savedMessages.title"),
            Panel::ScheduledSends => t("scheduled.title"),
        }
    }

    pub fn build(&self, store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
        let _ = (&store, &window);
        match self {
            Panel::RoomInfo { room_id } => {
                cx.new(|cx| room_info::RoomInfoPanel::new(store, room_id.clone(), window, cx))
                    .into()
            }
            _ => cx.new(|_| Stub).into(),
        }
    }
}

struct Stub;

impl Render for Stub {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_3().child("…")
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
