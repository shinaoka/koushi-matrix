//! Draws one timeline item.

mod body;
mod media_view;
mod toolbar;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        text::{TextView, TextViewStyle},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    CoreCommand, ReactionGroup, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
    TimelineMessageKind, TimelineSendFailureReason, TimelineSendState,
};

use crate::{avatar, media::MediaCache, store::Store, timeline_view::TimelineView};

/// Messages from one sender this close together share a header.
const GROUP_WINDOW_MS: u64 = 5 * 60 * 1000;
const GUTTER: f32 = 36.;

/// What the reader asked for on a row; the pane that owns the view acts on it.
#[derive(Clone)]
pub enum RowEvent {
    Reply(TimelineItem),
    Edit(TimelineItem),
    OpenThread {
        root_event_id: String,
    },
    /// Show the event a reply quotes.
    Reveal {
        event_id: String,
    },
    /// Asked for an image to be opened; the row opens its own viewer, so this
    /// is only informational.
    OpenImage {
        event_id: String,
    },
}

pub struct RowProps {
    pub item: TimelineItem,
    pub previous: Option<TimelineItem>,
    pub in_thread: bool,
    pub highlighted: bool,
    pub unread_divider: bool,
    pub key: TimelineKey,
    pub view: Entity<TimelineView>,
    pub store: Entity<Store>,
    pub media: Entity<MediaCache>,
}

/// What a row's controls need to act on Core.
#[derive(Clone)]
pub(crate) struct Env {
    pub view: Entity<TimelineView>,
    pub store: Entity<Store>,
    pub media: Entity<MediaCache>,
    pub key: TimelineKey,
}

impl Env {
    pub fn room_id(&self) -> String {
        self.key.room_id().to_owned()
    }

    pub fn command(
        &self,
        action: &'static str,
        cx: &mut App,
        build: impl FnOnce(koushi_gpui_bridge::protocol::RequestId) -> TimelineCommand,
    ) {
        self.store.update(cx, |store, _| {
            let request = store.bridge().send(|id| CoreCommand::Timeline(build(id)));
            store.watch(request, action);
        });
    }

    pub fn toggle_reaction(&self, item: &TimelineItem, emoji: &str, cx: &mut App) {
        let TimelineItemId::Event { event_id } = &item.id else {
            return;
        };
        let (key, event_id, emoji) = (self.key.clone(), event_id.clone(), emoji.to_owned());
        let mine = item
            .reactions
            .iter()
            .find(|g| g.key == emoji && g.reacted_by_me)
            .and_then(|g| g.my_reaction_event_id.clone());
        self.command("react", cx, move |request_id| match mine {
            Some(reaction_event_id) => TimelineCommand::RedactReaction {
                request_id,
                key,
                event_id,
                reaction_key: emoji,
                reaction_event_id,
            },
            None => TimelineCommand::SendReaction {
                request_id,
                key,
                event_id,
                reaction_key: emoji,
            },
        });
    }
}

/// Per-row interaction state, kept while the row is drawn.
#[derive(Default)]
pub(crate) struct RowUi {
    pub hovered: bool,
    pub menu_open: bool,
    pub more_open: bool,
    pub spoilers: bool,
}

impl RowUi {
    pub fn popup_open(&self) -> bool {
        self.menu_open || self.more_open
    }
}

fn item_id(item: &TimelineItem) -> String {
    match &item.id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        TimelineItemId::Transaction { transaction_id } => transaction_id.clone(),
        TimelineItemId::Synthetic { synthetic_id } => synthetic_id.clone(),
    }
}

fn sender_name(item: &TimelineItem) -> String {
    item.sender_label
        .clone()
        .or_else(|| item.sender.clone())
        .unwrap_or_default()
}

/// Room and member changes: a notice no one wrote, which carries no actions.
fn is_state_notice(item: &TimelineItem) -> bool {
    item.message_kind == TimelineMessageKind::Notice
        && !item.is_redacted
        && item.body.as_deref().is_some_and(|b| !b.trim().is_empty())
        && item.media.is_none()
        && !item.can_react
        && !item.actions.can_reply
        && !matches!(item.id, TimelineItemId::Transaction { .. })
}

fn local_zoned(ms: u64) -> Option<jiff::ZonedDateTime> {
    jiff::Timestamp::from_millisecond(i64::try_from(ms).ok()?)
        .ok()
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
}

fn clock(ms: Option<u64>) -> String {
    ms.and_then(local_zoned)
        .map(|t| t.strftime("%H:%M").to_string())
        .unwrap_or_default()
}

fn day_label(ms: Option<u64>) -> String {
    let Some(day) = ms.and_then(local_zoned) else {
        return String::new();
    };
    let today = jiff::ZonedDateTime::now();
    let date = day.date();
    if date == today.date() {
        "Today".into()
    } else if today.date().yesterday().ok() == Some(date) {
        "Yesterday".into()
    } else if date.year() == today.date().year() {
        day.strftime("%A, %B %-d").to_string()
    } else {
        day.strftime("%B %-d, %Y").to_string()
    }
}

fn continues(previous: &TimelineItem, item: &TimelineItem) -> bool {
    !previous.is_hidden
        && !matches!(previous.id, TimelineItemId::Synthetic { .. })
        && !is_state_notice(previous)
        && previous.sender.is_some()
        && previous.sender == item.sender
        && match (previous.timestamp_ms, item.timestamp_ms) {
            (Some(a), Some(b)) => b.saturating_sub(a) <= GROUP_WINDOW_MS && b >= a,
            _ => false,
        }
}

fn divider(label: String, tint: Hsla, cx: &App) -> Div {
    let line = || div().flex_1().h(px(1.)).bg(tint.opacity(0.5));
    h_flex()
        .w_full()
        .px_4()
        .py_2()
        .gap_3()
        .items_center()
        .child(line())
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if tint == cx.theme().danger {
                    tint
                } else {
                    cx.theme().muted_foreground
                })
                .child(label),
        )
        .child(line())
}

pub fn render(props: RowProps, window: &mut Window, cx: &mut App) -> AnyElement {
    let item = &props.item;
    if item.is_hidden {
        return Empty.into_any_element();
    }
    let id = item_id(item);
    if let TimelineItemId::Synthetic { synthetic_id } = &item.id {
        return if synthetic_id.starts_with("date-divider") {
            divider(day_label(item.timestamp_ms), cx.theme().border, cx)
                .id(SharedString::from(id))
                .into_any_element()
        } else {
            Empty.into_any_element()
        };
    }
    let env = Env {
        key: props.key.clone(),
        view: props.view.clone(),
        store: props.store.clone(),
        media: props.media.clone(),
    };
    let unread = props.unread_divider.then(|| {
        divider("New messages".into(), cx.theme().danger, cx)
            .id(SharedString::from(format!("{id}:unread")))
    });
    let row = if is_state_notice(item) {
        notice_row(item, &id, props.highlighted, cx)
    } else {
        message_row(&props, &env, &id, unread.is_some(), window, cx)
    };
    match unread {
        Some(unread) => v_flex()
            .w_full()
            .child(unread)
            .child(row)
            .into_any_element(),
        None => row,
    }
}

fn notice_row(item: &TimelineItem, id: &str, highlighted: bool, cx: &App) -> AnyElement {
    let body = item.body.clone().unwrap_or_default();
    // Notices Core localises name no one; membership ones already do.
    let text = match &item.notice_i18n {
        Some(_) => format!("{} {body}", sender_name(item)),
        None => body,
    };
    div()
        .id(SharedString::from(id.to_owned()))
        .w_full()
        .px_6()
        .py(px(2.))
        .flex()
        .justify_center()
        .text_xs()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .when(highlighted, |this| {
            this.bg(cx
                .theme()
                .info
                .opacity(if cx.theme().is_dark() { 0.22 } else { 0.13 }))
        })
        .child(text.trim().to_owned())
        .into_any_element()
}

fn quote_view(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (name, preview, target) = match (&item.reply_quote, &item.in_reply_to_event_id) {
        (Some(quote), _) => (
            quote
                .sender_label
                .clone()
                .or_else(|| quote.sender.clone())
                .unwrap_or_default(),
            quote
                .body_preview
                .clone()
                .unwrap_or_else(|| "Message unavailable".into()),
            quote.can_open.then(|| quote.event_id.clone()),
        ),
        (None, Some(event_id)) => (
            String::new(),
            "Replying to a message".into(),
            Some(event_id.clone()),
        ),
        _ => return None,
    };
    let view = env.view.clone();
    Some(
        h_flex()
            .id(SharedString::from(format!("{id}:quote")))
            .test_support()
            .role(Role::Button)
            .aria_label("Show the quoted message")
            .max_w(px(560.))
            .mb_1()
            .gap_2()
            .items_stretch()
            .when_some(target.clone(), |this, _| this.cursor_pointer())
            .child(div().w(px(3.)).flex_none().rounded_full().bg(theme.border))
            .child(
                v_flex()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .when(!name.is_empty(), |this| {
                        this.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(name),
                        )
                    })
                    .child(div().line_clamp(2).child(preview)),
            )
            .when_some(target, |this, event_id| {
                this.on_click(move |_, _, cx| {
                    let event_id = event_id.clone();
                    view.update(cx, |_, cx| cx.emit(RowEvent::Reveal { event_id }));
                })
            })
            .into_any_element(),
    )
}

fn reactions_view(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    if item.reactions.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let chip = |group: &ReactionGroup| {
        let names: Vec<String> = group
            .sender_preview
            .iter()
            .map(|s| s.display_label.clone().unwrap_or_else(|| s.user_id.clone()))
            .collect();
        let more = (group.count as usize).saturating_sub(names.len());
        let mut tip = names.join(", ");
        if more > 0 {
            tip.push_str(&format!(" and {more} more"));
        }
        let (env, item, emoji) = (env.clone(), item.clone(), group.key.clone());
        let mut button = Button::new(SharedString::from(format!("{id}:chip:{}", group.key)))
            .xsmall()
            .outline()
            .selected(group.reacted_by_me)
            .label(format!("{} {}", group.key, group.count))
            .on_click(move |_, _, cx| env.toggle_reaction(&item, &emoji, cx));
        if group.reacted_by_me {
            button = button
                .border_color(theme.primary)
                .bg(theme.primary.opacity(0.18));
        }
        if !tip.is_empty() {
            button = button.tooltip(tip);
        }
        button
    };
    Some(
        h_flex()
            .flex_wrap()
            .gap_1()
            .mt_1()
            .children(item.reactions.iter().map(chip))
            .into_any_element(),
    )
}

fn thread_chip(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let summary = item.thread_summary.as_ref()?;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let theme = cx.theme();
    let replies = match summary.reply_count {
        // An anchored timeline knows the thread but not its size.
        0 => "Thread".to_owned(),
        1 => "1 reply".to_owned(),
        count => format!("{count} replies"),
    };
    let latest = match (&summary.latest_sender_label, &summary.latest_body_preview) {
        (Some(name), Some(text)) => Some(format!("{name}: {text}")),
        (None, Some(text)) => Some(text.clone()),
        _ => None,
    };
    let (view, root) = (env.view.clone(), event_id.clone());
    Some(
        h_flex()
            .id(SharedString::from(format!("{id}:thread")))
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(format!("Open thread, {replies}")))
            .mt_1()
            .max_w(px(480.))
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|s| s.bg(theme.muted))
            .child(
                Icon::new(IconName::GalleryVerticalEnd)
                    .small()
                    .text_color(theme.primary),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.primary)
                    .child(replies),
            )
            .when(summary.unread_count > 0, |this| {
                this.child(div().size_2().flex_none().rounded_full().bg(theme.primary))
            })
            .when_some(latest, |this, text| {
                this.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(text),
                )
            })
            .on_click(move |_, _, cx| {
                let root_event_id = root.clone();
                view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
            })
            .into_any_element(),
    )
}

fn text_view(id: &str, html: String, ui: &Entity<RowUi>, cx: &App) -> TextView {
    let _ = ui;
    let theme = cx.theme();
    let mut code = StyleRefinement::default();
    code.overflow.x = Some(Overflow::Scroll);
    code.overflow.y = Some(Overflow::Scroll);
    code.max_size.height = Some(px(320.).into());
    code.max_size.width = Some(relative(1.).into());
    let _ = theme;
    TextView::html(SharedString::from(format!("{id}:text")), html)
        .selectable(true)
        .style(TextViewStyle::default().code_block(code))
        .on_link_click(|url, _, _, cx| {
            if body::is_openable(url) {
                cx.open_url(url);
            }
        })
}

fn body_view(
    item: &TimelineItem,
    id: &str,
    ui: &Entity<RowUi>,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let theme = cx.theme().clone();
    let muted = |text: &'static str| {
        div()
            .italic()
            .text_color(theme.muted_foreground)
            .child(text)
            .into_any_element()
    };
    if item.is_redacted {
        return Some(muted("Message deleted"));
    }
    if item.unable_to_decrypt.is_some() {
        return Some(muted("Unable to decrypt this message"));
    }
    let reveal = ui.read(cx).spoilers;
    let has_spoiler = !item.spoiler_spans.is_empty()
        || item
            .formatted
            .as_ref()
            .is_some_and(|f| f.html.contains("data-mx-spoiler"));
    let edited = if item.is_edited {
        " <em>(edited)</em>"
    } else {
        ""
    };
    let name = escape_name(item);
    let emote = item.message_kind == TimelineMessageKind::Emote;
    let prefix = if emote {
        format!("<em>* {name}</em>&nbsp;")
    } else {
        String::new()
    };
    let caption = match (&item.media, &item.formatted, &item.body) {
        (Some(media), None, Some(body)) if *body == media.filename => None,
        (Some(_), None, None) => None,
        _ => Some(()),
    };
    let text = caption.and_then(|_| {
        if let Some(formatted) = &item.formatted {
            Some(format!(
                "{prefix}{}{edited}",
                body::sanitize_html(&formatted.html, reveal)
            ))
        } else {
            item.body.as_ref().map(|text| {
                format!(
                    "{prefix}{}{edited}",
                    body::plain_html(text, &item.link_ranges, &item.spoiler_spans, reveal)
                )
            })
        }
    });
    let big = item.media.is_none()
        && item.formatted.is_none()
        && !emote
        && item.body.as_deref().is_some_and(body::is_emoji_only);
    if text.is_none() && item.media.is_none() && item.poll.is_none() {
        return Some(muted("Message deleted"));
    }
    let mut column = v_flex().min_w_0().gap_1();
    if let Some(media) = &item.media {
        column = column.child(media_view::render(item, media, id, env, window, cx));
    }
    if let Some(html) = text {
        let view = text_view(id, html, ui, cx);
        let view = if big {
            div().text_size(px(32.)).line_height(px(40.)).child(view)
        } else if item.message_kind == TimelineMessageKind::Notice {
            div().child(view.text_color(theme.muted_foreground))
        } else {
            div().child(view)
        };
        column = column.child(view.min_w_0());
    }
    if has_spoiler {
        let ui = ui.clone();
        column = column.child(
            Button::new(SharedString::from(format!("{id}:spoiler")))
                .xsmall()
                .ghost()
                .label(if reveal {
                    "Hide spoiler"
                } else {
                    "Reveal spoiler"
                })
                .on_click(move |_, _, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.spoilers = !ui.spoilers;
                        cx.notify();
                    })
                }),
        );
    }
    Some(column.into_any_element())
}

fn escape_name(item: &TimelineItem) -> String {
    body::escape(&sender_name(item))
}

fn send_failure(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let TimelineSendState::NotSent { reason } = item.send_state.as_ref()? else {
        return None;
    };
    let TimelineItemId::Transaction { transaction_id } = &item.id else {
        return None;
    };
    let recoverable = *reason == TimelineSendFailureReason::Recoverable;
    let (retry_env, cancel_env) = (env.clone(), env.clone());
    let (retry_txn, cancel_txn) = (transaction_id.clone(), transaction_id.clone());
    Some(
        h_flex()
            .mt_1()
            .gap_2()
            .items_center()
            .text_xs()
            .text_color(cx.theme().danger)
            .child("Not sent")
            .when(recoverable, |this| {
                this.child(
                    Button::new(SharedString::from(format!("{id}:retry")))
                        .xsmall()
                        .outline()
                        .label("Retry")
                        .on_click(move |_, _, cx| {
                            let key = retry_env.key.clone();
                            let transaction_id = retry_txn.clone();
                            retry_env.command("retry sending", cx, move |request_id| {
                                TimelineCommand::RetrySend {
                                    request_id,
                                    key,
                                    transaction_id,
                                }
                            });
                        }),
                )
            })
            .child(
                Button::new(SharedString::from(format!("{id}:cancel")))
                    .xsmall()
                    .outline()
                    .label("Cancel")
                    .on_click(move |_, _, cx| {
                        let key = cancel_env.key.clone();
                        let transaction_id = cancel_txn.clone();
                        cancel_env.command("cancel sending", cx, move |request_id| {
                            TimelineCommand::CancelSend {
                                request_id,
                                key,
                                transaction_id,
                            }
                        });
                    }),
            )
            .into_any_element(),
    )
}

fn message_row(
    props: &RowProps,
    env: &Env,
    id: &str,
    after_unread: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let item = &props.item;
    let grouped = !after_unread
        && props
            .previous
            .as_ref()
            .is_some_and(|previous| continues(previous, item));
    let ui = window.use_keyed_state(SharedString::from(format!("{id}:ui")), cx, |_, _| {
        RowUi::default()
    });
    let (hovered, popup_open) = {
        let ui = ui.read(cx);
        (ui.hovered, ui.popup_open())
    };
    let theme = cx.theme().clone();
    let name = sender_name(item);
    let not_sent = matches!(item.send_state, Some(TimelineSendState::NotSent { .. }));
    let sending = matches!(
        item.send_state,
        Some(TimelineSendState::Sending | TimelineSendState::Cancelled)
    );

    let gutter = if grouped {
        div()
            .w(px(GUTTER))
            .flex_none()
            .h(px(20.))
            .flex()
            .items_center()
            .justify_end()
            .text_size(px(10.))
            .text_color(theme.muted_foreground)
            .when(hovered, |this| this.child(clock(item.timestamp_ms)))
    } else {
        let picture = item.sender_avatar.clone().or_else(|| {
            let state = env.store.read(cx).state();
            item.sender
                .as_deref()
                .and_then(|id| avatar::user_avatar(state, id))
        });
        div().w(px(GUTTER)).flex_none().child(avatar::avatar(
            &env.store,
            picture.as_ref(),
            &name,
            GUTTER,
            cx,
        ))
    };

    let mut column = v_flex().flex_1().min_w_0().text_sm();
    if !grouped {
        column = column.child(
            h_flex()
                .gap_2()
                .items_baseline()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(clock(item.timestamp_ms)),
                ),
        );
    }
    column = column
        .children(quote_view(item, id, env, cx))
        .children(body_view(item, id, &ui, env, window, cx).map(|body| {
            div()
                .when(not_sent, |this| this.text_color(theme.danger))
                .child(body)
        }))
        .children(send_failure(item, id, env, cx))
        .children(reactions_view(item, id, env, cx))
        .children(if props.in_thread {
            None
        } else {
            thread_chip(item, id, env, cx)
        });

    let show_toolbar = (hovered || popup_open) && matches!(item.id, TimelineItemId::Event { .. });
    let hover_ui = ui.clone();
    div()
        .id(SharedString::from(id.to_owned()))
        .relative()
        .w_full()
        .min_h(px(28.))
        .px_4()
        .when(grouped, |this| this.py(px(2.)))
        .when(!grouped, |this| this.pt_2().pb(px(2.)))
        .when(sending, |this| this.opacity(0.55))
        .when(hovered || popup_open, |this| {
            this.bg(theme.muted.opacity(0.45))
        })
        .when(props.highlighted, |this| {
            this.bg(theme
                .info
                .opacity(if theme.is_dark() { 0.22 } else { 0.13 }))
        })
        .on_hover(move |hovered, _, cx| {
            hover_ui.update(cx, |ui, cx| {
                if ui.hovered != *hovered {
                    ui.hovered = *hovered;
                    cx.notify();
                }
            })
        })
        .child(h_flex().items_start().gap_3().child(gutter).child(column))
        .when(show_toolbar, |this| {
            this.child(toolbar::render(item, id, props.in_thread, &ui, env, cx))
        })
        .into_any_element()
}
