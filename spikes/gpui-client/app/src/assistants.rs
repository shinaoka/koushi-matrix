//! AI assistants that ask to use an account. `koushi-mcp-host` owns every
//! decision; here the user is asked, one request at a time, and answers.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use futures::{StreamExt as _, channel::mpsc::UnboundedReceiver};
use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Icon, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogId,
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    accounts::AccountTabSummary,
    assistants::{AnswerOutcome, Assistants, McpAssistantsState, Need, PendingApproval},
};

use crate::{
    accounts::{AccountTabs, tab_label},
    i18n::{t, tf},
};

/// How long a request is on screen before it can be allowed, so that a click
/// or key meant for something else cannot allow it.
const ARMING: Duration = Duration::from_secs(1);

/// The dialog that asks about a request.
#[derive(Clone, Copy)]
pub struct Asking {
    pub request: u64,
    pub dialog: DialogId,
    pub approval: EntityId,
}

#[derive(Default)]
struct OnScreen(Option<Asking>);

impl Global for OnScreen {}

pub fn asking(cx: &App) -> Option<Asking> {
    cx.try_global::<OnScreen>().and_then(|asking| asking.0)
}

pub fn set_asking(asking: Option<Asking>, cx: &mut App) {
    cx.set_global(OnScreen(asking));
}

/// Takes the question off the screen. It comes back once it is gone.
pub fn step_aside(window: &mut Window, cx: &mut App) {
    if let Some(asking) = asking(cx) {
        window.close_dialog_by_id(asking.dialog, cx);
    }
}

pub struct AssistantCenter {
    assistants: Assistants,
    tabs: Entity<AccountTabs>,
    state: McpAssistantsState,
    /// Requests whose dialog was closed without an answer. They stay open
    /// until they expire, and are listed in the settings.
    dismissed: HashSet<u64>,
    newest: u64,
    _pump: Task<()>,
}

struct Center(Entity<AssistantCenter>);
impl Global for Center {}

pub fn center(cx: &App) -> Option<Entity<AssistantCenter>> {
    cx.try_global::<Center>().map(|center| center.0.clone())
}

impl AssistantCenter {
    /// Makes the one of this process.
    pub fn start(
        assistants: Assistants,
        mut states: UnboundedReceiver<McpAssistantsState>,
        tabs: Entity<AccountTabs>,
        cx: &mut App,
    ) -> Entity<Self> {
        let center = cx.new(|cx: &mut Context<Self>| Self {
            state: assistants.refresh(),
            assistants,
            tabs,
            dismissed: HashSet::new(),
            newest: 0,
            _pump: cx.spawn(async move |this, cx| {
                while let Some(state) = states.next().await {
                    if this.update(cx, |this, cx| this.show(state, cx)).is_err() {
                        return;
                    }
                }
            }),
        });
        cx.set_global(Center(center.clone()));
        center
    }

    fn show(&mut self, state: McpAssistantsState, cx: &mut Context<Self>) {
        let newest = state.pending.iter().map(|asked| asked.request_id).max();
        if newest.is_some_and(|newest| newest > self.newest) {
            self.newest = newest.unwrap_or_default();
            // An assistant must not be able to take the keyboard.
            crate::resident::call_attention(cx);
        }
        self.dismissed
            .retain(|id| state.pending.iter().any(|asked| asked.request_id == *id));
        self.state = state;
        cx.notify();
    }

    pub fn state(&self) -> &McpAssistantsState {
        &self.state
    }

    pub fn assistants(&self) -> &Assistants {
        &self.assistants
    }

    pub fn tabs(&self) -> &Entity<AccountTabs> {
        &self.tabs
    }

    /// Requests to ask about, oldest first.
    fn asked(&self) -> impl Iterator<Item = &PendingApproval> {
        self.state
            .pending
            .iter()
            .filter(|asked| !self.dismissed.contains(&asked.request_id))
    }

    /// The one to ask about now.
    pub fn current(&self) -> Option<u64> {
        self.asked().next().map(|asked| asked.request_id)
    }

    fn request(&self, id: u64) -> Option<&PendingApproval> {
        let mut pending = self.state.pending.iter();
        pending.find(|asked| asked.request_id == id)
    }

    fn dismiss(&mut self, request: u64, cx: &mut Context<Self>) {
        self.dismissed.insert(request);
        cx.notify();
    }

    /// The tab of an account an assistant named. Tabs are named here and not
    /// by the assistant.
    pub fn tab_of<'a>(&self, account: &str, cx: &'a App) -> Option<&'a AccountTabSummary> {
        let user = account.strip_prefix("account:")?;
        let tabs = &self.tabs.read(cx).tabs().tabs;
        tabs.iter()
            .find(|tab| tab.account_key.as_deref() == Some(user))
    }

    pub fn account_label(&self, account: &str, cx: &App) -> SharedString {
        match self.tab_of(account, cx) {
            Some(tab) => tab_label(tab),
            None => t("settings.assistantsUnknownAccount"),
        }
    }
}

/// Which requests were on screen long enough to be allowed.
#[derive(Default)]
pub struct Arming(HashMap<u64, Instant>);

impl Arming {
    /// Call it for each request drawn.
    pub fn is_armed<V: 'static>(&mut self, request: u64, cx: &mut Context<V>) -> bool {
        let now = cx.background_executor().now();
        if let Some(since) = self.0.get(&request) {
            return now.duration_since(*since) >= ARMING;
        }
        self.0.insert(request, now);
        let timer = cx.background_executor().timer(ARMING);
        cx.spawn(async move |view, cx| {
            timer.await;
            view.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        false
    }
}

pub fn wants(need: Need, account: &str) -> SharedString {
    let id = match need {
        Need::Read => "mcp.wantsRead",
        Need::Send => "mcp.wantsSend",
        Need::Attachments => "mcp.wantsAttachments",
        Need::MessageActions => "mcp.wantsMessageActions",
        Need::Draft => "mcp.wantsDraft",
    };
    tf(id, &[("account", account)])
}

pub fn allow_label(need: Need, account: &str) -> SharedString {
    let id = match need {
        Need::Read => "mcp.allowRead",
        Need::Send => "mcp.allowSend",
        Need::Attachments => "mcp.allowAttachments",
        Need::MessageActions => "mcp.allowMessageActions",
        Need::Draft => "mcp.allowDraft",
    };
    tf(id, &[("account", account)])
}

fn question(need: Need, client: &str) -> SharedString {
    let id = match need {
        Need::Read => "mcp.approveReadTitle",
        Need::Send => "mcp.approveSendTitle",
        Need::Attachments => "mcp.approveAttachmentsTitle",
        Need::MessageActions => "mcp.approveMessageActionsTitle",
        Need::Draft => "mcp.approveDraftTitle",
    };
    tf(id, &[("client", client)])
}

/// The content of a dialog about one request. It keeps showing that one while
/// it closes, and never turns into the next.
pub struct Approval {
    center: Entity<AssistantCenter>,
    asked: PendingApproval,
    arming: Arming,
    busy: bool,
    unsaved: bool,
    _observe: Subscription,
}

impl Approval {
    pub fn open(
        request: u64,
        center: Entity<AssistantCenter>,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let asked = center.read(cx).request(request)?.clone();
        Some(cx.new(|cx| Self {
            asked,
            _observe: cx.observe(&center, |this: &mut Self, center, cx| {
                // The assistant may have stopped waiting, or asked again.
                let request = this.asked.request_id;
                match center.read(cx).request(request) {
                    Some(asked) => this.asked = asked.clone(),
                    None => this.busy = true,
                }
                cx.notify()
            }),
            center,
            arming: Arming::default(),
            busy: false,
            unsaved: false,
        }))
    }

    pub fn title(&self) -> SharedString {
        question(self.asked.need, &self.asked.client_name)
    }

    /// Closed without an answer.
    pub fn dismiss(&self, cx: &mut App) {
        let request = self.asked.request_id;
        self.center
            .update(cx, |center, cx| center.dismiss(request, cx));
    }

    fn answer(&mut self, allow: bool, cx: &mut Context<Self>) {
        (self.busy, self.unsaved) = (true, false);
        let request = self.asked.request_id;
        let answer = self.center.read(cx).assistants.answer(request, allow);
        cx.spawn(async move |this, cx| {
            let outcome = answer.await;
            this.update(cx, |this, cx| {
                // Else the request is gone, and this dialog with it.
                if !matches!(outcome, Ok(AnswerOutcome::Applied | AnswerOutcome::Stale)) {
                    (this.busy, this.unsaved) = (false, true);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

fn list(id: &'static str, heading: SharedString, items: Vec<SharedString>) -> Div {
    v_flex()
        .gap_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(heading))
        .children(items.into_iter().enumerate().map(|(index, item)| {
            h_flex()
                .id((id, index))
                .items_start()
                .gap_2()
                .pl_2()
                .child("•")
                .child(div().flex_1().min_w_0().child(item))
        }))
}

/// What the assistant would be allowed, and what it is waiting for.
fn explain(asked: &PendingApproval, account: &str, cx: &App) -> Div {
    let client = asked.client_name.as_str();
    let both = [("client", client), ("account", account)];
    let note = |text| crate::ui::muted(text, cx);
    let waiting_text = |heading: &'static str, in_room: &'static str| {
        let text = asked.message_preview.clone().filter(|_| asked.waiting)?;
        let heading = match &asked.room_label {
            Some(room) => tf(in_room, &[("room", room)]),
            None => t(heading),
        };
        Some(
            v_flex()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(heading))
                .child(
                    div()
                        .w_full()
                        .rounded(px(6.))
                        .bg(cx.theme().muted)
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .h_auto()
                                .max_h(rems(10.))
                                .overflow_y_scrollbar()
                                .id("assistant-preview")
                                .p_2()
                                .child(text),
                        ),
                ),
        )
    };
    let body = v_flex().gap_2();
    match asked.need {
        Need::Read => body
            .child(list(
                "assistant-can",
                tf("mcp.readCan", &both),
                vec![
                    tf("mcp.readCanRooms", &both),
                    t("mcp.readCanMessages"),
                    tf("mcp.readCanSearch", &both),
                ],
            ))
            .child(note(t("mcp.readCannot"))),
        Need::Send => {
            let text = waiting_text("mcp.sendPreviewHeading", "mcp.sendPreviewHeadingRoom");
            body.when(text.is_none(), |this| {
                this.child(note(t("mcp.sendNoLongerWaiting")))
            })
            .children(text)
            .child(note(tf("mcp.sendExplain", &both)))
        }
        Need::Draft => body
            .children(waiting_text(
                "mcp.draftPreviewHeading",
                "mcp.draftPreviewHeadingRoom",
            ))
            // One that only reads a draft waits without a text to show.
            .when(!asked.waiting, |this| {
                this.child(note(t("mcp.draftNoLongerWaiting")))
            })
            .child(note(tf("mcp.draftExplain", &both))),
        Need::Attachments => body
            .when_some(asked.room_label.as_deref(), |this, room| {
                this.child(note(tf("mcp.attachmentsRoom", &[("room", room)])))
            })
            .child(note(tf("mcp.attachmentsExplain", &both))),
        Need::MessageActions => body
            .child(list(
                "assistant-can",
                tf("mcp.messageActionsCan", &both),
                vec![
                    t("mcp.messageActionsCanReact"),
                    t("mcp.messageActionsCanEdit"),
                    t("mcp.messageActionsCanDelete"),
                ],
            ))
            .child(note(tf("mcp.messageActionsCannot", &both))),
    }
}

impl Render for Approval {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asked = self.asked.clone();
        let id = asked.request_id;
        let armed = self.arming.is_armed(id, cx);
        let center = self.center.read(cx);
        let more = center
            .asked()
            .filter(|other| other.request_id != id)
            .count();
        let account = center.account_label(&asked.account_id, cx);
        let user = center
            .tab_of(&asked.account_id, cx)
            .and_then(|tab| tab.account_key.clone());
        let count =
            |id, count: usize| crate::ui::muted(tf(id, &[("count", &count.to_string())]), cx);
        let version = (!asked.client_version.is_empty()).then(|| {
            tf(
                "settings.assistantsVersion",
                &[("version", &asked.client_version)],
            )
        });
        v_flex()
            .w_full()
            .gap_3()
            .text_sm()
            .child(crate::ui::muted(t("mcp.requestedBy"), cx))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(Icon::empty().path("icons/bot.svg").size_5().flex_none())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::BOLD)
                                            .child(asked.client_name.clone()),
                                    )
                                    .children(version.map(|text| crate::ui::muted(text, cx))),
                            )
                            .child(wants(asked.need, &account))
                            .children(user.map(|user| crate::ui::muted(user, cx))),
                    ),
            )
            .child(explain(&asked, &account, cx))
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .p_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(cx.theme().warning)
                    .child(
                        Icon::empty()
                            .path("icons/shield-alert.svg")
                            .size_4()
                            .flex_none()
                            .text_color(cx.theme().warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(tf("mcp.selfDeclared", &[("client", &asked.client_name)])),
                    ),
            )
            .when(self.unsaved, |this| {
                this.child(crate::ui::problem(t("mcp.saveFailed"), cx))
            })
            .when(asked.waiting_calls > 1, |this| {
                this.child(count("mcp.moreMessagesWaiting", asked.waiting_calls - 1))
            })
            .when(more > 0, |this| this.child(count("mcp.moreWaiting", more)))
            .child(
                h_flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("assistant-deny-{id}")))
                            .label(t("mcp.deny"))
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer(false, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("assistant-allow-{id}")))
                            .primary()
                            .label(allow_label(asked.need, &account))
                            .disabled(self.busy || !armed)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer(true, cx);
                            })),
                    ),
            )
    }
}
