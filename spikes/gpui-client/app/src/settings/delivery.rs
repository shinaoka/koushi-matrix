//! Where Koushi itself forwards notifications from this device: e-mail
//! (Resend or SMTP) and ServerChan. The list shows what Core stored; the
//! editor works on a copy that nothing writes until Save. Secrets are
//! write-only: read from a masked field into the command, the field emptied at
//! once, and only Core's "is stored" flag is ever shown. Nothing here sends
//! anything; the test button asks Core to, and only when pressed.

use gpui_kit::{
    component::{
        Disableable as _, Selectable as _, Sizable as _,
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
    delivery::{ServerChanSendKeyError, validate_serverchan_sendkey},
    protocol::{AppCommand, CoreCommand, CoreEvent, RequestId, event::IntentOutcome},
    state::{
        AuthSecret, DEFAULT_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
        DEFAULT_NOTIFICATION_SENDER_NAME, DEFAULT_RESEND_FROM_ADDRESS, DEFAULT_SERVERCHAN_ENDPOINT,
        MAX_NOTIFICATION_DELIVERY_MIN_INTERVAL_SECS, MAX_NOTIFICATION_DELIVERY_PREFIX_GRAPHEMES,
        MAX_NOTIFICATION_DELIVERY_SINKS, NotificationDeliveryContent,
        NotificationDeliveryOutcomeState, NotificationDeliveryPartnerLabel,
        NotificationDeliveryPresetState, NotificationDeliverySettings,
        NotificationDeliverySinkState, NotificationDeliveryTarget, NotificationDeliveryTargets,
        NotificationDeliveryTiming, NotificationSinkConfig, NotificationSinkSettings, RoomSummary,
        SettingsPatch, SmtpTls, SpaceSummary, normalize_cjk_search_text,
    },
};

use super::ui;

const DEFAULT_RESEND_ENDPOINT: &str = "https://api.resend.com/emails";
const SERVERCHAN_SETUP_URL: &str = "https://sct.ftqq.com";

use crate::{
    i18n::{t, tf},
    store::{Store, StoreEvent},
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

/// Seconds as minutes with at most one decimal.
fn minutes(secs: u64) -> String {
    let tenths = (secs * 10 + 30) / 60;
    if tenths.is_multiple_of(10) {
        (tenths / 10).to_string()
    } else {
        format!("{}.{}", tenths / 10, tenths % 10)
    }
}

/// What is wrong with a typed SendKey, before it is sent anywhere.
pub(crate) fn send_key_problem(typed: &str) -> Option<&'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    match validate_serverchan_sendkey(typed) {
        Ok(()) => None,
        Err(ServerChanSendKeyError::ServerChan3Key) => {
            Some("settings.notificationDeliveryServerChanKeySctp")
        }
        Err(ServerChanSendKeyError::Malformed) => {
            Some("settings.notificationDeliveryServerChanKeyMalformed")
        }
    }
}

/// The one-line summary of what a destination gets: for whom, how much of the
/// text, and after how long.
pub(crate) fn chips(sink: &NotificationSinkSettings) -> SharedString {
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
        parts.push(t("settings.notificationDeliveryChipNoTargets").to_string());
    }
    parts.push(
        match sink.effective_content() {
            NotificationDeliveryContent::NamesOnly => {
                t("settings.notificationDeliveryChipNamesOnly")
            }
            NotificationDeliveryContent::Prefix { graphemes } => tf(
                "settings.notificationDeliveryChipPrefix",
                &[("count", &graphemes.to_string())],
            ),
            NotificationDeliveryContent::Full => t("settings.notificationDeliveryChipFull"),
        }
        .to_string(),
    );
    parts.push(
        tf(
            "settings.notificationDeliveryChipDwell",
            &[("minutes", &minutes(sink.timing.dwell_secs))],
        )
        .to_string(),
    );
    parts.join(" · ").into()
}

struct Done;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Saving {
    Idle,
    Asked(RequestId),
    Failed,
}

fn watch_candidates_for(
    rooms: &[RoomSummary],
    spaces: &[SpaceSummary],
    watched: &[NotificationDeliveryTarget],
    filter: &str,
) -> Vec<(NotificationDeliveryTarget, String)> {
    let filter = normalize_cjk_search_text(filter);
    let rooms = rooms.iter().map(|room| {
        (
            NotificationDeliveryTarget::Room {
                room_id: room.room_id.clone(),
            },
            room.display_label.clone(),
        )
    });
    let spaces = spaces.iter().map(|space| {
        (
            NotificationDeliveryTarget::Space {
                space_id: space.space_id.clone(),
            },
            space.display_name.clone(),
        )
    });
    spaces
        .chain(rooms)
        .filter(|(target, label)| {
            !watched.contains(target) && normalize_cjk_search_text(label).contains(&filter)
        })
        .take(8)
        .collect()
}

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
    endpoint: Entity<InputState>,
    advanced: bool,
    saving: Saving,
    testing: Option<RequestId>,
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
        let endpoint = match &draft.config {
            NotificationSinkConfig::Resend { endpoint }
            | NotificationSinkConfig::ServerChan { endpoint } => endpoint.clone(),
            NotificationSinkConfig::Smtp { .. } => String::new(),
        };
        let answers = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
            this.answered(event, cx)
        });
        let secret = ui::secret_input(secret_id(&draft.config), window, cx);
        let secret_typing = ui::watch_input(
            &secret,
            window,
            cx,
            |this, cx| {
                this.secret_filled = !this.secret.read(cx).value().is_empty();
                this.problem = None;
                this.edited();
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
            endpoint: field(endpoint, "", window, cx),
            advanced: false,
            saving: Saving::Idle,
            testing: None,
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
            _subscriptions: vec![secret_typing, watch_typing, answers],
        }
    }

    /// The draft with what is typed into the fields, trimmed.
    fn composed(&self, cx: &App) -> NotificationSinkSettings {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let mut sink = self.draft.clone();
        sink.destination = text(&self.to);
        sink.from_address = text(&self.from);
        sink.sender_name = text(&self.name);
        match &mut sink.config {
            NotificationSinkConfig::Smtp {
                host,
                port,
                username,
                ..
            } => {
                *host = text(&self.host);
                *port = text(&self.port).parse().unwrap_or(0);
                *username = text(&self.username);
            }
            NotificationSinkConfig::Resend { endpoint }
            | NotificationSinkConfig::ServerChan { endpoint } => *endpoint = text(&self.endpoint),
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

    /// Core's answer to a save or a test. The editor closes only once the save
    /// is stored, so a refusal leaves what was typed in place.
    fn answered(&mut self, event: &StoreEvent, cx: &mut Context<Self>) {
        let (request, stored) = match event {
            StoreEvent::Core(CoreEvent::IntentLifecycle {
                request_id,
                outcome,
                ..
            }) => (*request_id, *outcome == IntentOutcome::Committed),
            StoreEvent::Failed { request_id, .. } => (*request_id, false),
            // The answer may be among what was dropped.
            StoreEvent::Lagged => {
                if matches!(self.saving, Saving::Asked(_)) {
                    self.saving = Saving::Idle;
                }
                self.testing = None;
                cx.notify();
                return;
            }
            _ => return,
        };
        if self.saving == Saving::Asked(request) {
            if stored {
                cx.emit(Done);
            } else {
                self.saving = Saving::Failed;
            }
            cx.notify();
        }
        if self.testing == Some(request) {
            self.testing = None;
            cx.notify();
        }
    }

    fn edited(&mut self) {
        if self.saving == Saving::Failed {
            self.saving = Saving::Idle;
        }
    }

    /// Whether there is anything to save.
    fn dirty(&self, composed: &NotificationSinkSettings) -> bool {
        self.saved.as_ref() != Some(composed) || self.secret_filled || self.consent
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.saving, Saving::Asked(_)) {
            return;
        }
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
        if serverchan && send_key_problem(&self.secret.read(cx).value()).is_some() {
            // Said under the field already.
            return;
        }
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
        let request = ui::send(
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
        self.saving = Saving::Asked(request);
        cx.notify();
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

    fn test(&mut self, cx: &mut Context<Self>) {
        let sink_id = self.draft.id.clone();
        let request = ui::send(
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
        self.testing = Some(request);
        cx.notify();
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
        let state = self.store.read(cx).state();
        watch_candidates_for(
            &state.rooms,
            &state.spaces,
            &self.draft.targets.watched,
            &self.watch_filter.read(cx).value(),
        )
    }

    fn change(
        &mut self,
        update: impl FnOnce(&mut NotificationSinkSettings),
        cx: &mut Context<Self>,
    ) {
        update(&mut self.draft);
        self.problem = None;
        self.edited();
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
        let preset = match &composed.config {
            NotificationSinkConfig::Smtp {
                preset: Some(id), ..
            } => presets.iter().find(|p| &p.id == id),
            _ => None,
        };
        let key_problem = serverchan
            .then(|| send_key_problem(&self.secret.read(cx).value()))
            .flatten();
        let dirty = self.dirty(&composed);
        let in_minutes = |hint: &str, secs: u64| {
            format!(
                "{} {}",
                t(hint),
                tf(
                    "settings.notificationDeliverySecondsAsMinutes",
                    &[("minutes", &minutes(secs))],
                )
            )
        };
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
                        .children(
                            [
                                "settings.notificationDeliveryServerChanStepLogin",
                                "settings.notificationDeliveryServerChanStepSendKey",
                                "settings.notificationDeliveryServerChanStepChannel",
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(ix, step)| {
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_start()
                                    .gap_2()
                                    .text_sm()
                                    .child(div().flex_none().child(format!("{}.", ix + 1)))
                                    .child(div().flex_1().min_w_0().child(t(step)))
                            }),
                        )
                        .child(
                            h_flex().child(
                                Button::new("sink-serverchan-open")
                                    .small()
                                    .outline()
                                    .label(t("settings.notificationDeliveryServerChanOpen"))
                                    .on_click(|_, _, cx| cx.open_url(SERVERCHAN_SETUP_URL)),
                            ),
                        )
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
                        .when(preset.is_some_and(|p| p.username_is_full_address), |this| {
                            this.child(crate::ui::muted(
                                t("settings.notificationDeliverySinkUsernameFullAddress"),
                                cx,
                            ))
                        })
                        .when_some(preset, |this, preset| {
                            this.child(crate::ui::muted(t(&preset.secret_hint), cx))
                        })
                    })
                    .child(ui::labelled(label.clone(), &self.secret, false))
                    .when_some(key_problem, |this, id| {
                        this.child(
                            crate::ui::problem(t(id), cx)
                                .id("sink-key-problem")
                                .test_support(),
                        )
                    })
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
                    )
                    .when(!smtp, |this| this.child(self.advanced(serverchan, cx))),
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
                        in_minutes(
                            "settings.notificationDeliveryDwellDescription",
                            composed.timing.dwell_secs,
                        ),
                        cx,
                    ))
                    .child(ui::labelled(
                        t("settings.notificationDeliveryInterval"),
                        &self.interval,
                        false,
                    ))
                    .child(crate::ui::muted(
                        in_minutes(
                            "settings.notificationDeliveryIntervalDescription",
                            composed.timing.min_interval_secs,
                        ),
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
                                        self.testing.is_some()
                                            || !sink_state
                                                .as_ref()
                                                .is_some_and(|s| s.secret_configured),
                                    )
                                    .label(t(if self.testing.is_some() {
                                        "settings.notificationDeliverySinkTestSending"
                                    } else {
                                        "settings.notificationDeliverySinkTest"
                                    }))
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
            .when(self.saving == Saving::Failed, |this| {
                this.child(
                    crate::ui::problem(t("settings.notificationDeliverySaveFailed"), cx)
                        .id("sink-save-failed")
                        .test_support(),
                )
            })
            .when(
                !is_new && dirty && self.problem.is_none() && self.saving == Saving::Idle,
                |this| {
                    this.child(crate::ui::muted(
                        t("settings.notificationDeliveryUnsaved"),
                        cx,
                    ))
                },
            )
            .child(self.footer(is_new, dirty, service, cx))
    }
}

impl SinkEditor {
    /// The sender of a Resend destination, and the service's address for tests
    /// against a stub. Folded until asked for.
    fn advanced(&self, serverchan: bool, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_2()
            .child(
                h_flex().child(
                    Button::new("sink-advanced")
                        .small()
                        .ghost()
                        .selected(self.advanced)
                        .label(t("settings.notificationDeliveryAdvanced"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.advanced = !this.advanced;
                            cx.notify();
                        })),
                ),
            )
            .when(self.advanced, |this| {
                this.when(!serverchan, |this| {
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
                    .child(crate::ui::muted(
                        t("settings.notificationDeliveryResendHint"),
                        cx,
                    ))
                })
                .child(
                    ui::labelled(
                        t("settings.notificationDeliverySinkEndpoint"),
                        &self.endpoint,
                        false,
                    )
                    .id("sink-endpoint")
                    .test_support(),
                )
                .child(crate::ui::muted(
                    t("settings.notificationDeliverySinkEndpointDefault"),
                    cx,
                ))
            })
    }

    fn footer(
        &self,
        is_new: bool,
        dirty: bool,
        service: SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let saving = matches!(self.saving, Saving::Asked(_));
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
                        .disabled(saving)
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
                    .disabled(saving || !dirty)
                    .label(t(if saving {
                        "settings.notificationDeliverySaving"
                    } else {
                        "settings.notificationDeliverySave"
                    }))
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

#[cfg(test)]
mod tests {
    // `gpui_kit` has a `test` of its own.
    use core::prelude::v1::test;
    use std::sync::Arc;

    use gpui_kit::{TestAppContext, VisualTestContext, component::Root};
    use koushi_gpui_bridge::{Bridge, BridgeMsg};

    use super::*;

    #[test]
    fn minutes_have_at_most_one_decimal() {
        assert_eq!(minutes(60), "1");
        assert_eq!(minutes(90), "1.5");
        assert_eq!(minutes(100), "1.7");
        assert_eq!(minutes(0), "0");
    }

    #[test]
    fn watched_rooms_and_spaces_match_either_width() {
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
        let space = |id: &str, name: &str| -> SpaceSummary {
            serde_json::from_value(serde_json::json!({
                "space_id": id,
                "display_name": name,
                "child_room_ids": [],
            }))
            .unwrap()
        };
        let rooms = [
            room("!full:example.invalid", "ＡＢＣ研究室"),
            room("!half:example.invalid", "ABC研究室"),
        ];
        let spaces = [
            space("!sfull:example.invalid", "ＡＢＣスペース"),
            space("!shalf:example.invalid", "ABCスペース"),
        ];
        let labels = |query: &str| -> Vec<String> {
            watch_candidates_for(&rooms, &spaces, &[], query)
                .into_iter()
                .map(|(_, label)| label)
                .collect()
        };
        assert_eq!(
            labels("abc"),
            ["ＡＢＣスペース", "ABCスペース", "ＡＢＣ研究室", "ABC研究室"]
        );
        assert_eq!(
            labels("ａｂｃ"),
            ["ＡＢＣスペース", "ABCスペース", "ＡＢＣ研究室", "ABC研究室"]
        );
    }

    #[test]
    fn a_wrong_send_key_is_named_before_it_is_sent() {
        assert_eq!(send_key_problem(""), None);
        assert_eq!(send_key_problem(" SCT000example "), None);
        assert_eq!(
            send_key_problem("sctp000example"),
            Some("settings.notificationDeliveryServerChanKeySctp")
        );
        assert_eq!(
            send_key_problem("example"),
            Some("settings.notificationDeliveryServerChanKeyMalformed")
        );
    }

    fn editor<'a>(
        cx: &'a mut TestAppContext,
        tag: &str,
        sink: NotificationSinkSettings,
        saved: bool,
    ) -> (
        Entity<SinkEditor>,
        futures::channel::mpsc::UnboundedSender<BridgeMsg>,
        &'a mut VisualTestContext,
    ) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-sink-{tag}-{}", std::process::id()));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        let (tx, extra) = futures::channel::mpsc::unbounded();
        let store = cx.new(|cx| Store::new(bridge, futures::stream::select(rx, extra), cx));
        let mut made = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let editor = cx.new(|cx| SinkEditor::new(store, sink, saved, window, cx));
            made = Some(editor.clone());
            Root::new(editor, window, cx)
        });
        (made.unwrap(), tx, cx)
    }

    fn type_into(
        cx: &mut VisualTestContext,
        input: impl Fn(&SinkEditor) -> Entity<InputState>,
        editor: &Entity<SinkEditor>,
        text: &'static str,
    ) {
        let input = editor.read_with(cx, |editor, _| input(editor));
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        });
        editor.update(cx, |editor, cx| {
            editor.secret_filled = !editor.secret.read(cx).value().is_empty();
        });
    }

    fn count_done(
        cx: &mut VisualTestContext,
        editor: &Entity<SinkEditor>,
    ) -> Arc<std::sync::atomic::AtomicUsize> {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        cx.update(|_, cx| {
            cx.subscribe(editor, move |_, _: &Done, _| {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })
            .detach()
        });
        count
    }

    /// Core refuses: nobody is signed in. What was typed stays, the secret
    /// does not.
    #[gpui::test]
    fn a_refused_save_keeps_the_editor_open(cx: &mut TestAppContext) {
        let sink = new_sink("sink-example".into(), Kind::Resend);
        let (editor, _tx, cx) = editor(cx, "refused", sink, false);
        let done = count_done(cx, &editor);
        type_into(cx, |e| e.to.clone(), &editor, "member@example.invalid");
        type_into(cx, |e| e.secret.clone(), &editor, "example-key");
        cx.update(|window, cx| editor.update(cx, |e, cx| e.save(window, cx)));
        assert!(editor.read_with(cx, |e, _| matches!(e.saving, Saving::Asked(_))));
        for _ in 0..200 {
            cx.run_until_parked();
            if editor.read_with(cx, |e, _| e.saving == Saving::Failed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        editor.read_with(cx, |e, cx| {
            assert!(e.saving == Saving::Failed);
            assert_eq!(e.to.read(cx).value(), "member@example.invalid");
            assert!(e.secret.read(cx).value().is_empty());
        });
        assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[gpui::test]
    fn a_stored_save_closes_the_editor(cx: &mut TestAppContext) {
        let sink = new_sink("sink-example".into(), Kind::Resend);
        let (editor, tx, cx) = editor(cx, "stored", sink, false);
        let done = count_done(cx, &editor);
        let request_id = RequestId {
            connection_id: koushi_gpui_bridge::protocol::RuntimeConnectionId(77),
            sequence: 9,
        };
        editor.update(cx, |e, _| e.saving = Saving::Asked(request_id));
        tx.unbounded_send(BridgeMsg::Event(CoreEvent::IntentLifecycle {
            request_id,
            outcome: IntentOutcome::Committed,
            published_generation: 1,
        }))
        .unwrap();
        cx.run_until_parked();
        assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn an_unchanged_destination_has_nothing_to_save(cx: &mut TestAppContext) {
        let mut sink = new_sink("sink-example".into(), Kind::Resend);
        sink.destination = "member@example.invalid".into();
        let (editor, _tx, cx) = editor(cx, "dirty", sink, true);
        editor.read_with(cx, |e, cx| assert!(!e.dirty(&e.composed(cx))));
        type_into(cx, |e| e.from.clone(), &editor, "koushi@example.invalid");
        editor.read_with(cx, |e, cx| {
            let sink = e.composed(cx);
            assert_eq!(sink.from_address, "koushi@example.invalid");
            assert!(e.dirty(&sink));
        });
    }

    #[test]
    fn the_summary_says_what_is_sent_and_when() {
        let mut sink = new_sink("sink-example".into(), Kind::Resend);
        sink.targets = NotificationDeliveryTargets {
            mentions: true,
            ..Default::default()
        };
        sink.targets.direct_messages = false;
        sink.targets.keywords = false;
        let text = chips(&sink);
        assert!(text.contains(t("settings.notificationDeliveryChipNamesOnly").as_ref()));
        assert_eq!(text.matches(" · ").count(), 2, "{text}");
    }
}
