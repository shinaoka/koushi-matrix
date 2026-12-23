//! Starting a chat with a person: Core looks for an existing direct chat first,
//! and only the confirmation asks it to create one (a new room and an invite).

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{component::WindowExt as _, *};
use koushi_gpui_bridge::protocol::{
    CoreCommand, CoreEvent, DirectMessageMissingPolicy, RequestId, RoomCommand, RoomEvent,
};

use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::{Store, StoreEvent},
};

pub fn lookup_command(request_id: RequestId, user_id: &str) -> CoreCommand {
    start_command(request_id, user_id, DirectMessageMissingPolicy::Report)
}

pub fn create_command(request_id: RequestId, user_id: &str) -> CoreCommand {
    start_command(request_id, user_id, DirectMessageMissingPolicy::Create)
}

fn start_command(
    request_id: RequestId,
    user_id: &str,
    missing: DirectMessageMissingPolicy,
) -> CoreCommand {
    CoreCommand::Room(RoomCommand::StartDirectMessage {
        request_id,
        user_id: user_id.to_owned(),
        missing,
    })
}

/// What a Core event means for the lookup `request` is waiting on.
#[derive(Debug, Eq, PartialEq)]
pub enum Lookup {
    Missing,
    Done,
    Other,
}

pub fn outcome(request: RequestId, event: &StoreEvent) -> Lookup {
    match event {
        StoreEvent::Core(CoreEvent::Room(RoomEvent::DirectMessageMissing { request_id }))
            if *request_id == request =>
        {
            Lookup::Missing
        }
        StoreEvent::Core(CoreEvent::Room(RoomEvent::DirectMessageStarted {
            request_id, ..
        }))
        | StoreEvent::Failed { request_id, .. }
            if *request_id == request =>
        {
            Lookup::Done
        }
        _ => Lookup::Other,
    }
}

/// Opens the chat with `user_id`, or asks before creating it.
pub fn start(store: &Entity<Store>, user_id: String, name: String, cx: &mut App) {
    let request = store.update(cx, |store, _| {
        let request = store.bridge().send(|id| lookup_command(id, &user_id));
        store.watch(request, "start the conversation");
        request
    });
    follow(store, request, user_id, name, cx);
}

fn follow(store: &Entity<Store>, request: RequestId, user_id: String, name: String, cx: &mut App) {
    let held: Rc<RefCell<Option<Subscription>>> = Rc::default();
    let slot = held.clone();
    let target = store.clone();
    let subscription = cx.subscribe(store, move |_, event: &StoreEvent, cx| {
        match outcome(request, event) {
            Lookup::Other => return,
            Lookup::Done => {}
            Lookup::Missing => confirm(&target, user_id.clone(), name.clone(), cx),
        }
        slot.borrow_mut().take();
    });
    *held.borrow_mut() = Some(subscription);
}

fn confirm(store: &Entity<Store>, user_id: String, name: String, cx: &mut App) {
    let Some(window) = cx.active_window() else {
        return;
    };
    let store = store.clone();
    let _ = window.update(cx, move |_, window, cx| {
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (store, user) = (store.clone(), user_id.clone());
            let shown = if name.is_empty() { &user_id } else { &name };
            dialog
                .title(t("room.startDirectMessageConfirmTitle"))
                .description(tf(
                    "room.startDirectMessageConfirmBody",
                    &[("name", shown), ("userId", &user_id)],
                ))
                .ok_text(t("room.startDirectMessageConfirmAction"))
                .show_cancel(true)
                .cancel_text(t("dialog.cancel"))
                .on_ok(move |_, _, cx| {
                    dispatch(&store, cx, "start the conversation", |request_id| {
                        create_command(request_id, &user)
                    });
                    true
                })
        });
    });
}
