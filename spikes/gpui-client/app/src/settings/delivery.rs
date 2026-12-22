//! Where Koushi itself forwards notifications from this device: e-mail
//! (Resend or SMTP) and ServerChan. The list shows what Core stored; the
//! editor works on a copy that nothing writes until Save. Secrets are
//! write-only: read from a masked field into the command, the field emptied at
//! once, and only Core's "is stored" flag is ever shown. Nothing here sends
//! anything; the test button asks Core to, and only when pressed.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::InputState,
        radio::RadioGroup,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand},
    state::{
        AuthSecret, DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
        DEFAULT_NOTIFICATION_SENDER_NAME, DEFAULT_RESEND_FROM_ADDRESS, DEFAULT_SERVERCHAN_ENDPOINT,
        MAX_NOTIFICATION_DELIVERY_MIN_INTERVAL_SECS, MAX_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
        MAX_NOTIFICATION_DELIVERY_SINKS, NotificationDeliveryContent,
        NotificationDeliveryOutcomeState, NotificationDeliveryPartnerLabel,
        NotificationDeliveryPresetState, NotificationDeliverySettings,
        NotificationDeliverySinkState, NotificationDeliveryTarget, NotificationDeliveryTargets,
        NotificationDeliveryTiming, NotificationSinkConfig, NotificationSinkSettings,
        SettingsPatch, SmtpTls,
    },
};

use super::ui;

const DEFAULT_RESEND_ENDPOINT: &str = "https://api.resend.com/emails";

use crate::{
    i18n::{t, tf},
    store::Store,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Resend,
    Smtp,
    ServerChan,
}

const KINDS: [(Kind, &str, &str); 3] = [
    (
        Kind::Resend,
        "settings.notificationDeliverySinkKindResend",
        "settings.notificationDeliveryPickResend",
    ),
    (
        Kind::Smtp,
        "settings.notificationDeliverySinkKindSmtp",
        "settings.notificationDeliveryPickSmtp",
    ),
    (
        Kind::ServerChan,
        "settings.notificationDeliverySinkKindServerChan",
        "settings.notificationDeliveryPickServerChan",
    ),
];

/// A new destination with the defaults of the shipped client.
pub(crate) fn new_sink(id: String, kind: Kind) -> NotificationSinkSettings {
    let config = match kind {
        Kind::Smtp => NotificationSinkConfig::Smtp {
            preset: None,
            host: String::new(),
            port: 465,
            tls: SmtpTls::Implicit,
            username: String::new(),
        },
        Kind::ServerChan => NotificationSinkConfig::ServerChan {
            endpoint: DEFAULT_SERVERCHAN_ENDPOINT.to_owned(),
        },
        Kind::Resend => NotificationSinkConfig::Resend {
            endpoint: DEFAULT_RESEND_ENDPOINT.to_owned(),
        },
    };
    NotificationSinkSettings {
        id,
        from_address: if kind == Kind::Resend {
            DEFAULT_RESEND_FROM_ADDRESS.to_owned()
        } else {
            String::new()
        },
        sender_name: if kind == Kind::ServerChan {
            String::new()
        } else {
            DEFAULT_NOTIFICATION_SENDER_NAME.to_owned()
        },
        config,
        targets: NotificationDeliveryTargets::default(),
        timing: NotificationDeliveryTiming::default(),
        ..Default::default()
    }
}

/// An id Core accepts: lower-case letters, digits, `-` and `_`.
fn fresh_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("sink-{nanos:x}")
}

/// Whether the non-secret setup that Core requires is filled in.
pub(crate) fn fields_ready(sink: &NotificationSinkSettings) -> bool {
    match &sink.config {
        NotificationSinkConfig::ServerChan { .. } => true,
        NotificationSinkConfig::Resend { .. } => !sink.destination.trim().is_empty(),
        NotificationSinkConfig::Smtp { host, port, .. } => {
            !sink.destination.trim().is_empty()
                && !sink.from_address.trim().is_empty()
                && !host.trim().is_empty()
                && *port > 0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setup {
    Configured,
    NeedsCredential,
    NeedsTargets,
    Incomplete,
}

pub(crate) fn setup_of(
    sink: &NotificationSinkSettings,
    state: Option<&NotificationDeliverySinkState>,
) -> Setup {
    if !fields_ready(sink) {
        Setup::Incomplete
    } else if !state.is_some_and(|s| s.secret_configured) {
        Setup::NeedsCredential
    } else if sink.targets.has_any() {
        Setup::Configured
    } else {
        Setup::NeedsTargets
    }
}

fn setup_id(setup: Setup) -> &'static str {
    match setup {
        Setup::Configured => "settings.notificationDeliveryStatusConfigured",
        Setup::NeedsCredential => "settings.notificationDeliveryStatusNeedsCredential",
        Setup::NeedsTargets => "settings.notificationDeliveryStatusNeedsTargets",
        Setup::Incomplete => "settings.notificationDeliveryStatusIncomplete",
    }
}

/// The vendor's own name for a preset, else the generic kind.
fn service_label(
    sink: &NotificationSinkSettings,
    presets: &[NotificationDeliveryPresetState],
) -> SharedString {
    match &sink.config {
        NotificationSinkConfig::Smtp { preset, .. } => preset
            .as_ref()
            .and_then(|id| presets.iter().find(|p| &p.id == id))
            .map(|p| SharedString::from(p.label.clone()))
            .unwrap_or_else(|| t("settings.notificationDeliverySinkKindSmtp")),
        NotificationSinkConfig::ServerChan { .. } => {
            t("settings.notificationDeliverySinkKindServerChan")
        }
        NotificationSinkConfig::Resend { .. } => t("settings.notificationDeliverySinkKindResend"),
    }
}

fn outcome_text(outcome: &NotificationDeliveryOutcomeState) -> SharedString {
    use NotificationDeliveryOutcomeState as O;
    match outcome {
        O::Accepted { .. } => t("settings.notificationDeliveryResultAccepted"),
        O::InvalidSecret { .. } => t("settings.notificationDeliveryResultInvalidSecret"),
        O::NotPermitted { .. } => t("settings.notificationDeliveryResultNotPermitted"),
        O::Rejected { .. } => t("settings.notificationDeliveryResultRejected"),
        O::Transport { .. } => t("settings.notificationDeliveryResultTransport"),
        O::RateLimited {
            retry_after_secs: None,
            ..
        } => t("settings.notificationDeliveryResultRateLimited"),
        O::RateLimited {
            retry_after_secs: Some(seconds),
            ..
        } => tf(
            "settings.notificationDeliveryResultRateLimitedAfter",
            &[("seconds", &seconds.to_string())],
        ),
    }
}

fn outcome_time(outcome: &NotificationDeliveryOutcomeState) -> u64 {
    use NotificationDeliveryOutcomeState as O;
    match outcome {
        O::Accepted { at_ms }
        | O::InvalidSecret { at_ms }
        | O::NotPermitted { at_ms }
        | O::Rejected { at_ms }
        | O::Transport { at_ms }
        | O::RateLimited { at_ms, .. } => *at_ms,
    }
}

pub struct DeliveryPage {
    store: Entity<Store>,
    editor: Option<Entity<SinkEditor>>,
    picking: bool,
    _subscriptions: Vec<Subscription>,
}

impl DeliveryPage {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            editor: None,
            picking: false,
            _subscriptions: vec![observe],
        }
    }

    fn open(
        &mut self,
        sink: NotificationSinkSettings,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| SinkEditor::new(self.store.clone(), sink, saved, window, cx));
        let done = cx.subscribe(&editor, |this, _, _: &Done, cx| {
            this.editor = None;
            cx.notify();
        });
        self.editor = Some(editor);
        self.picking = false;
        self._subscriptions.push(done);
        cx.notify();
    }
}

impl Render for DeliveryPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let delivery = &state.settings.values.delivery;
        let presets = &state.notification_delivery.presets;
        if let Some(editor) = &self.editor {
            return editor.clone().into_any_element();
        }
        let at_limit = delivery.sinks.len() >= MAX_NOTIFICATION_DELIVERY_SINKS;
        let rows = delivery.sinks.iter().enumerate().map(|(ix, sink)| {
            let sink_state = state
                .notification_delivery
                .sinks
                .iter()
                .find(|s| s.sink_id == sink.id);
            let setup = setup_of(sink, sink_state);
            let failed = sink_state
                .and_then(|s| s.last_outcome.as_ref())
                .is_some_and(|o| !matches!(o, NotificationDeliveryOutcomeState::Accepted { .. }));
            let service = service_label(sink, presets);
            let status = t(if setup == Setup::Configured {
                "settings.notificationDeliveryConfigured"
            } else {
                "settings.notificationDeliveryNotConfigured"
            });
            let edit = sink.clone();
            crate::ui::list_row(("sink", ix), false, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(format!("{service}: {status}"))
                .py_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(service))
                        .when(
                            !matches!(sink.config, NotificationSinkConfig::ServerChan { .. })
                                && !sink.destination.is_empty(),
                            |this| {
                                this.child(
                                    crate::ui::muted(sink.destination.clone(), cx).truncate(),
                                )
                            },
                        )
                        .child(crate::ui::muted(chips(sink), cx))
                        .when(failed, |this| {
                            this.child(crate::ui::problem(
                                t("settings.notificationDeliverySinkFailed"),
                                cx,
                            ))
                        }),
                )
                .child(crate::ui::muted(status, cx).flex_none())
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.open(edit.clone(), true, window, cx)
                    }),
                )
        });
        let picker = self.picking.then(|| {
            v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("settings.notificationDeliveryPickTitle")),
                )
                .children(
                    KINDS
                        .into_iter()
                        .enumerate()
                        .map(|(ix, (kind, name, hint))| {
                            crate::ui::list_row(("sink-kind", ix), false, cx)
                                .test_support()
                                .role(gpui_kit::Role::Button)
                                .aria_label(t(name))
                                .py_1()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().text_sm().child(t(name)))
                                        .child(crate::ui::muted(t(hint), cx)),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open(new_sink(fresh_id(), kind), false, window, cx)
                                }))
                        }),
                )
                .child(
                    h_flex().child(
                        Button::new("sink-pick-cancel")
                            .small()
                            .outline()
                            .label(t("action.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picking = false;
                                cx.notify();
                            })),
                    ),
                )
        });
        crate::ui::section(t("settings.notificationDelivery"), cx)
            .gap_3()
            .child(crate::ui::muted(
                t("settings.notificationDeliveryDescription"),
                cx,
            ))
            .child(crate::ui::muted(
                t("settings.notificationDeliveryRunningNote"),
                cx,
            ))
            .when(delivery.sinks.is_empty(), |this| {
                this.child(crate::ui::muted(
                    t("settings.notificationDeliverySinkEmpty"),
                    cx,
                ))
            })
            .children(rows)
            .when(picker.is_none(), |this| {
                this.child(
                    h_flex().child(
                        Button::new("sink-add")
                            .small()
                            .outline()
                            .disabled(at_limit)
                            .label(t("settings.notificationDeliveryAddSink"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picking = true;
                                cx.notify();
                            })),
                    ),
                )
            })
            .children(picker)
            .when(at_limit, |this| {
                this.child(crate::ui::muted(
                    tf(
                        "settings.notificationDeliverySinkLimit",
                        &[("count", &MAX_NOTIFICATION_DELIVERY_SINKS.to_string())],
                    ),
                    cx,
                ))
            })
            .into_any_element()
    }
}

/// The one-line summary of what a destination gets.
fn chips(sink: &NotificationSinkSettings) -> SharedString {
    let targets = &sink.targets;
    let mut parts = Vec::new();
    if targets.direct_messages {
        parts.push(t("settings.notificationDeliveryChipDirectMessages").to_string());
    }
    if targets.mentions {
        parts.push(t("settings.notificationDeliveryChipMentions").to_string());
    }
    if targets.keywords {
        parts.push(t("settings.notificationDeliveryChipKeywords").to_string());
    }
    if !targets.watched.is_empty() {
        parts.push(
            tf(
                "settings.notificationDeliveryChipWatched",
                &[("count", &targets.watched.len().to_string())],
            )
            .to_string(),
        );
    }
    if parts.is_empty() {
        t("settings.notificationDeliveryChipNoTargets")
    } else {
        parts.join(" · ").into()
    }
}

struct Done;

pub struct SinkEditor {
    store: Entity<Store>,
    draft: NotificationSinkSettings,
    saved: Option<NotificationSinkSettings>,
    to: Entity<InputState>,
    from: Entity<InputState>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    secret: Entity<InputState>,
    dwell: Entity<InputState>,
    interval: Entity<InputState>,
    prefix: Entity<InputState>,
    watch_filter: Entity<InputState>,
    secret_filled: bool,
    consent: bool,
    problem: Option<SharedString>,
    confirming_delete: bool,
    _subscriptions: Vec<Subscription>,
}

impl gpui_kit::EventEmitter<Done> for SinkEditor {}

impl SinkEditor {
    fn new(
        store: Entity<Store>,
        draft: NotificationSinkSettings,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |text: String,
                     placeholder: &'static str,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let input = ui::text_input(placeholder, window, cx);
            input.update(cx, |input, cx| input.set_value(text, window, cx));
            input
        };
        let (host, port, username) = match &draft.config {
            NotificationSinkConfig::Smtp {
                host,
                port,
                username,
                ..
            } => (host.clone(), port.to_string(), username.clone()),
            _ => Default::default(),
        };
        let prefix = match draft.content {
            NotificationDeliveryContent::Prefix { graphemes } => graphemes,
            _ => DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
        };
        let to = field(
            draft.destination.clone(),
            "settings.notificationDeliverySinkToPlaceholder",
            window,
            cx,
        );
        let from = field(draft.from_address.clone(), "", window, cx);
        let name = field(draft.sender_name.clone(), "", window, cx);
        // Core's own default name, which is not catalogue text.
        name.update(cx, |input, cx| {
            input.set_placeholder(DEFAULT_NOTIFICATION_SENDER_NAME, window, cx)
        });
        let dwell = field(draft.timing.dwell_secs.to_string(), "", window, cx);
        let interval = field(draft.timing.min_interval_secs.to_string(), "", window, cx);
        let watch_filter = field(
            String::new(),
            "settings.notificationDeliveryWatchedPick",
            window,
            cx,
        );
        let watch_typing = cx.observe(&watch_filter, |_, _, cx| cx.notify());
        let secret = ui::secret_input(secret_id(&draft.config), window, cx);
        let secret_typing = ui::watch_input(
            &secret,
            window,
            cx,
            |this, cx| {
                this.secret_filled = !this.secret.read(cx).value().is_empty();
                this.problem = None;
            },
            |_, _, _| {},
        );
        Self {
            store,
            saved: saved.then(|| draft.clone()),
            to,
            from,
            name,
            host: field(host, "", window, cx),
            port: field(port, "", window, cx),
            username: field(username, "", window, cx),
            secret,
            dwell,
            interval,
            prefix: field(prefix.to_string(), "", window, cx),
            watch_filter: watch_filter.clone(),
            draft,
            secret_filled: false,
            consent: false,
            problem: None,
            confirming_delete: false,
            _subscriptions: vec![secret_typing, watch_typing],
        }
    }

    /// The draft with what is typed into the fields, trimmed.
    fn composed(&self, cx: &App) -> NotificationSinkSettings {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let mut sink = self.draft.clone();
        sink.destination = text(&self.to);
        sink.from_address = text(&self.from);
        sink.sender_name = text(&self.name);
        if let NotificationSinkConfig::Smtp {
            host,
            port,
            username,
            ..
        } = &mut sink.config
        {
            *host = text(&self.host);
            *port = text(&self.port).parse().unwrap_or(0);
            *username = text(&self.username);
        }
        if let Ok(secs) = text(&self.dwell).parse::<u64>() {
            sink.timing.dwell_secs = secs.min(MAX_NOTIFICATION_DELIVERY_MIN_INTERVAL_SECS);
        }
        if let Ok(secs) = text(&self.interval).parse::<u64>() {
            sink.timing.min_interval_secs = secs.min(MAX_NOTIFICATION_DELIVERY_MIN_INTERVAL_SECS);
        }
        if matches!(sink.content, NotificationDeliveryContent::Prefix { .. }) {
            let graphemes = text(&self.prefix)
                .parse::<u32>()
                .unwrap_or(DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES)
                .clamp(1, MAX_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES);
            sink.content = NotificationDeliveryContent::Prefix { graphemes };
        }
        sink
    }

    fn sink_state(&self, cx: &App) -> Option<NotificationDeliverySinkState> {
        self.store
            .read(cx)
            .state()
            .notification_delivery
            .sinks
            .iter()
            .find(|s| s.sink_id == self.draft.id)
            .cloned()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sink = self.composed(cx);
        if !fields_ready(&sink) {
            self.problem = Some(t("settings.notificationDeliveryFieldsRequired"));
            cx.notify();
            return;
        }
        let is_new = self.saved.is_none();
        let identity_changed = self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.credential_identity() != sink.credential_identity());
        let serverchan = matches!(sink.config, NotificationSinkConfig::ServerChan { .. });
        let text_mode = sink.content.carries_text();
        // A stored consent that still names this kind, endpoint and recipient
        // covers it; a new ServerChan key is a new recipient.
        let covered =
            sink.effective_content().carries_text() && !(serverchan && self.secret_filled);
        let needs_consent = text_mode && !covered;
        let has_key = self.secret_filled || !sink.consent_recipient().is_empty();
        let secret_required =
            is_new || identity_changed || (serverchan && needs_consent && !has_key);
        let label = secret_label(&sink.config);
        if secret_required && !self.secret_filled {
            self.problem = Some(if identity_changed {
                tf(
                    "settings.notificationDeliverySecretReenter",
                    &[("label", &label)],
                )
            } else {
                tf(
                    "settings.notificationDeliverySecretRequired",
                    &[("label", &label)],
                )
            });
            cx.notify();
            return;
        }
        if needs_consent && !self.consent {
            self.problem = Some(t("settings.notificationDeliveryConsentRequired"));
            cx.notify();
            return;
        }
        // The secret leaves the field exactly once, into the command.
        let typed = ui::take(&self.secret, window, cx);
        self.secret_filled = false;
        let secret = (!typed.is_empty()).then(|| AuthSecret::new(typed.trim().to_owned()));
        let accept = needs_consent && self.consent;
        ui::send(
            &self.store,
            cx,
            t("settings.notificationDeliverySave"),
            move |request_id| {
                CoreCommand::App(AppCommand::SaveNotificationSink {
                    request_id,
                    sink,
                    secret,
                    accept_content_consent: accept,
                })
            },
        );
        // The list shows what Core stored; a refusal is reported as a notice.
        cx.emit(Done);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let id = self.draft.id.clone();
        let mut sinks = self
            .store
            .read(cx)
            .state()
            .settings
            .values
            .delivery
            .sinks
            .clone();
        sinks.retain(|sink| sink.id != id);
        let secret_id = id.clone();
        // The credential goes with the destination, so none is left orphaned.
        ui::send(
            &self.store,
            cx,
            t("settings.notificationDeliverySinkDelete"),
            move |request_id| {
                CoreCommand::App(AppCommand::ClearNotificationDeliverySecret {
                    request_id,
                    sink_id: secret_id,
                })
            },
        );
        ui::update_settings(
            &self.store,
            cx,
            SettingsPatch {
                delivery: Some(NotificationDeliverySettings { sinks }),
                ..Default::default()
            },
        );
        cx.emit(Done);
    }

    fn test(&self, cx: &mut Context<Self>) {
        let sink_id = self.draft.id.clone();
        ui::send(
            &self.store,
            cx,
            t("settings.notificationDeliverySinkTest"),
            move |request_id| {
                CoreCommand::App(AppCommand::TestNotificationDelivery {
                    request_id,
                    sink_id,
                })
            },
        );
    }

    fn watched_label(&self, target: &NotificationDeliveryTarget, cx: &App) -> Option<String> {
        let state = self.store.read(cx).state();
        match target {
            NotificationDeliveryTarget::Room { room_id } => state
                .rooms
                .iter()
                .find(|r| &r.room_id == room_id)
                .map(|r| r.display_label.clone()),
            NotificationDeliveryTarget::Space { space_id } => state
                .spaces
                .iter()
                .find(|s| &s.space_id == space_id)
                .map(|s| s.display_name.clone()),
        }
    }

    /// Rooms and spaces matching the filter that are not watched yet.
    fn watch_candidates(&self, cx: &App) -> Vec<(NotificationDeliveryTarget, String)> {
        let filter = self.watch_filter.read(cx).value().to_lowercase();
        let state = self.store.read(cx).state();
        let watched = &self.draft.targets.watched;
        let rooms = state.rooms.iter().map(|r| {
            (
                NotificationDeliveryTarget::Room {
                    room_id: r.room_id.clone(),
                },
                r.display_label.clone(),
            )
        });
        let spaces = state.spaces.iter().map(|s| {
            (
                NotificationDeliveryTarget::Space {
                    space_id: s.space_id.clone(),
                },
                s.display_name.clone(),
            )
        });
        spaces
            .chain(rooms)
            .filter(|(target, label)| {
                !watched.contains(target) && label.to_lowercase().contains(&filter)
            })
            .take(8)
            .collect()
    }

    fn change(
        &mut self,
        update: impl FnOnce(&mut NotificationSinkSettings),
        cx: &mut Context<Self>,
    ) {
        update(&mut self.draft);
        self.problem = None;
        cx.notify();
    }
}

/// Core's cap on the watch list (not exported from the state crate); Core
/// canonicalizes anyway, this only stops offering more.
const MAX_NOTIFICATION_DELIVERY_WATCHED_TARGETS: usize = 64;

fn secret_label(config: &NotificationSinkConfig) -> SharedString {
    t(secret_id(config))
}

fn secret_id(config: &NotificationSinkConfig) -> &'static str {
    match config {
        NotificationSinkConfig::Resend { .. } => "settings.notificationDeliverySecretResend",
        NotificationSinkConfig::Smtp { .. } => "settings.notificationDeliverySinkSecret",
        NotificationSinkConfig::ServerChan { .. } => {
            "settings.notificationDeliverySecretServerChan"
        }
    }
}

/// What a recipient would see, as Core's own digest renderer makes it from the
/// draft as it is now. Nothing is stored or sent, and it is drawn afresh with
/// every edit.
fn preview_block(
    sink: &NotificationSinkSettings,
    state: &koushi_gpui_bridge::state::AppState,
    serverchan: bool,
    cx: &App,
) -> impl IntoElement {
    let preview = koushi_gpui_bridge::delivery::preview_notification_delivery(
        sink,
        "@alex:example.org".to_owned(),
        t("settings.notificationDeliveryPreviewSampleAlias").to_string(),
        t("settings.notificationDeliveryPreviewSampleMessage").to_string(),
        koushi_gpui_bridge::state::resolve_catalog_locale(&state.settings.values.locale),
    );
    crate::ui::section(t("settings.notificationDeliveryPreview"), cx)
        .id("sink-preview")
        .test_support()
        .gap_1()
        .child(crate::ui::muted(
            t("settings.notificationDeliveryPreviewHint"),
            cx,
        ))
        .when(!serverchan, |this| {
            this.child(crate::ui::fact(
                t("settings.notificationDeliveryPreviewSender"),
                preview.sender_name.clone(),
                cx,
            ))
        })
        .child(crate::ui::fact(
            t(if serverchan {
                "settings.notificationDeliveryPreviewTitle"
            } else {
                "settings.notificationDeliveryPreviewSubject"
            }),
            preview.subject.clone(),
            cx,
        ))
        .child(crate::ui::fact(
            t("settings.notificationDeliveryPreviewBody"),
            preview.body.clone(),
            cx,
        ))
}

impl Render for SinkEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let presets = state.notification_delivery.presets.clone();
        let sink_state = self.sink_state(cx);
        let composed = self.composed(cx);
        let service = service_label(&composed, &presets);
        let is_new = self.saved.is_none();
        let serverchan = matches!(composed.config, NotificationSinkConfig::ServerChan { .. });
        let smtp = matches!(composed.config, NotificationSinkConfig::Smtp { .. });
        let identity_changed = self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.credential_identity() != composed.credential_identity());
        let secret_configured =
            sink_state.as_ref().is_some_and(|s| s.secret_configured) && !identity_changed;
        let label = secret_label(&composed.config);
        let title = if is_new {
            tf(
                "settings.notificationDeliveryNewDestinationOf",
                &[("service", &service)],
            )
        } else {
            service.clone()
        };
        let text_mode = composed.content.carries_text();
        let covered =
            composed.effective_content().carries_text() && !(serverchan && self.secret_filled);
        let needs_consent = text_mode && !covered;
        let mode = match composed.content {
            NotificationDeliveryContent::NamesOnly => 0,
            NotificationDeliveryContent::Prefix { .. } => 1,
            NotificationDeliveryContent::Full => 2,
        };
        let text_available =
            !serverchan || self.secret_filled || !composed.consent_recipient().is_empty();
        let this = cx.entity();
        let target_row = |id: &'static str,
                          label: &'static str,
                          checked: bool,
                          change: fn(&mut NotificationDeliveryTargets, bool),
                          cx: &App| {
            let this = this.clone();
            ui::switch_row(
                id,
                t(label),
                None,
                checked,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        this.change(|s| change(&mut s.targets, value), cx)
                    })
                },
                cx,
            )
        };
        let preset_chips = if let NotificationSinkConfig::Smtp { preset, .. } = &composed.config {
            let current = preset.clone();
            Some(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .child(t("settings.notificationDeliverySinkPreset")),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .child({
                                let button = Button::new("preset-custom")
                                    .small()
                                    .label(t("settings.notificationDeliverySinkPresetCustom"));
                                let button = if current.is_none() {
                                    button.primary()
                                } else {
                                    button.outline()
                                };
                                button.on_click(cx.listener(|this, _, _, cx| {
                                    this.change(
                                        |s| {
                                            if let NotificationSinkConfig::Smtp { preset, .. } =
                                                &mut s.config
                                            {
                                                *preset = None;
                                            }
                                        },
                                        cx,
                                    )
                                }))
                            })
                            .children(presets.iter().enumerate().map(|(ix, preset)| {
                                let selected = current.as_deref() == Some(preset.id.as_str());
                                let button = Button::new(("preset", ix))
                                    .small()
                                    .label(preset.label.clone());
                                let button = if selected {
                                    button.primary()
                                } else {
                                    button.outline()
                                };
                                let preset = preset.clone();
                                button.on_click(cx.listener(move |this, _, window, cx| {
                                    // The preset is Core's table; the user may still edit the result.
                                    let from = this.from.read(cx).value().trim().to_owned();
                                    let username = if preset.username_is_full_address {
                                        from
                                    } else {
                                        String::new()
                                    };
                                    this.host.update(cx, |i, cx| {
                                        i.set_value(preset.host.clone(), window, cx)
                                    });
                                    this.port.update(cx, |i, cx| {
                                        i.set_value(preset.port.to_string(), window, cx)
                                    });
                                    this.username
                                        .update(cx, |i, cx| i.set_value(username, window, cx));
                                    let (id, port, tls) =
                                        (preset.id.clone(), preset.port, preset.tls);
                                    let host = preset.host.clone();
                                    this.change(
                                        move |s| {
                                            if let NotificationSinkConfig::Smtp {
                                                preset,
                                                tls: t,
                                                port: p,
                                                host: h,
                                                ..
                                            } = &mut s.config
                                            {
                                                *preset = Some(id);
                                                *t = tls;
                                                *p = port;
                                                *h = host;
                                            }
                                        },
                                        cx,
                                    )
                                }))
                            })),
                    )
                    .child(crate::ui::muted(
                        t("settings.notificationDeliverySinkPresetHint"),
                        cx,
                    )),
            )
        } else {
            None
        };
        let tls = match &composed.config {
            NotificationSinkConfig::Smtp { tls, .. } => Some(*tls),
            _ => None,
        };
        let setup = setup_of(&composed, sink_state.as_ref());
        let outcome = sink_state.as_ref().and_then(|s| s.last_outcome.as_ref());
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        Button::new("sink-back")
                            .small()
                            .ghost()
                            .label(t("action.cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
                    ),
            )
            .child(
                crate::ui::section(t("settings.notificationDeliveryCredentials"), cx)
                    .gap_2()
                    .when(serverchan, |this| {
                        this.child(crate::ui::muted(
                            t("settings.notificationDeliveryServerChanIntro"),
                            cx,
                        ))
                        .child(crate::ui::muted(
                            t("settings.notificationDeliveryServerChanLimits"),
                            cx,
                        ))
                    })
                    .children(preset_chips)
                    .when(smtp, |this| {
                        this.child(ui::labelled(
                            t("settings.notificationDeliverySinkFrom"),
                            &self.from,
                            false,
                        ))
                        .child(ui::labelled(
                            t("settings.notificationDeliverySinkName"),
                            &self.name,
                            false,
                        ))
                    })
                    .when(!serverchan, |this| {
                        this.child(ui::labelled(
                            t("settings.notificationDeliverySinkTo"),
                            &self.to,
                            false,
                        ))
                    })
                    .when(
                        matches!(composed.config, NotificationSinkConfig::Resend { .. }),
                        |this| {
                            this.child(crate::ui::muted(
                                t("settings.notificationDeliveryResendToHint"),
                                cx,
                            ))
                        },
                    )
                    .when(smtp, |this| {
                        this.child(ui::labelled(
                            t("settings.notificationDeliverySinkHost"),
                            &self.host,
                            false,
                        ))
                        .child(ui::labelled(
                            t("settings.notificationDeliverySinkPort"),
                            &self.port,
                            false,
                        ))
                        .child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .child(t("settings.notificationDeliverySinkTls")),
                                )
                                .child(
                                    RadioGroup::new("sink-tls")
                                        .children([
                                            t("settings.notificationDeliverySinkTlsImplicit"),
                                            t("settings.notificationDeliverySinkTlsStartTls"),
                                        ])
                                        .selected_index(
                                            tls.map(|t| usize::from(t == SmtpTls::StartTls)),
                                        )
                                        .on_change(cx.listener(|this, index: &usize, _, cx| {
                                            let next = if *index == 0 {
                                                SmtpTls::Implicit
                                            } else {
                                                SmtpTls::StartTls
                                            };
                                            this.change(
                                                |s| {
                                                    if let NotificationSinkConfig::Smtp {
                                                        tls,
                                                        ..
                                                    } = &mut s.config
                                                    {
                                                        *tls = next;
                                                    }
                                                },
                                                cx,
                                            )
                                        })),
                                ),
                        )
                        .child(ui::labelled(
                            t("settings.notificationDeliverySinkUsername"),
                            &self.username,
                            false,
                        ))
                    })
                    .child(ui::labelled(label.clone(), &self.secret, false))
                    .when(!is_new, |this| {
                        this.child(crate::ui::muted(
                            if identity_changed {
                                tf(
                                    "settings.notificationDeliverySecretReenter",
                                    &[("label", &label)],
                                )
                            } else if secret_configured {
                                t("settings.notificationDeliverySinkSecretSet")
                            } else {
                                t("settings.notificationDeliverySinkSecretMissing")
                            },
                            cx,
                        ))
                    })
                    .when(
                        sink_state
                            .as_ref()
                            .is_some_and(|s| s.secret_retired && !s.secret_configured),
                        |this| {
                            this.child(crate::ui::muted(
                                t("settings.notificationDeliverySinkSecretRetired"),
                                cx,
                            ))
                        },
                    ),
            )
            .child(
                crate::ui::section(t("settings.notificationDeliveryTriggers"), cx)
                    .gap_3()
                    .child(target_row(
                        "sink-dm",
                        "settings.notificationDeliveryDirectMessages",
                        composed.targets.direct_messages,
                        |t, v| t.direct_messages = v,
                        cx,
                    ))
                    .child(target_row(
                        "sink-mentions",
                        "settings.notificationDeliveryMentions",
                        composed.targets.mentions,
                        |t, v| t.mentions = v,
                        cx,
                    ))
                    .child(target_row(
                        "sink-keywords",
                        "settings.notificationDeliveryKeywords",
                        composed.targets.keywords,
                        |t, v| t.keywords = v,
                        cx,
                    ))
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryKeywordsHint"),
                        cx,
                    )),
            )
            .child(self.watched_section(&composed, cx))
            .child(
                crate::ui::section(t("settings.notificationDeliveryContent"), cx)
                    .gap_2()
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryContentAlwaysSent"),
                        cx,
                    ))
                    .child(
                        RadioGroup::new("sink-content")
                            .children([
                                t("settings.notificationDeliveryContentNamesOnly"),
                                t("settings.notificationDeliveryContentPrefix"),
                                t("settings.notificationDeliveryContentFull"),
                            ])
                            .selected_index(Some(mode))
                            .on_change(cx.listener(move |this, index: &usize, _, cx| {
                                let index = *index;
                                if index != 0 && !text_available {
                                    return;
                                }
                                this.consent = false;
                                this.change(
                                    |s| match index {
                                        0 => {
                                            s.content = NotificationDeliveryContent::NamesOnly;
                                            s.content_consent = None;
                                        }
                                        1 => {
                                            s.content = NotificationDeliveryContent::Prefix {
                                                graphemes:
                                                    DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
                                            }
                                        }
                                        _ => s.content = NotificationDeliveryContent::Full,
                                    },
                                    cx,
                                )
                            })),
                    )
                    .when(!text_available, |this| {
                        this.child(crate::ui::muted(
                            t("settings.notificationDeliveryContentNeedsKey"),
                            cx,
                        ))
                    })
                    .when(mode == 1, |this| {
                        this.child(ui::labelled(
                            t("settings.notificationDeliveryContentPrefixCount"),
                            &self.prefix,
                            false,
                        ))
                    })
                    .when(text_mode, |this| {
                        let destination = if serverchan {
                            t("settings.notificationDeliveryConsentServerChanRecipient").to_string()
                        } else {
                            composed.destination.clone()
                        };
                        this.child(crate::ui::muted(
                            tf(
                                "settings.notificationDeliveryContentLimit",
                                &[
                                    ("service", &service),
                                    ("count", &composed.text_budget_graphemes().to_string()),
                                ],
                            ),
                            cx,
                        ))
                        .child(crate::ui::muted(
                            tf(
                                "settings.notificationDeliveryContentPlaintext",
                                &[("service", &service)],
                            ),
                            cx,
                        ))
                        .when(needs_consent, |this| {
                            this.child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(t("settings.notificationDeliveryConsentTitle")),
                                    )
                                    .child(crate::ui::muted(
                                        tf(
                                            "settings.notificationDeliveryConsentBody",
                                            &[("service", &service), ("destination", &destination)],
                                        ),
                                        cx,
                                    ))
                                    .child(crate::ui::muted(
                                        t("settings.notificationDeliveryConsentRebind"),
                                        cx,
                                    ))
                                    .child(
                                        Checkbox::new("sink-consent")
                                            .label(t(
                                                "settings.notificationDeliveryConsentAcknowledge",
                                            ))
                                            .checked(self.consent)
                                            .on_click(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.consent = *checked;
                                                    this.problem = None;
                                                    cx.notify();
                                                },
                                            )),
                                    ),
                            )
                        })
                    })
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryContentFallback"),
                        cx,
                    ))
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryContentIndependent"),
                        cx,
                    ))
                    .child(ui::switch_row_when(
                        "sink-partner-alias",
                        t("settings.notificationDeliveryPartnerAlias"),
                        None,
                        composed.direct_partner_label
                            == NotificationDeliveryPartnerLabel::LocalAlias,
                        false,
                        {
                            let editor = this.clone();
                            move |on, _, cx| {
                                editor.update(cx, |editor, cx| {
                                    editor.change(
                                        |s| {
                                            s.direct_partner_label = if on {
                                                NotificationDeliveryPartnerLabel::LocalAlias
                                            } else {
                                                NotificationDeliveryPartnerLabel::MatrixId
                                            }
                                        },
                                        cx,
                                    )
                                })
                            }
                        },
                        cx,
                    ))
                    .child(crate::ui::muted(
                        tf(
                            "settings.notificationDeliveryPartnerAliasHint",
                            &[("service", &service)],
                        ),
                        cx,
                    ))
                    .child(preview_block(&composed, &state, serverchan, cx)),
            )
            .child(
                crate::ui::section(t("settings.notificationDeliveryTiming"), cx)
                    .gap_2()
                    .child(ui::labelled(
                        t("settings.notificationDeliveryDwell"),
                        &self.dwell,
                        false,
                    ))
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryDwellDescription"),
                        cx,
                    ))
                    .child(ui::labelled(
                        t("settings.notificationDeliveryInterval"),
                        &self.interval,
                        false,
                    ))
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryIntervalDescription"),
                        cx,
                    ))
                    .child({
                        let this = cx.entity();
                        ui::switch_row(
                            "sink-unfocused",
                            t("settings.notificationDeliveryOnlyUnfocused"),
                            None,
                            composed.timing.only_when_unfocused,
                            move |value, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.change(|s| s.timing.only_when_unfocused = value, cx)
                                })
                            },
                            cx,
                        )
                    }),
            )
            .when(!is_new, |this| {
                this.child(
                    crate::ui::section(t("settings.notificationDeliveryOutcome"), cx)
                        .gap_2()
                        .child(crate::ui::muted(t(setup_id(setup)), cx))
                        .child(crate::ui::muted(
                            match outcome {
                                None => t("settings.notificationDeliveryNeverSent"),
                                Some(o) => format!(
                                    "{} {}",
                                    tf(
                                        "settings.notificationDeliveryLastAttempt",
                                        &[("time", &crate::format::moment(outcome_time(o)))],
                                    ),
                                    outcome_text(o)
                                )
                                .into(),
                            },
                            cx,
                        ))
                        .child(crate::ui::muted(
                            t("settings.notificationDeliveryAcceptedHint"),
                            cx,
                        ))
                        .child(
                            h_flex().child(
                                Button::new("sink-test")
                                    .small()
                                    .outline()
                                    .disabled(
                                        !sink_state.as_ref().is_some_and(|s| s.secret_configured),
                                    )
                                    .label(t("settings.notificationDeliverySinkTest"))
                                    .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                            ),
                        )
                        .when(
                            !sink_state.as_ref().is_some_and(|s| s.secret_configured),
                            |this| {
                                this.child(crate::ui::muted(
                                    t("settings.notificationDeliveryTestNeedsSecret"),
                                    cx,
                                ))
                            },
                        ),
                )
            })
            .when_some(self.problem.clone(), |this, text| {
                this.child(crate::ui::problem(text, cx))
            })
            .child(self.footer(is_new, service, cx))
    }
}

impl SinkEditor {
    fn footer(&self, is_new: bool, service: SharedString, cx: &mut Context<Self>) -> Div {
        if self.confirming_delete {
            return v_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .child(t("settings.notificationDeliverySinkDeleteConfirm")),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("sink-delete-cancel")
                                .small()
                                .outline()
                                .label(t("action.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirming_delete = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("sink-delete-confirm")
                                .small()
                                .danger()
                                .label(t("settings.notificationDeliverySinkDeleteAction"))
                                .accessibility_label(format!(
                                    "{}: {service}",
                                    t("settings.notificationDeliverySinkDeleteAction")
                                ))
                                .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                        ),
                );
        }
        h_flex()
            .gap_2()
            .flex_wrap()
            .when(!is_new, |this| {
                this.child(
                    Button::new("sink-delete")
                        .small()
                        .ghost()
                        .label(t("settings.notificationDeliverySinkDelete"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirming_delete = true;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("sink-cancel")
                    .small()
                    .outline()
                    .label(t("action.cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
            )
            .child(
                Button::new("sink-save")
                    .small()
                    .primary()
                    .label(t("settings.notificationDeliverySave"))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
    }
}

impl SinkEditor {
    /// The rooms and spaces this destination is sent for whatever their
    /// category, and a filtered list to add more.
    fn watched_section(&self, composed: &NotificationSinkSettings, cx: &mut Context<Self>) -> Div {
        let watched = composed.targets.watched.clone();
        let at_limit = watched.len() >= MAX_NOTIFICATION_DELIVERY_WATCHED_TARGETS;
        let candidates = if at_limit {
            Vec::new()
        } else {
            self.watch_candidates(cx)
        };
        crate::ui::section(t("settings.notificationDeliveryWatched"), cx)
            .gap_2()
            .child(crate::ui::muted(
                t("settings.notificationDeliveryWatchedDescription"),
                cx,
            ))
            .when(watched.is_empty(), |this| {
                this.child(crate::ui::muted(
                    t("settings.notificationDeliveryWatchedEmpty"),
                    cx,
                ))
            })
            .children(watched.into_iter().enumerate().map(|(index, target)| {
                let label = self
                    .watched_label(&target, cx)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t("settings.notificationDeliveryWatchedUnknown"));
                let kind = t(match target {
                    NotificationDeliveryTarget::Room { .. } => {
                        "settings.notificationDeliveryWatchedRooms"
                    }
                    NotificationDeliveryTarget::Space { .. } => {
                        "settings.notificationDeliveryWatchedSpaces"
                    }
                });
                let remove_label = tf(
                    "settings.notificationDeliveryWatchedRemove",
                    &[("room", &label)],
                );
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(crate::ui::label(label))
                    .child(crate::ui::muted(kind, cx))
                    .child(
                        Button::new(("sink-unwatch", index))
                            .small()
                            .label(t("settings.notificationDeliverySinkRemove"))
                            .tooltip(remove_label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change(
                                    |s| {
                                        if index < s.targets.watched.len() {
                                            s.targets.watched.remove(index);
                                        }
                                    },
                                    cx,
                                )
                            })),
                    )
            }))
            .child(ui::labelled(
                t("settings.notificationDeliveryWatchedAdd"),
                &self.watch_filter,
                at_limit,
            ))
            .children(
                candidates
                    .into_iter()
                    .enumerate()
                    .map(|(i, (target, label))| {
                        crate::ui::list_row(("sink-watch-add", i), false, cx)
                            .test_support()
                            .child(crate::ui::label(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let target = target.clone();
                                this.change(|s| s.targets.watched.push(target), cx);
                                this.watch_filter
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }))
                    }),
            )
            .when(at_limit, |this| {
                this.child(crate::ui::muted(
                    tf(
                        "settings.notificationDeliveryWatchedLimit",
                        &[(
                            "count",
                            &MAX_NOTIFICATION_DELIVERY_WATCHED_TARGETS.to_string(),
                        )],
                    ),
                    cx,
                ))
            })
    }
}
