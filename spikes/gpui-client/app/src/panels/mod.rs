//! What the right column can show besides a thread.
//!
//! `open` puts a panel there (from any view), replacing a thread or another
//! panel. The window owns the header with the title and the close button; a
//! panel is only its body and scrolls by itself. Panels of a room close when
//! another room is opened.

use gpui_kit::*;

pub mod activity;
pub mod document;
pub mod files;
mod lists;
pub mod member;
mod people;
pub mod room_info;
pub mod saved;
pub mod scheduled;
pub mod space_info;
pub(crate) mod ui;

use crate::{
    i18n::{t, tf, tn},
    shortcuts::Target,
    store::Store,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Panel {
    RoomInfo {
        room_id: String,
    },
    People {
        room_id: String,
    },
    /// The members of a room or space with the invitation ready: the invite
    /// field of a space, the invite dialog of a room.
    Invite {
        room_id: String,
    },
    Member {
        room_id: String,
        user_id: String,
    },
    Pinned {
        room_id: String,
    },
    Files {
        room_id: String,
    },
    Threads {
        room_id: String,
    },
    Activity,
    Saved,
    ScheduledSends,
    /// A `.md` attachment shown as a document.
    Document {
        room_id: String,
        event_id: String,
        filename: String,
        thread_root_event_id: Option<String>,
    },
    /// Two versions of a `.md` attachment compared.
    DocumentDiff {
        room_id: String,
        filename: String,
        previous_event_id: String,
        previous_version: u32,
        current_event_id: String,
        current_version: u32,
    },
}

impl Panel {
    /// The room or space the panel belongs to; `None` for account-wide ones.
    pub fn room_id(&self) -> Option<&str> {
        match self {
            Panel::RoomInfo { room_id }
            | Panel::People { room_id }
            | Panel::Invite { room_id }
            | Panel::Member { room_id, .. }
            | Panel::Pinned { room_id }
            | Panel::Files { room_id }
            | Panel::Document { room_id, .. }
            | Panel::DocumentDiff { room_id, .. } => Some(room_id),
            // The key of the threads list may name Home or a space instead.
            Panel::Threads { room_id } => {
                if room_id == "home" {
                    None
                } else if let Some(space_id) = room_id.strip_prefix("space:") {
                    (!space_id.is_empty()).then_some(space_id)
                } else {
                    Some(room_id.as_str())
                }
            }
            Panel::Activity | Panel::Saved | Panel::ScheduledSends => None,
        }
    }

    /// Whether choosing Home, a space, or a room closes this panel.
    /// In a narrow window any panel covers the conversation; in a wide one,
    /// panels without a room are left behind, while a room's or space's own
    /// panel stays until navigation leaves that room or space.
    pub fn closes_on_select(&self, narrow: bool) -> bool {
        narrow || self.room_id().is_none()
    }

    /// Whether moving from `(beside_room, beside_space)` to
    /// `(active_room, active_space)` makes this panel stale.
    pub fn is_stale_after_move(
        &self,
        beside_room: Option<&str>,
        beside_space: Option<&str>,
        active_room: Option<&str>,
        active_space: Option<&str>,
        narrow: bool,
    ) -> bool {
        let moved = active_room != beside_room || active_space != beside_space;
        if !moved {
            return false;
        }
        if narrow {
            return true;
        }
        match self.room_id() {
            // A space's own panels stand beside any of its rooms.
            Some(room) => active_room != Some(room) && active_space != Some(room),
            None => true,
        }
    }

    pub fn title(&self) -> SharedString {
        match self {
            Panel::RoomInfo { .. } => t("room.roomInfo"),
            Panel::People { .. } | Panel::Invite { .. } => t("panel.people"),
            Panel::Member { .. } => t("panel.profile"),
            Panel::Pinned { .. } => t("timeline.pinnedMessages"),
            Panel::Files { .. } => t("files.title"),
            Panel::Threads { .. } => t("threads.title"),
            Panel::Activity => t("workspace.activity"),
            Panel::Saved => t("savedMessages.title"),
            Panel::ScheduledSends => t("scheduled.title"),
            Panel::Document { filename, .. } => filename.clone().into(),
            Panel::DocumentDiff {
                previous_version, ..
            } => tf(
                "timeline.mediaDocumentDiffWithPrevious",
                &[("version", &previous_version.to_string())],
            ),
        }
    }

    /// The title with Core's state at hand: the info panel of a space is not
    /// the one of a room.
    pub fn title_in(&self, state: &koushi_gpui_bridge::state::AppState) -> SharedString {
        match self {
            Panel::RoomInfo { room_id } if space_info::space_of(state, room_id).is_some() => {
                t("panel.spaceInfo")
            }
            _ => self.title(),
        }
    }

    /// A muted line for the header next to the title: the member count of a
    /// room. A space's own panel draws its count itself.
    pub fn subtitle(&self, state: &koushi_gpui_bridge::state::AppState) -> Option<SharedString> {
        let (Panel::People { room_id } | Panel::Invite { room_id }) = self else {
            return None;
        };
        if space_info::space_of(state, room_id).is_some() {
            return None;
        }
        let members = state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == *room_id)?
            .members
            .iter()
            .filter(|m| m.membership == koushi_gpui_bridge::state::RoomMemberMembership::Joined)
            .count();
        Some(tn("people.memberCount", members as u64))
    }

    pub fn build(&self, store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
        self.build_with_invite_resume(store, false, window, cx)
    }

    pub(crate) fn build_with_invite_resume(
        &self,
        store: Entity<Store>,
        resume_invite: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        match self {
            Panel::RoomInfo { room_id }
                if space_info::space_of(store.read(cx).state(), room_id).is_some() =>
            {
                cx.new(|cx| space_info::SpaceInfoPanel::new(store, room_id.clone(), window, cx))
                    .into()
            }
            Panel::RoomInfo { room_id } => cx
                .new(|cx| room_info::RoomInfoPanel::new(store, room_id.clone(), window, cx))
                .into(),
            Panel::People { room_id } | Panel::Invite { room_id } => {
                let invite = matches!(self, Panel::Invite { .. });
                if space_info::space_of(store.read(cx).state(), room_id).is_some() {
                    return cx
                        .new(|cx| {
                            crate::space_members::SpaceMembers::new(
                                store,
                                room_id.clone(),
                                invite,
                                window,
                                cx,
                            )
                        })
                        .into();
                }
                if invite {
                    let (store, room_id) = (store.clone(), room_id.clone());
                    window.defer(cx, move |window, cx| {
                        people::open_invite_with_resume(store, room_id, resume_invite, window, cx)
                    });
                }
                cx.new(|cx| people::PeoplePanel::new(store, room_id.clone(), window, cx))
                    .into()
            }
            Panel::Member { room_id, user_id } => cx
                .new(|cx| {
                    member::MemberPanel::new(store, room_id.clone(), user_id.clone(), window, cx)
                })
                .into(),
            Panel::Pinned { room_id } => cx
                .new(|cx| lists::PinnedPanel::new(store, room_id.clone(), cx))
                .into(),
            Panel::Files { room_id } => cx
                .new(|cx| files::FilesPanel::new(store, room_id.clone(), window, cx))
                .into(),
            Panel::Threads { room_id } => cx
                .new(|cx| lists::ThreadsPanel::new(store, room_id.clone(), cx))
                .into(),
            Panel::Activity => cx
                .new(|cx| activity::ActivityView::new(store, window, cx))
                .into(),
            Panel::Saved => cx.new(|cx| saved::SavedView::new(store, window, cx)).into(),
            Panel::ScheduledSends => cx
                .new(|cx| scheduled::ScheduledPanel::new(store, cx))
                .into(),
            Panel::Document {
                room_id,
                event_id,
                filename,
                thread_root_event_id,
            } => cx
                .new(|cx| {
                    document::DocumentPanel::new(
                        store,
                        room_id.clone(),
                        event_id.clone(),
                        filename.clone(),
                        thread_root_event_id.clone(),
                        cx,
                    )
                })
                .into(),
            Panel::DocumentDiff {
                room_id,
                previous_event_id,
                previous_version,
                current_event_id,
                current_version,
                ..
            } => cx
                .new(|cx| {
                    document::DocumentDiffPanel::new(
                        store,
                        room_id.clone(),
                        previous_event_id.clone(),
                        *previous_version,
                        current_event_id.clone(),
                        *current_version,
                        cx,
                    )
                })
                .into(),
        }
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
pub(crate) fn with_app(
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

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::Panel;

    #[test]
    fn roomless_panels_close_on_select_and_navigation_move() {
        let roomless = [
            Panel::Saved,
            Panel::ScheduledSends,
            Panel::Activity,
            Panel::Threads {
                room_id: "home".into(),
            },
        ];
        for panel in &roomless {
            assert_eq!(panel.room_id(), None);
            assert!(panel.closes_on_select(true));
            assert!(panel.closes_on_select(false));
            // Unchanged navigation keeps the panel open.
            assert!(!panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r1"),
                Some("!s1"),
                true,
            ));
            assert!(!panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r1"),
                Some("!s1"),
                false,
            ));
            // Moving to another room or space closes it in both widths.
            for narrow in [true, false] {
                assert!(panel.is_stale_after_move(
                    Some("!r1"),
                    Some("!s1"),
                    Some("!r2"),
                    Some("!s1"),
                    narrow,
                ));
                assert!(panel.is_stale_after_move(
                    Some("!r1"),
                    Some("!s1"),
                    Some("!r1"),
                    None,
                    narrow,
                ));
            }
        }
    }

    #[test]
    fn room_and_space_panels_follow_their_scope_when_wide_and_close_when_narrow() {
        let space_panels = [
            Panel::RoomInfo {
                room_id: "!s1".into(),
            },
            Panel::Threads {
                room_id: "space:!s1".into(),
            },
        ];
        for panel in &space_panels {
            assert_eq!(panel.room_id(), Some("!s1"));
            assert!(panel.closes_on_select(true));
            assert!(!panel.closes_on_select(false));
            // Wide: a space's own panel stays beside any of its rooms, closes when leaving the space.
            assert!(!panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r2"),
                Some("!s1"),
                false,
            ));
            assert!(panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r3"),
                Some("!s2"),
                false,
            ));
            assert!(panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r_home"),
                None,
                false,
            ));
            // Narrow: moving to another room inside the space closes the covering panel.
            assert!(panel.is_stale_after_move(
                Some("!r1"),
                Some("!s1"),
                Some("!r2"),
                Some("!s1"),
                true,
            ));
        }

        // A room-scoped threads list closes when moving to another room in the same space.
        let room_threads = Panel::Threads {
            room_id: "!r1".into(),
        };
        assert_eq!(room_threads.room_id(), Some("!r1"));
        assert!(!room_threads.closes_on_select(false));
        assert!(room_threads.closes_on_select(true));
        assert!(room_threads.is_stale_after_move(
            Some("!r1"),
            Some("!s1"),
            Some("!r2"),
            Some("!s1"),
            false,
        ));

        // A room panel opened from a menu beside another room stays until the user moves.
        let other_room = Panel::Pinned {
            room_id: "!r2".into(),
        };
        assert!(!other_room.is_stale_after_move(Some("!r1"), None, Some("!r1"), None, false));
        assert!(other_room.is_stale_after_move(Some("!r1"), None, Some("!r3"), None, false));
    }
}
