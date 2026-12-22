//! Rooms, people and invitations.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{ActiveTheme as _, v_flex},
    *,
};
use koushi_gpui_bridge::state::compose_sidebar_for_state;

use crate::store::Store;

pub enum SidebarEvent {
    OpenRoom(String),
    OpenSearch,
    OpenSettings,
}

pub struct Sidebar {
    store: Entity<Store>,
    _subscription: Subscription,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(store: Entity<Store>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            _subscription: subscription,
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let model = compose_sidebar_for_state(&state);
        let active = state.navigation.active_room_id.as_deref();
        let rooms = model.space_rooms.iter().chain(&model.global_dms);
        v_flex()
            .id("rooms")
            .size_full()
            .overflow_y_scroll()
            .py_2()
            .children(rooms.map(|room| {
                let id = room.room_id.clone();
                div()
                    .id(SharedString::from(id.clone()))
                    .px_3()
                    .py_1()
                    .when(active == Some(id.as_str()), |this| {
                        this.bg(cx.theme().accent)
                    })
                    .child(room.display_name.clone())
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenRoom(id.clone()))),
                    )
            }))
    }
}
