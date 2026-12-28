//! AI assistants: whether they may connect, what each may do, how to add one,
//! which accounts are agents, and whom an agent answers. `koushi-mcp-host`
//! keeps the permissions; the rest are settings Core saves.

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::InputState,
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    accounts::{AccountTabStatus, AccountTabSummary},
    assistants::{
        AssistantAccount, AssistantView, BridgeStatus, ExtensionOutcome, LauncherStatus,
        LauncherUnavailable, McpAssistantsState, Need, RegisterOutcome, Registration,
        RegistrationAction, RegistrationClient, SnippetKind, StoreStatus,
    },
    state::{AgentAccountPatch, AgentAccountRole, MentionAllowedSenders, SettingsPatch},
};

use super::ui;
use crate::{
    accounts::tab_label,
    assistants::{self, Arming, AssistantCenter, allow_label, wants},
    i18n::{t, tf},
    store::Store,
};

const NEEDS: [Need; 5] = [
    Need::Read,
    Need::Send,
    Need::Attachments,
    Need::MessageActions,
    Need::Draft,
];

/// The icon the Claude Desktop extension shows.
const ICON: &[u8] = include_bytes!("../../../../../apps/desktop/src-tauri/icons/icon.png");

pub struct AssistantsPage {
    store: Entity<Store>,
    center: Option<Entity<AssistantCenter>>,
    arming: Arming,
    /// A change is being saved.
    busy: bool,
    client: usize,
    connecting: bool,
    result: Option<(bool, SharedString)>,
    /// What the assistant's own command said.
    output: Option<String>,
    sender: Entity<InputState>,
    invalid_sender: bool,
    _subscriptions: Vec<Subscription>,
}

fn need_label(need: Need) -> SharedString {
    t(match need {
        Need::Read => "settings.assistantsRead",
        Need::Send => "settings.assistantsSend",
        Need::Attachments => "settings.assistantsAttachments",
        Need::MessageActions => "settings.assistantsMessageActions",
        Need::Draft => "settings.assistantsDraft",
    })
}

fn allows(account: &AssistantAccount, need: Need) -> bool {
    match need {
        Need::Read => account.read,
        Need::Send => account.send,
        Need::Attachments => account.attachments,
        Need::MessageActions => account.message_actions,
        Need::Draft => account.draft,
    }
}

/// Names of products, the same in every language.
fn client_label(client: RegistrationClient) -> SharedString {
    match client {
        RegistrationClient::ClaudeCode => "Claude Code".into(),
        RegistrationClient::Codex => "Codex".into(),
        RegistrationClient::Pi => "pi".into(),
        RegistrationClient::ClaudeDesktop => "Claude Desktop".into(),
        RegistrationClient::DeepseekHarness => "DeepSeek Harness".into(),
        RegistrationClient::Other => t("settings.assistantsClientOther"),
    }
}

/// What the user has to know before anything here can work.
fn problems(state: &McpAssistantsState) -> Vec<SharedString> {
    let mut problems = Vec::new();
    if state.bridge == BridgeStatus::StartFailed {
        problems.push(t("settings.assistantsBridgeFailed"));
    }
    match state.store {
        StoreStatus::Malformed | StoreStatus::Unreadable | StoreStatus::UnsupportedSchema => {
            problems.push(t("settings.assistantsStoreUnreadable"))
        }
        StoreStatus::WriteFailed => problems.push(t("settings.assistantsStoreWriteFailed")),
        _ => {}
    }
    if let LauncherStatus::Unavailable { reason } = state.launcher {
        problems.push(t(match reason {
            LauncherUnavailable::NotBundled => "settings.assistantsLauncherMissing",
            LauncherUnavailable::Translocated => "settings.assistantsLauncherTranslocated",
            LauncherUnavailable::Ephemeral => "settings.assistantsLauncherEphemeral",
        }));
    }
    let outdated = |client: &String| tf("settings.assistantsOutdated", &[("client", client)]);
    problems.extend(state.outdated_launchers.iter().map(outdated));
    problems
}

/// Whether it registered, and what to tell.
fn registered(client: &str, outcome: &RegisterOutcome) -> (bool, SharedString) {
    let with = |id| tf(id, &[("client", client)]);
    let text = match outcome {
        RegisterOutcome::Registered { .. } => {
            return (true, with("settings.assistantsRegistered"));
        }
        RegisterOutcome::NotFound { program } => tf(
            "settings.assistantsRegisterNotFound",
            &[("program", program), ("client", client)],
        ),
        RegisterOutcome::Failed {
            exit_code: Some(code),
            ..
        } => tf(
            "settings.assistantsRegisterFailed",
            &[("client", client), ("code", &code.to_string())],
        ),
        RegisterOutcome::Failed { .. } => with("settings.assistantsRegisterFailedNoCode"),
        RegisterOutcome::TimedOut => with("settings.assistantsRegisterTimedOut"),
        RegisterOutcome::InProgress => t("settings.assistantsRegisterInProgress"),
        RegisterOutcome::UnsafeArguments => t("settings.assistantsRegisterUnsafe"),
        RegisterOutcome::LauncherUnavailable | RegisterOutcome::Unsupported => {
            t("settings.assistantsRegisterUnavailable")
        }
    };
    (false, text)
}

fn created(outcome: &ExtensionOutcome) -> (bool, SharedString) {
    match outcome {
        ExtensionOutcome::Opened { path } => (
            true,
            tf("settings.assistantsExtensionOpened", &[("path", path)]),
        ),
        ExtensionOutcome::Saved { path } => (
            true,
            tf("settings.assistantsExtensionSaved", &[("path", path)]),
        ),
        ExtensionOutcome::LauncherUnavailable => {
            (false, t("settings.assistantsRegisterUnavailable"))
        }
        ExtensionOutcome::Unsupported | ExtensionOutcome::WriteFailed => {
            (false, t("settings.assistantsExtensionFailed"))
        }
    }
}

/// `@name:server`, as the shipped client accepts it.
fn is_user_id(text: &str) -> bool {
    text.strip_prefix('@')
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(name, server)| {
            let plain =
                |part: &str| !part.is_empty() && !part.contains(['@', ' ', '\t', '\u{3000}']);
            plain(name) && plain(server)
        })
}

fn add_sender(list: &mut MentionAllowedSenders, user: &str) {
    if list.removed.iter().any(|removed| removed == user) {
        list.removed.retain(|removed| removed != user);
    } else if !list.added.iter().any(|added| added == user) {
        list.added.push(user.to_owned());
    }
}

fn exclude_sender(list: &mut MentionAllowedSenders, user: &str) {
    list.added.retain(|added| added != user);
    if !list.removed.iter().any(|removed| removed == user) {
        list.removed.push(user.to_owned());
    }
}

/// A name over what is known about it, with a button beside it.
fn entry(name: SharedString, about: Vec<SharedString>, button: Button, cx: &App) -> Div {
    h_flex()
        .w_full()
        .gap_3()
        .items_center()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_weight(FontWeight::BOLD).child(name))
                .children(about.into_iter().map(|text| crate::ui::muted(text, cx))),
        )
        .child(button.small().flex_none())
}

impl AssistantsPage {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sender = cx.new(|cx| InputState::new(window, cx).placeholder("@name:example.org"));
        let center = assistants::center(cx);
        let mut subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            ui::watch_input(
                &sender,
                window,
                cx,
                |this, _| this.invalid_sender = false,
                |this, window, cx| this.add(window, cx),
            ),
        ];
        if let Some(center) = &center {
            // Also shows what was changed by hand in the file.
            center.read(cx).assistants().refresh();
            let tabs = center.read(cx).tabs().clone();
            subscriptions.push(cx.observe(center, |_, _, cx| cx.notify()));
            subscriptions.push(cx.observe(&tabs, |_, _, cx| cx.notify()));
        }
        Self {
            store,
            center,
            arming: Arming::default(),
            busy: false,
            client: 0,
            connecting: false,
            result: None,
            output: None,
            sender,
            invalid_sender: false,
            _subscriptions: subscriptions,
        }
    }

    fn save(&self, patch: SettingsPatch, cx: &mut App) {
        ui::update_settings(&self.store, cx, patch);
    }

    /// Waits for `work`, with the controls off until it is done.
    fn wait<R: 'static>(
        &mut self,
        work: futures::channel::oneshot::Receiver<R>,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let _ = work.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // --- requests and permissions ---

    fn pending(&mut self, center: &Entity<AssistantCenter>, cx: &mut Context<Self>) -> Option<Div> {
        let pending = center.read(cx).state().pending.clone();
        if pending.is_empty() {
            return None;
        }
        let rows: Vec<_> = pending
            .into_iter()
            .map(|asked| {
                let id = asked.request_id;
                let armed = self.arming.is_armed(id, cx);
                let account = center.read(cx).account_label(&asked.account_id, cx);
                let answer = |allow: bool| {
                    let center = center.clone();
                    cx.listener(move |this, _, _, cx| {
                        let done = center.read(cx).assistants().answer(id, allow);
                        this.wait(done, cx);
                    })
                };
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .child(asked.client_name.clone()),
                    )
                    .child(crate::ui::muted(wants(asked.need, &account), cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new(SharedString::from(format!("pending-deny-{id}")))
                                    .small()
                                    .label(t("mcp.deny"))
                                    .disabled(self.busy)
                                    .on_click(answer(false)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("pending-allow-{id}")))
                                    .small()
                                    .label(allow_label(asked.need, &account))
                                    .disabled(self.busy || !armed)
                                    .on_click(answer(true)),
                            ),
                    )
            })
            .collect();
        Some(ui::section(t("settings.assistantsPending"), cx).children(rows))
    }

    fn assistant(
        &self,
        center: &Entity<AssistantCenter>,
        assistant: &AssistantView,
        cx: &mut Context<Self>,
    ) -> Div {
        let client = &assistant.client_name;
        let mut about = vec![t("settings.assistantsSelfDeclared")];
        if let Some(version) = &assistant.client_version {
            about.push(tf("settings.assistantsVersion", &[("version", version)]));
        }
        if let Some(used) = assistant.last_used_ms {
            let time = crate::format::moment(used);
            about.push(tf("settings.assistantsLastUsed", &[("time", &time)]));
        }
        let remove = {
            let (center, client) = (center.clone(), client.clone());
            Button::new(SharedString::from(format!("assistant-remove-{client}")))
                .danger()
                .outline()
                .label(t("settings.assistantsRemove"))
                .accessibility_label(tf("settings.assistantsRemoveLabel", &[("client", &client)]))
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let done = center.read(cx).assistants().remove(client.clone());
                    this.wait(done, cx);
                }))
        };
        let about = vec![about.join(" · ").into()];
        let accounts: Vec<_> = assistant
            .accounts
            .iter()
            .map(|account| self.permissions(center, client, account, cx))
            .collect();
        let not_asked: Vec<_> = center
            .read(cx)
            .tabs()
            .read(cx)
            .tabs()
            .tabs
            .iter()
            .filter_map(|tab| tab.account_key.clone())
            .filter(|user| {
                let id = format!("account:{user}");
                !assistant
                    .accounts
                    .iter()
                    .any(|known| known.account_id == id)
            })
            .map(|user| {
                v_flex()
                    .child(div().text_sm().child(user))
                    .child(crate::ui::muted(
                        tf("settings.assistantsNotRequested", &[("client", client)]),
                        cx,
                    ))
            })
            .collect();
        v_flex()
            .w_full()
            .gap_3()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .child(entry(client.clone().into(), about, remove, cx))
            .children(accounts)
            .children(not_asked)
    }

    /// The five permissions for one account. They wrap, so that a long
    /// translation of one shows whole.
    fn permissions(
        &self,
        center: &Entity<AssistantCenter>,
        client: &str,
        account: &AssistantAccount,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = &account.account_id;
        let user = id.strip_prefix("account:").unwrap_or(id).to_owned();
        let switches: Vec<_> = NEEDS
            .into_iter()
            .map(|need| {
                let allowed = allows(account, need);
                let label = need_label(need);
                let denied = !allowed && account.denied.contains(&need);
                let (center, client, id) = (center.clone(), client.to_owned(), id.clone());
                h_flex()
                    .w(rems(13.))
                    .gap_2()
                    .items_center()
                    .child(
                        Switch::new(SharedString::from(format!("allow-{client}-{id}-{need:?}")))
                            .checked(allowed)
                            .disabled(self.busy)
                            .accessibility_label(tf(
                                "settings.assistantsPermissionLabel",
                                &[("permission", &label), ("account", &user)],
                            ))
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let assistants = center.read(cx).assistants();
                                let done = assistants.set_permission(
                                    client.clone(),
                                    id.clone(),
                                    need,
                                    *on,
                                );
                                this.wait(done, cx);
                            })),
                    )
                    .child(div().min_w_0().text_sm().child(label))
                    .when(denied, |this| {
                        this.child(crate::ui::muted(t("settings.assistantsDenied"), cx))
                    })
            })
            .collect();
        v_flex()
            .w_full()
            .gap_1()
            .child(div().text_sm().child(user))
            .child(h_flex().w_full().flex_wrap().gap_2().children(switches))
    }

    // --- adding an assistant ---

    fn connect(
        &self,
        center: &Entity<AssistantCenter>,
        registrations: &[Registration],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let index = self.client.min(registrations.len().checked_sub(1)?);
        let shown = &registrations[index];
        let name = client_label(shown.client);
        let choose = {
            let this = cx.entity();
            ui::segmented(
                "assistant-client",
                registrations.iter().map(|one| client_label(one.client)),
                Some(index),
                move |index, _, cx| {
                    this.update(cx, |this, cx| {
                        (this.client, this.result, this.output) = (index, None, None);
                        cx.notify();
                    })
                },
                cx,
            )
        };
        let how = match (&shown.kind, &shown.config_hint) {
            (SnippetKind::Command, _) => t("settings.assistantsConnectCommand"),
            (_, Some(file)) => tf("settings.assistantsConnectYaml", &[("file", file)]),
            _ => t("settings.assistantsConnectJson"),
        };
        let action = shown.action.map(|action| {
            let (center, client) = (center.clone(), shown.client);
            let (id, label) = match action {
                RegistrationAction::RunCommand if self.connecting => {
                    ("assistant-register", "settings.assistantsRegisterRunning")
                }
                RegistrationAction::RunCommand => {
                    ("assistant-register", "settings.assistantsRegister")
                }
                RegistrationAction::CreateExtension => {
                    ("assistant-extension", "settings.assistantsCreateExtension")
                }
            };
            let (command, name) = (shown.text.clone(), name.clone());
            Button::new(id)
                .small()
                .primary()
                .label(t(label))
                .disabled(self.connecting)
                .on_click(cx.listener(move |this, _, window, cx| match action {
                    RegistrationAction::RunCommand => {
                        let ask = Ask {
                            page: cx.entity().downgrade(),
                            center: center.clone(),
                            client,
                            name: name.clone(),
                            command: command.clone().into(),
                        };
                        ask.open(window, cx)
                    }
                    RegistrationAction::CreateExtension => this.create_extension(&center, cx),
                }))
        });
        let explain = (shown.action == Some(RegistrationAction::CreateExtension))
            .then(|| crate::ui::muted(t("settings.assistantsExtensionExplain"), cx));
        let text = shown.text.clone();
        let copy = Button::new("assistant-copy")
            .small()
            .label(t("settings.assistantsCopy"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                (this.result, this.output) = (Some((true, t("settings.assistantsCopied"))), None);
                cx.notify();
            }));
        Some(
            ui::section(t("settings.assistantsConnect"), cx)
                .child(choose)
                .children(explain)
                .children(action.map(|button| h_flex().child(button)))
                .child(crate::ui::muted(how, cx))
                .child(code("assistant-snippet", shown.text.clone().into(), cx))
                .child(h_flex().child(copy))
                .when_some(self.result.clone(), |this, (good, text)| {
                    this.child(if good {
                        crate::ui::note(text, cx).into_any_element()
                    } else {
                        crate::ui::problem(text, cx).into_any_element()
                    })
                })
                .when_some(self.output.clone(), |this, output| {
                    this.child(code("assistant-output", output.into(), cx))
                }),
        )
    }

    fn register(
        &mut self,
        center: &Entity<AssistantCenter>,
        client: RegistrationClient,
        cx: &mut Context<Self>,
    ) {
        (self.connecting, self.result, self.output) = (true, None, None);
        let done = center.read(cx).assistants().register(client);
        cx.spawn(async move |this, cx| {
            let outcome = done.await.unwrap_or(RegisterOutcome::Failed {
                exit_code: None,
                output: String::new(),
            });
            this.update(cx, |this, cx| {
                this.connecting = false;
                this.result = Some(registered(&client_label(client), &outcome));
                if let RegisterOutcome::Failed { output, .. } = outcome {
                    this.output = Some(output).filter(|output| !output.is_empty());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn create_extension(&mut self, center: &Entity<AssistantCenter>, cx: &mut Context<Self>) {
        (self.connecting, self.result, self.output) = (true, None, None);
        let assistants = center.read(cx).assistants();
        let done = assistants.create_extension(env!("CARGO_PKG_VERSION"), ICON);
        cx.spawn(async move |this, cx| {
            let outcome = done.await.unwrap_or(ExtensionOutcome::WriteFailed);
            this.update(cx, |this, cx| {
                (this.connecting, this.result) = (false, Some(created(&outcome)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // --- agent accounts ---

    fn set_role(&self, user: &str, role: Option<AgentAccountRole>, cx: &mut App) {
        let patch = SettingsPatch {
            agent_account: Some(AgentAccountPatch {
                user_id: user.to_owned(),
                role,
            }),
            ..Default::default()
        };
        self.save(patch, cx);
    }

    fn agents(
        &self,
        center: &Entity<AssistantCenter>,
        tabs: &[AccountTabSummary],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let roles = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .agent_accounts
            .accounts
            .clone();
        // Marks of accounts that are not on this device any more.
        let gone: Vec<_> = roles
            .keys()
            .filter(|user| {
                !tabs
                    .iter()
                    .any(|tab| tab.account_key.as_ref() == Some(*user))
            })
            .cloned()
            .collect();
        if tabs.is_empty() && gone.is_empty() {
            return None;
        }
        let gone: Vec<_> = gone
            .into_iter()
            .map(|user| {
                let forget = {
                    let user = user.clone();
                    Button::new(SharedString::from(format!("agent-forget-{user}")))
                        .label(tf("settings.agentAccountForget", &[("user", &user)]))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_role(&user, None, cx);
                        }))
                };
                let about = vec![t("settings.agentAccountNotSignedIn")];
                entry(user.into(), about, forget, cx)
            })
            .collect();
        let accounts: Vec<_> = tabs
            .iter()
            .filter_map(|tab| Some((tab, tab.account_key.clone()?)))
            .map(|(tab, user)| {
                let role = roles.get(&user).copied();
                let label = tab_label(tab);
                let named = |id| tf(id, &[("account", &label)]);
                let mut about = user.clone();
                if let Some(device) = device(tab) {
                    about = format!("{about} · {device}");
                }
                let change = |role: fn(bool) -> Option<AgentAccountRole>| {
                    let (this, user) = (cx.entity(), user.clone());
                    move |on: bool, _: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| this.set_role(&user, role(on), cx))
                    }
                };
                let settings = {
                    let (tabs, tab) = (center.read(cx).tabs().clone(), tab.clone());
                    Button::new(SharedString::from(format!("agent-settings-{user}")))
                        .small()
                        .label(named("settings.agentAccountOpenSettings"))
                        .on_click(move |_, window, cx| {
                            window.close_all_dialogs(cx);
                            tabs.update(cx, |tabs, cx| tabs.open_settings(&tab, cx));
                        })
                };
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(ui::switch_card(
                        SharedString::from(format!("agent-{user}")),
                        Some("icons/bot.svg"),
                        named("settings.agentAccountSwitch"),
                        Some(about.into()),
                        role.is_some(),
                        false,
                        change(|on| on.then_some(AgentAccountRole { hide_tab: false })),
                        cx,
                    ))
                    .when_some(role, |this, role| {
                        this.child(ui::switch_card(
                            SharedString::from(format!("agent-hide-{user}")),
                            None,
                            named("settings.agentAccountHideTab"),
                            Some(t("settings.agentAccountHideTabDescription")),
                            role.hide_tab,
                            false,
                            change(|hide_tab| Some(AgentAccountRole { hide_tab })),
                            cx,
                        ))
                    })
                    .child(h_flex().child(settings))
            })
            .collect();
        Some(
            ui::section(t("settings.agentAccounts"), cx)
                .child(crate::ui::muted(t("settings.agentAccountsDescription"), cx))
                .children(gone)
                .children(accounts),
        )
    }

    // --- whom an agent answers ---

    fn change_senders(&self, change: impl FnOnce(&mut MentionAllowedSenders), cx: &mut App) {
        let values = &self.store.read(cx).state().settings.values;
        let mut list = values.mcp.allowed_senders.clone();
        change(&mut list);
        let patch = SettingsPatch {
            mcp_allowed_senders: Some(list),
            ..Default::default()
        };
        self.save(patch, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.sender.read(cx).value().trim().to_owned();
        if !is_user_id(&user) {
            self.invalid_sender = true;
            cx.notify();
            return;
        }
        ui::take(&self.sender, window, cx);
        self.change_senders(|list| add_sender(list, &user), cx);
    }

    fn senders(&self, tabs: &[AccountTabSummary], cx: &mut Context<Self>) -> Div {
        let values = &self.store.read(cx).state().settings.values;
        let list = values.mcp.allowed_senders.clone();
        // Core includes the accounts that are signed in, no others.
        let own: Vec<_> = tabs
            .iter()
            .filter(|tab| tab.status == AccountTabStatus::Ready)
            .filter_map(|tab| Some((tab.account_key.clone()?, tab_label(tab))))
            .collect();
        let is_own = |user: &String| own.iter().any(|(own, _)| own == user);
        let removed = |user: &String| list.removed.contains(user);
        let mut rows: Vec<(String, Vec<SharedString>, SharedString)> = Vec::new();
        for (user, label) in &own {
            let state = if removed(user) {
                "settings.allowedSendersExcluded"
            } else {
                "settings.allowedSendersImplicit"
            };
            rows.push((
                user.clone(),
                vec![user.clone().into(), t(state)],
                label.clone(),
            ));
        }
        for user in list.added.iter().filter(|user| !is_own(user)) {
            let about = vec![t("settings.allowedSendersAdded")];
            rows.push((user.clone(), about, user.clone().into()));
        }
        for user in list.removed.iter().filter(|user| !is_own(user)) {
            let about = vec![t("settings.allowedSendersExcluded")];
            rows.push((user.clone(), about, user.clone().into()));
        }
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(user, about, name)| {
                let (id, label, change): (_, _, fn(&mut MentionAllowedSenders, &str)) =
                    if removed(&user) {
                        ("restore", "settings.allowedSendersRestore", |list, user| {
                            list.removed.retain(|removed| removed != user)
                        })
                    } else if is_own(&user) {
                        ("exclude", "settings.allowedSendersExclude", exclude_sender)
                    } else {
                        ("remove", "settings.allowedSendersRemove", |list, user| {
                            list.added.retain(|added| added != user)
                        })
                    };
                let button = Button::new(SharedString::from(format!("sender-{id}-{user}")))
                    .label(tf(label, &[("user", &user)]))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_senders(|list| change(list, &user), cx);
                    }));
                entry(name, about, button, cx)
            })
            .collect();
        let empty = self.sender.read(cx).value().trim().is_empty();
        ui::section(t("settings.allowedSenders"), cx)
            .child(crate::ui::muted(t("settings.allowedSendersGuarantee"), cx))
            .child(crate::ui::muted(t("settings.allowedSendersDefault"), cx))
            .children(rows)
            .child(ui::labelled(
                t("settings.allowedSendersAddLabel"),
                &self.sender,
                false,
            ))
            .when(self.invalid_sender, |this| {
                this.child(crate::ui::problem(t("settings.allowedSendersInvalid"), cx))
            })
            .child(
                h_flex().child(
                    Button::new("sender-add")
                        .small()
                        .label(t("settings.allowedSendersAdd"))
                        .disabled(empty)
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
            )
    }
}

/// The question before another program's command is run.
struct Ask {
    page: WeakEntity<AssistantsPage>,
    center: Entity<AssistantCenter>,
    client: RegistrationClient,
    name: SharedString,
    command: SharedString,
}

impl Ask {
    fn open(self, window: &mut Window, cx: &mut App) {
        let ask = std::rc::Rc::new(self);
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let named = |id| tf(id, &[("client", &ask.name)]);
            let yes = ask.clone();
            dialog
                .title(named("settings.assistantsRegisterTitle"))
                .description(named("settings.assistantsRegisterExplain"))
                .child(code("assistant-command", ask.command.clone(), cx))
                .ok_text(t("settings.assistantsRegisterRun"))
                .ok_variant(ButtonVariant::Primary)
                .show_cancel(true)
                .cancel_text(t("action.cancel"))
                .on_ok(move |_, _, cx| {
                    yes.page
                        .update(cx, |page, cx| page.register(&yes.center, yes.client, cx))
                        .ok();
                    true
                })
        });
    }
}

fn code(id: &'static str, text: SharedString, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .w_full()
        .rounded(px(6.))
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .h_auto()
                .max_h(rems(12.))
                .overflow_y_scrollbar()
                .id(SharedString::from(format!("{id}-scroll")))
                .p_2()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .child(text),
        )
}

fn device(tab: &AccountTabSummary) -> Option<SharedString> {
    let known = |text: &Option<String>| {
        let text = text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    match (known(&tab.device_display_name), known(&tab.device_id)) {
        (Some(name), Some(id)) => Some(tf(
            "accountTabs.deviceSummary",
            &[("name", &name), ("deviceId", &id)],
        )),
        (None, Some(id)) => Some(tf("accountTabs.deviceIdOnly", &[("deviceId", &id)])),
        (name, None) => name.map(SharedString::from),
    }
}

impl Render for AssistantsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mcp = self.store.read(cx).state().settings.values.mcp.clone();
        let this = cx.entity();
        let page = v_flex().gap_4().child(
            ui::section(t("settings.categoryAssistants"), cx)
                .child(ui::switch_card(
                    "assistants-enable",
                    Some("icons/bot.svg"),
                    t("settings.assistantsEnable"),
                    Some(t("settings.assistantsEnableDescription")),
                    mcp.enabled,
                    false,
                    move |enabled, _, cx| {
                        let mut mcp = mcp.clone();
                        mcp.enabled = enabled;
                        let patch = SettingsPatch {
                            mcp: Some(mcp),
                            ..Default::default()
                        };
                        this.update(cx, |this, cx| this.save(patch, cx));
                    },
                    cx,
                ))
                .child(crate::ui::muted(t("settings.assistantsKeys"), cx)),
        );
        let Some(center) = self.center.clone() else {
            return page;
        };
        let state = center.read(cx).state().clone();
        let mut tabs = center.read(cx).tabs().read(cx).tabs().tabs.clone();
        tabs.retain(|tab| tab.account_key.is_some());
        let problems: Vec<_> = problems(&state)
            .into_iter()
            .map(|text| crate::ui::problem(text, cx))
            .collect();
        let pending = self.pending(&center, cx);
        let connected: Vec<_> = state
            .assistants
            .iter()
            .map(|assistant| self.assistant(&center, assistant, cx))
            .collect();
        let connect = self.connect(&center, &state.registrations, cx);
        let agents = self.agents(&center, &tabs, cx);
        page.children(problems)
            .children(pending)
            .child(
                ui::section(t("settings.assistantsConnected"), cx)
                    .when(connected.is_empty(), |this| {
                        this.child(crate::ui::muted(t("settings.assistantsNone"), cx))
                    })
                    .children(connected),
            )
            .children(connect)
            .children(agents)
            .child(self.senders(&tabs, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_sender_is_a_whole_user_id() {
        for good in ["@name:example.invalid", "@a.b:example.invalid"] {
            assert!(is_user_id(good), "{good}");
        }
        for bad in [
            "",
            "name",
            "@name",
            "@:example.invalid",
            "@name:",
            "@a b:x",
            "@a@b:x",
        ] {
            assert!(!is_user_id(bad), "{bad}");
        }
    }

    #[core::prelude::v1::test]
    fn adding_an_excluded_sender_only_lifts_the_exclusion() {
        let user = "@one:example.invalid";
        let mut list = MentionAllowedSenders::default();
        exclude_sender(&mut list, user);
        exclude_sender(&mut list, user);
        assert_eq!(list.removed, [user]);
        add_sender(&mut list, user);
        assert_eq!(list, MentionAllowedSenders::default());
        add_sender(&mut list, user);
        add_sender(&mut list, user);
        assert_eq!(list.added, [user]);
        exclude_sender(&mut list, user);
        assert!(list.added.is_empty());
        assert_eq!(list.removed, [user]);
    }
}
