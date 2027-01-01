//! What a message's menu offers, and the dialogs behind it: forward, report,
//! view source. Which entries exist is Core's word (`can_*`, pinned and saved
//! lists); `plan` only reads it.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, CoreCommand, RequestId, RoomCommand, SavedMessagesRequest, TimelineCommand,
        TimelineEvent, TimelineItem, TimelineItemId, TimelineKey, TimelineMegolmSessionReason,
        TimelineMessageSource,
    },
    state::{
        AppState, RoomSummary, SavedMessagesLoadState, SessionState, normalize_cjk_search_text,
    },
};

use super::Env;
use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::{Store, StoreEvent},
};

/// A Lucide icon of the kit's asset set.
pub fn icon(name: &'static str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

/// The message sender whose local alias can be set or edited from the row menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderAliasTarget {
    pub user_id: String,
    pub display_label: String,
    pub original_display_label: String,
    pub has_local_alias: bool,
}

impl SenderAliasTarget {
    pub fn is_active(&self) -> bool {
        let display = self.display_label.trim();
        let original = self.original_display_label.trim();
        !display.is_empty()
            && (self.has_local_alias || (!original.is_empty() && display != original))
    }

    pub fn menu_label(&self) -> SharedString {
        tf(
            if self.is_active() {
                "room.editAliasForMember"
            } else {
                "room.setAliasForMember"
            },
            &[("name", &self.display_label)],
        )
    }

    pub fn dialog_title(&self) -> SharedString {
        tf("room.aliasDialogTitle", &[("name", &self.display_label)])
    }
}

/// The entries of one message's menu.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MenuPlan {
    pub sender_alias: Option<SenderAliasTarget>,
    pub copy_image: bool,
    pub copy_text: Option<String>,
    pub copy_link: Option<String>,
    pub forward: bool,
    /// `Some(true)`: offer Unpin; `Some(false)`: offer Pin.
    pub pin: Option<bool>,
    /// `Some(true)`: offer Unsave; `Some(false)`: offer Save.
    pub save: Option<bool>,
    pub view_source: bool,
    pub report: bool,
    pub request_keys: bool,
    pub edit: bool,
    pub delete: bool,
}

impl MenuPlan {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub fn own_user_id(state: &AppState) -> Option<&str> {
    match &state.session {
        SessionState::Ready(info)
        | SessionState::Provisional { info, .. }
        | SessionState::Locked(info)
        | SessionState::SwitchingAccount { info } => Some(info.user_id.as_str()),
        _ => None,
    }
}

fn sender_alias_target(
    item: &TimelineItem,
    room_id: &str,
    state: &AppState,
) -> Option<SenderAliasTarget> {
    let user_id = item.sender.as_deref()?;
    let profile = state
        .profile
        .room_users
        .get(room_id)
        .and_then(|users| users.get(user_id))
        .or_else(|| state.profile.users.get(user_id));
    let local_alias = state
        .profile
        .local_aliases
        .get(user_id)
        .map(|alias| alias.trim())
        .filter(|alias| !alias.is_empty());
    let display_label = local_alias
        .map(str::to_owned)
        .or_else(|| {
            item.sender_label
                .as_deref()
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            profile
                .map(|profile| profile.display_label.trim())
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| user_id.to_owned());
    let original_display_label = profile
        .and_then(|profile| {
            let original = profile.original_display_label.trim();
            if !original.is_empty() {
                Some(original.to_owned())
            } else {
                profile
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|label| !label.is_empty())
                    .map(str::to_owned)
            }
        })
        .or_else(|| {
            state
                .room_management
                .settings
                .as_ref()
                .filter(|settings| settings.room_id == room_id)
                .and_then(|settings| {
                    settings
                        .members
                        .iter()
                        .find(|member| member.user_id == user_id)
                })
                .map(|member| member.original_display_label.trim().to_owned())
                .filter(|label| !label.is_empty())
        })
        .unwrap_or_default();
    Some(SenderAliasTarget {
        user_id: user_id.to_owned(),
        display_label,
        original_display_label,
        has_local_alias: local_alias.is_some(),
    })
}

/// The entries for `item` in `room_id`.
pub fn plan(item: &TimelineItem, room_id: &str, state: &AppState) -> MenuPlan {
    let TimelineItemId::Event { event_id } = &item.id else {
        return MenuPlan::default();
    };
    let can_write = state.conversation_access().send_admitted;
    let notice = item.message_kind == koushi_gpui_bridge::protocol::TimelineMessageKind::Notice
        && !item.can_react
        && !item.actions.can_reply;
    let pinned = state
        .room_interactions
        .get(room_id)
        .is_some_and(|r| r.pinned_events.iter().any(|p| p.event_id == *event_id));
    let saved_known = state.saved_messages.load == SavedMessagesLoadState::Loaded;
    let saved = saved_known.then(|| {
        state
            .saved_messages
            .items
            .iter()
            .any(|s| s.room_id == room_id && s.event_id == *event_id)
    });
    let mine = own_user_id(state).is_some_and(|me| item.sender.as_deref() == Some(me));
    MenuPlan {
        sender_alias: (!notice)
            .then(|| sender_alias_target(item, room_id, state))
            .flatten(),
        copy_image: !item.is_redacted
            && item.unable_to_decrypt.is_none()
            && item.media.as_ref().is_some_and(|media| {
                matches!(
                    media.kind,
                    koushi_gpui_bridge::protocol::TimelineMediaKind::Image
                        | koushi_gpui_bridge::protocol::TimelineMediaKind::Sticker
                )
            }),
        copy_text: (item.actions.can_copy && item.body.is_some()).then(|| {
            item.formatted
                .as_ref()
                .map(|f| f.plain_text.clone())
                .or_else(|| item.body.clone())
                .unwrap_or_default()
        }),
        copy_link: item
            .actions
            .can_permalink
            .then(|| item.actions.permalink.clone())
            .flatten(),
        forward: !notice && can_write && item.actions.can_forward,
        pin: (!item.is_redacted && can_write && (pinned || item.actions.can_pin)).then_some(pinned),
        // A saved message can always be unsaved, even when redacted since.
        save: match saved {
            Some(true) => Some(true),
            Some(false) if !notice && !item.is_redacted => Some(false),
            _ => None,
        },
        view_source: item.actions.can_view_source,
        report: !notice && !mine && !item.is_redacted && item.sender.is_some(),
        request_keys: item
            .unable_to_decrypt
            .as_ref()
            .is_some_and(|u| u.can_request_keys),
        edit: !notice && item.can_edit,
        delete: !notice && item.can_redact,
    }
}

impl Env {
    pub fn dispatch(
        &self,
        action: impl Into<SharedString>,
        cx: &mut App,
        build: impl FnOnce(koushi_gpui_bridge::protocol::RequestId) -> CoreCommand,
    ) {
        let action = action.into();
        self.store.update(cx, |store, _| {
            let request = store.bridge().send(build);
            store.watch(request, action);
        });
    }

    pub fn toggle_pin(&self, event_id: &str, pinned: bool, cx: &mut App) {
        let (room_id, event_id) = (self.room_id(), event_id.to_owned());
        let action = if pinned {
            "unpin the message"
        } else {
            "pin the message"
        };
        self.dispatch(action, cx, move |request_id| {
            CoreCommand::Room(if pinned {
                RoomCommand::UnpinEvent {
                    request_id,
                    room_id,
                    event_id,
                }
            } else {
                RoomCommand::PinEvent {
                    request_id,
                    room_id,
                    event_id,
                }
            })
        });
    }

    pub fn toggle_saved(&self, event_id: &str, saved: bool, cx: &mut App) {
        let (room_id, event_id) = (self.room_id(), event_id.to_owned());
        let action = if saved {
            "remove the message from saved"
        } else {
            "save the message"
        };
        self.dispatch(action, cx, move |request_id| {
            CoreCommand::Account(AccountCommand::SavedMessages {
                request_id,
                request: if saved {
                    SavedMessagesRequest::Unsave { room_id, event_id }
                } else {
                    SavedMessagesRequest::Save { room_id, event_id }
                },
            })
        });
    }

    pub fn request_keys(&self, event_id: &str, cx: &mut App) {
        let (key, event_id) = (self.key.clone(), event_id.to_owned());
        let request_id = self.store.update(cx, |store, _| {
            let request = store.bridge().send(move |request_id| {
                CoreCommand::Timeline(TimelineCommand::RequestRoomKey {
                    request_id,
                    key,
                    event_id,
                    origin: koushi_gpui_bridge::protocol::KeyRequestOrigin::User,
                })
            });
            store.watch(request, "request the decryption key");
            request
        });
        self.view
            .update(cx, |view, cx| view.show_key_request_toast(request_id, cx));
    }
}

fn dialog<V: Render + 'static>(
    title: SharedString,
    width: f32,
    view: Entity<V>,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(width))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

// ------------------------------------------------------------------- alias

pub fn open_alias(
    store: Entity<Store>,
    target: SenderAliasTarget,
    window: &mut Window,
    cx: &mut App,
) {
    let title = target.dialog_title();
    let view = cx.new(|cx| AliasDialog::new(store, target, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(div().child(title.clone()).test_text(title.clone()))
            .w(px(420.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct AliasDialog {
    store: Entity<Store>,
    target: SenderAliasTarget,
    alias: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl AliasDialog {
    fn new(
        store: Entity<Store>,
        target: SenderAliasTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let alias = crate::ui::text_input("room.aliasInput", window, cx);
        if target.is_active() {
            let current = target.display_label.clone();
            alias.update(cx, |input, cx| input.set_value(current, window, cx));
        }
        let enter = cx.subscribe_in(
            &alias,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event
                    && !input.update(cx, |input, _| input.is_composing())
                {
                    this.submit(window, cx);
                }
            },
        );
        Self {
            store,
            target,
            alias,
            focus_pending: true,
            _subscriptions: vec![enter],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alias = self.alias.read(cx).value().trim().to_owned();
        let user_id = self.target.user_id.clone();
        dispatch(&self.store, cx, "set the alias", move |request_id| {
            CoreCommand::Account(AccountCommand::SetLocalUserAlias {
                request_id,
                user_id,
                alias: (!alias.is_empty()).then_some(alias),
            })
        });
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for AliasDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.alias.update(cx, |input, cx| input.focus(window, cx));
        }
        let original = (self.target.is_active()
            && !self.target.original_display_label.trim().is_empty())
        .then(|| {
            tf(
                "room.memberOriginalName",
                &[("name", &self.target.original_display_label)],
            )
        });
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .gap_3()
            .when_some(original, |this, text| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(text.clone())
                        .test_text(text),
                )
            })
            .child(Input::new(&self.alias))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("alias-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("alias-done")
                            .primary()
                            .label(t("action.done"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

// ----------------------------------------------------------------- forward

pub(crate) fn open_forward(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ForwardDialog::new(env.clone(), event_id.to_owned(), window, cx));
    dialog(t("timeline.forwardMessage"), 420., view, window, cx);
}

struct ForwardDialog {
    env: Env,
    event_id: String,
    filter: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl ForwardDialog {
    fn new(env: Env, event_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = crate::ui::text_input("panel.search", window, cx);
        let typing = cx.subscribe_in(&filter, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            env,
            event_id,
            filter,
            focus_pending: true,
            _subscriptions: vec![typing],
        }
    }

    fn send(&self, destination: String, window: &mut Window, cx: &mut App) {
        let (key, source_event_id) = (self.env.key.clone(), self.event_id.clone());
        let transaction_id = format!(
            "koushi-gpui-fwd-{:x}",
            jiff::Timestamp::now().as_nanosecond()
        );
        self.env
            .dispatch("forward the message", cx, move |request_id| {
                CoreCommand::Timeline(TimelineCommand::ForwardMessage {
                    request_id,
                    key,
                    source_event_id,
                    destination_room_id: destination,
                    transaction_id,
                })
            });
        crate::ui::close_dialog(window, cx);
    }
}

fn forward_rooms<'a>(
    rooms: impl IntoIterator<Item = &'a RoomSummary>,
    filter: &str,
) -> Vec<(String, String)> {
    let needle = normalize_cjk_search_text(filter.trim());
    rooms
        .into_iter()
        .filter(|room| {
            needle.is_empty() || normalize_cjk_search_text(&room.display_label).contains(&needle)
        })
        .map(|room| (room.room_id.clone(), room.display_label.clone()))
        .collect()
}

impl Render for ForwardDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.filter.update(cx, |input, cx| input.focus(window, cx));
        }
        let rooms = forward_rooms(
            &self.env.store.read(cx).state().rooms,
            &self.filter.read(cx).value(),
        );
        let theme = cx.theme().clone();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(Input::new(&self.filter))
            .child(
                v_flex()
                    .max_h(rems(18.))
                    .overflow_y_scrollbar()
                    .id("forward-rooms")
                    .children(rooms.into_iter().enumerate().map(|(ix, (room_id, label))| {
                        let this = cx.entity();
                        div()
                            .id(("forward-room", ix))
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .truncate()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.muted))
                            .child(label)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.send(room_id.clone(), window, cx))
                            })
                    })),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("forward-cancel")
                        .label(t("action.cancel"))
                        .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                ),
            )
    }
}

// ------------------------------------------------------------------ report

pub(super) fn open_report(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ReportDialog::new(env.clone(), event_id.to_owned(), window, cx));
    dialog(t("dialog.reportReasonTitle"), 440., view, window, cx);
}

struct ReportDialog {
    env: Env,
    event_id: String,
    reason: Entity<InputState>,
    focus_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl ReportDialog {
    fn new(env: Env, event_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reason = crate::ui::text_input("dialog.reportReasonPlaceholder", window, cx);
        let enter = cx.subscribe_in(
            &reason,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event
                    && !input.update(cx, |input, _| input.is_composing())
                {
                    this.submit(window, cx);
                }
            },
        );
        Self {
            env,
            event_id,
            reason,
            focus_pending: true,
            _subscriptions: vec![enter],
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = self.reason.read(cx).value().trim().to_owned();
        let (room_id, event_id) = (self.env.room_id(), self.event_id.clone());
        self.env
            .dispatch("report the message", cx, move |request_id| {
                CoreCommand::Room(RoomCommand::ReportContent {
                    request_id,
                    room_id,
                    event_id,
                    reason: (!reason.is_empty()).then_some(reason),
                })
            });
        crate::ui::close_dialog(window, cx);
    }
}

impl Render for ReportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            self.reason.update(cx, |input, cx| input.focus(window, cx));
        }
        v_flex()
            .w_full()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("dialog.reportReasonLabel")),
                    )
                    .child(Input::new(&self.reason)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("report-cancel")
                            .label(t("action.cancel"))
                            .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
                    )
                    .child(
                        Button::new("report-send")
                            .danger()
                            .label(t("action.report"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

// ------------------------------------------------------------------ source

/// The catalogue id describing why an outbound Megolm session rotated.
pub fn megolm_rotation_reason_id(reason: TimelineMegolmSessionReason) -> &'static str {
    match reason {
        TimelineMegolmSessionReason::Initial => "timeline.megolmReasonInitial",
        TimelineMegolmSessionReason::ExpiredTime => "timeline.megolmReasonExpiredTime",
        TimelineMegolmSessionReason::ExpiredMessageCount => {
            "timeline.megolmReasonExpiredMessageCount"
        }
        TimelineMegolmSessionReason::MembershipOrDeviceChange => {
            "timeline.megolmReasonMembershipOrDeviceChange"
        }
        TimelineMegolmSessionReason::EncryptionSettingsChanged => {
            "timeline.megolmReasonEncryptionSettingsChanged"
        }
        TimelineMegolmSessionReason::ExplicitDiscard => "timeline.megolmReasonExplicitDiscard",
        TimelineMegolmSessionReason::FullMemberListReload => {
            "timeline.megolmReasonFullMemberListReload"
        }
        TimelineMegolmSessionReason::RoomSubscription => "timeline.megolmReasonRoomSubscription",
        TimelineMegolmSessionReason::LimitedSyncResponse => {
            "timeline.megolmReasonLimitedSyncResponse"
        }
        TimelineMegolmSessionReason::KeyShareFailure => "timeline.megolmReasonKeyShareFailure",
        TimelineMegolmSessionReason::StoreMissing => "timeline.megolmReasonStoreMissing",
        TimelineMegolmSessionReason::Invalidated => "timeline.megolmReasonInvalidated",
        TimelineMegolmSessionReason::Unknown => "timeline.megolmReasonUnknown",
        TimelineMegolmSessionReason::NotRetained => "timeline.megolmReasonNotRetained",
    }
}

pub(crate) fn open_source(env: &Env, event_id: &str, window: &mut Window, cx: &mut App) {
    let view =
        cx.new(|cx| SourceDialog::new(env.store.clone(), env.key.clone(), event_id.to_owned(), cx));
    dialog(t("timeline.messageSource"), 560., view, window, cx);
}

enum SourceState {
    Loading,
    Failed,
    Loaded(Box<TimelineMessageSource>),
}

pub struct SourceDialog {
    request_id: RequestId,
    state: SourceState,
    _subscription: Subscription,
}

impl SourceDialog {
    pub fn new(
        store: Entity<Store>,
        key: TimelineKey,
        event_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let request = store.update(cx, |store, _| {
            store.bridge().send(|request_id| {
                CoreCommand::Timeline(TimelineCommand::LoadMessageSource {
                    request_id,
                    key,
                    event_id,
                })
            })
        });
        let subscription = cx.subscribe(&store, move |this: &mut Self, _, event, cx| match event {
            StoreEvent::Timeline(TimelineEvent::MessageSourceLoaded {
                request_id, source, ..
            }) if *request_id == request => {
                this.state = SourceState::Loaded(source.clone());
                cx.notify();
            }
            StoreEvent::Failed { request_id, .. } if *request_id == request => {
                this.state = SourceState::Failed;
                cx.notify();
            }
            _ => {}
        });
        Self {
            request_id: request,
            state: SourceState::Loading,
            _subscription: subscription,
        }
    }

    pub fn request_id(&self) -> RequestId {
        self.request_id
    }
}

fn copy_button(id: &'static str, label: SharedString, text: String) -> impl IntoElement {
    h_flex().child(
        Button::new(id)
            .xsmall()
            .outline()
            .label(label.clone())
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            })
            .test_text(label),
    )
}

impl Render for SourceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let line = |label: SharedString, value: String| {
            h_flex()
                .gap_2()
                .items_baseline()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(label.clone())
                        .test_text(label),
                )
                .child(div().min_w_0().child(value.clone()).test_text(value))
        };
        let body = match &self.state {
            SourceState::Loading => {
                let loading = t("timeline.loading");
                div()
                    .text_color(theme.muted_foreground)
                    .child(loading.clone())
                    .test_text(loading)
                    .into_any_element()
            }
            SourceState::Failed => {
                let failed = t("room.operationFailed");
                div()
                    .text_color(theme.danger)
                    .child(failed.clone())
                    .test_text(failed)
                    .into_any_element()
            }
            SourceState::Loaded(source) => {
                let json = source
                    .original_json
                    .as_ref()
                    .and_then(|v| serde_json::to_string_pretty(v).ok());
                v_flex()
                    .gap_2()
                    .min_w_0()
                    .child(line(t("timeline.sourceEventId"), source.event_id.clone()))
                    .child(copy_button(
                        "source-copy-id",
                        t("timeline.copyEventId"),
                        source.event_id.clone(),
                    ))
                    .when_some(source.sender.clone(), |this, s| {
                        this.child(line(t("timeline.sourceSender"), s))
                    })
                    .child(line(
                        t("timeline.sourceBody"),
                        source
                            .body
                            .clone()
                            .unwrap_or_else(|| t("timeline.sourceNoBody").to_string()),
                    ))
                    .when_some(
                        source
                            .megolm_session_fingerprint
                            .as_deref()
                            .filter(|f| !f.is_empty())
                            .map(str::to_owned),
                        |this, f| {
                            this.child(line(t("timeline.megolmSessionFingerprint"), f.clone()))
                                .child(copy_button(
                                    "source-copy-megolm-fingerprint",
                                    t("timeline.copyMegolmSessionFingerprint"),
                                    f,
                                ))
                        },
                    )
                    .when_some(source.megolm_message_index, |this, i| {
                        this.child(line(t("timeline.megolmMessageIndex"), i.to_string()))
                    })
                    .when_some(source.megolm_session_rotation_reason, |this, reason| {
                        this.child(line(
                            t("timeline.megolmRotationReason"),
                            t(megolm_rotation_reason_id(reason)).to_string(),
                        ))
                    })
                    .when_some(json, |this, json| {
                        this.child(copy_button(
                            "source-copy-json",
                            t("timeline.copyOriginalEventSource"),
                            json.clone(),
                        ))
                        .child(
                            div()
                                .w_full()
                                .rounded_md()
                                .bg(theme.muted)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w_full()
                                        .h_auto()
                                        .max_h(rems(16.))
                                        .overflow_scrollbar()
                                        .id("source-json")
                                        .p_2()
                                        .font_family("Menlo")
                                        .text_xs()
                                        .child(json),
                                ),
                        )
                    })
                    .into_any_element()
            }
        };
        v_flex().w_full().min_w_0().gap_3().child(body).child(
            h_flex().justify_end().child(
                Button::new("source-close")
                    .label(tf(
                        "action.close",
                        &[("title", &t("timeline.messageSource"))],
                    ))
                    .on_click(|_, window, cx| crate::ui::close_dialog(window, cx)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(extra: serde_json::Value) -> TimelineItem {
        let mut value = serde_json::json!({
            "id": TimelineItemId::Event { event_id: "$e".into() },
            "sender": "@other:example.invalid",
            "body": "hello",
            "timestamp_ms": 1u64,
            "in_reply_to_event_id": null,
            "actions": { "can_copy": true, "can_forward": true, "can_pin": true,
                "can_permalink": true, "can_view_source": true,
                "permalink": "https://matrix.to/#/!r:x/$e" },
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[core::prelude::v1::test]
    fn forward_matches_either_width() {
        let room = |id: &str, label: &str| -> RoomSummary {
            serde_json::from_value(serde_json::json!({
                "room_id": id,
                "display_name": label,
                "display_label": label,
                "is_dm": false,
                "unread_count": 0,
                "notification_count": 0,
                "highlight_count": 0,
                "parent_space_ids": [],
            }))
            .unwrap()
        };
        let rooms = [
            room("!full:example.invalid", "ＡＢＣ研究室"),
            room("!half:example.invalid", "ABC研究室"),
        ];
        let ids = |query: &str| -> Vec<String> {
            forward_rooms(&rooms, query)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(
            ids("abc"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
        assert_eq!(
            ids("ａｂｃ"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
    }

    #[core::prelude::v1::test]
    fn offers_what_core_allows_and_nothing_else() {
        let state = AppState::default();
        let plan = plan(&item(serde_json::json!({})), "!r:x", &state);
        assert_eq!(plan.copy_text.as_deref(), Some("hello"));
        assert!(plan.copy_link.is_some() && plan.view_source && plan.report);
        // Not signed in: sending is not admitted, so no forward or pin.
        assert!(!plan.forward && plan.pin.is_none());
        // Saved messages are not loaded: neither Save nor Unsave is known.
        assert_eq!(plan.save, None);
        assert!(!plan.edit && !plan.delete);
        assert!(!plan.copy_image);
    }

    #[core::prelude::v1::test]
    fn a_sent_image_offers_copy_image_even_without_a_caption() {
        let state = AppState::default();
        let image = item(serde_json::json!({
            "body": null,
            "actions": { "can_copy": false, "can_forward": false, "can_pin": false,
                "can_permalink": true, "can_view_source": true,
                "permalink": "https://matrix.to/#/!r:x/$e" },
            "media": {
                "kind": "Image",
                "filename": "photo.png",
                "source": { "mxc_uri": "mxc://example.invalid/p", "encrypted": false,
                            "encryption_version": null },
                "mimetype": "image/png", "size": 4, "width": 2, "height": 2,
                "thumbnail": null,
            },
        }));
        let image_plan = plan(&image, "!r:x", &state);
        assert!(image_plan.copy_image);
        assert_eq!(image_plan.copy_text, None);
        assert!(image_plan.copy_link.is_some());

        let file = item(serde_json::json!({
            "body": "notes.txt",
            "media": {
                "kind": "File",
                "filename": "notes.txt",
                "source": { "mxc_uri": "mxc://example.invalid/f", "encrypted": false,
                            "encryption_version": null },
                "mimetype": "text/plain", "size": 4, "width": null, "height": null,
                "thumbnail": null,
            },
        }));
        assert!(!plan(&file, "!r:x", &state).copy_image);
    }

    #[core::prelude::v1::test]
    fn local_echo_has_no_menu() {
        let mut echo = item(serde_json::json!({}));
        echo.id = TimelineItemId::Transaction {
            transaction_id: "t".into(),
        };
        assert!(plan(&echo, "!r:x", &AppState::default()).is_empty());
    }

    #[core::prelude::v1::test]
    fn undecryptable_offers_key_request_only_when_core_says() {
        let state = AppState::default();
        let unable = |can| {
            item(serde_json::json!({
                "unable_to_decrypt": { "session_id": null, "reason": "missingRoomKey",
                    "can_request_keys": can, "recovery_stage": null, "recovery_guidance": null }
            }))
        };
        assert!(plan(&unable(true), "!r:x", &state).request_keys);
        assert!(!plan(&unable(false), "!r:x", &state).request_keys);
    }

    #[core::prelude::v1::test]
    fn sender_alias_switches_between_set_and_edit_labels() {
        let mut state = AppState::default();
        let message = item(serde_json::json!({
            "sender": "@member1:example.invalid",
            "sender_label": "Member 1",
        }));
        let plain = plan(&message, "!r:x", &state)
            .sender_alias
            .expect("non-notice message with sender offers alias");
        assert!(!plain.is_active());
        assert_eq!(
            plain.menu_label(),
            tf("room.setAliasForMember", &[("name", "Member 1")])
        );
        assert_eq!(
            plain.dialog_title(),
            tf("room.aliasDialogTitle", &[("name", "Member 1")])
        );

        state
            .profile
            .local_aliases
            .insert("@member1:example.invalid".into(), "Alias 1".into());
        state.profile.users.insert(
            "@member1:example.invalid".into(),
            koushi_gpui_bridge::state::UserProfile {
                user_id: "@member1:example.invalid".into(),
                display_name: Some("Member 1".into()),
                display_label: "Alias 1".into(),
                original_display_label: "Member 1".into(),
                mention_search_terms: Vec::new(),
                avatar: None,
            },
        );
        let aliased = plan(&message, "!r:x", &state)
            .sender_alias
            .expect("aliased sender offers edit");
        assert!(aliased.is_active());
        assert_eq!(aliased.display_label, "Alias 1");
        assert_eq!(aliased.original_display_label, "Member 1");
        assert_eq!(
            aliased.menu_label(),
            tf("room.editAliasForMember", &[("name", "Alias 1")])
        );
        assert_eq!(
            aliased.dialog_title(),
            tf("room.aliasDialogTitle", &[("name", "Alias 1")])
        );

        let notice = item(serde_json::json!({
            "sender": "@member1:example.invalid",
            "sender_label": "Member 1",
            "message_kind": "notice",
            "can_react": false,
            "actions": { "can_reply": false, "can_copy": true, "can_permalink": false, "can_view_source": true, "can_forward": false, "can_pin": false },
        }));
        assert!(plan(&notice, "!r:x", &state).sender_alias.is_none());
    }

    #[core::prelude::v1::test]
    fn alias_texts_exist_in_every_catalogue() {
        for id in [
            "room.aliasDialogTitle",
            "room.aliasInput",
            "room.editAliasForMember",
            "room.memberOriginalName",
            "room.setAliasForMember",
        ] {
            crate::i18n::assert_in_every_catalogue(id);
        }
    }
}
