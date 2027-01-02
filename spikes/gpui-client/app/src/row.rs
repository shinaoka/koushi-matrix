//! Draws one timeline item.

pub mod actions;
pub use actions::{SourceDialog, megolm_rotation_reason_id};
mod advisory;
pub(crate) mod bars;
mod controls;
pub(crate) mod file_text;
pub(crate) mod header;
pub(crate) mod link_preview;
pub(crate) mod links;
mod media_view;
mod metrics;
mod playback;
mod poll;
mod quote;
mod readers;
mod recovery;
mod remote_gif;
mod status;
pub(crate) mod text;
pub(crate) mod toolbar;

pub(crate) use koushi_gpui_timeline::body;

#[allow(unused_imports)] // for the composer's preview and the document viewer
pub(crate) use text::message_text;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    CoreCommand, ReactionGroup, RoomKeyRequestStage, RoomKeyRequestStateDto,
    RoomKeyRequestWithheldCode, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
    TimelineMessageKind, TimelineSendFailureReason, TimelineSendState,
    TimelineUnableToDecryptReason,
};
use koushi_gpui_bridge::state::MediaTransferProgress;

use crate::{
    avatar,
    i18n::{t, tf},
    media::MediaCache,
    store::Store,
    timeline_view::TimelineView,
};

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
    /// Open a Markdown attachment as a document.
    OpenDocument {
        room_id: String,
        event_id: String,
        filename: String,
        thread_root_event_id: Option<String>,
    },
    /// Compare a Markdown attachment with its previous version.
    OpenDocumentDiff {
        room_id: String,
        filename: String,
        previous_event_id: String,
        previous_version: u32,
        current_event_id: String,
        current_version: u32,
    },
}

pub struct RowProps {
    pub item: TimelineItem,
    pub continues_group: bool,
    pub in_thread: bool,
    /// The root of the thread this row replies in, when the list holds it.
    pub root: Option<TimelineItem>,
    pub highlighted: bool,
    pub unread_divider: bool,
    /// Show the "Read up to here" separator below this row.
    pub read_marker: bool,
    /// The notice group this row belongs to is opened.
    pub group_open: bool,
    pub key: TimelineKey,
    pub view: Entity<TimelineView>,
    pub store: Entity<Store>,
    pub media: Entity<MediaCache>,
    /// The row is inside the viewport, not only drawn for the list's overscan:
    /// only then does it ask Core for pictures.
    pub on_screen: bool,
    /// The file a reply quotes, when that message is loaded.
    pub quoted_file: Option<QuotedFile>,
    /// How far this pending media message has been uploaded.
    pub upload: Option<MediaTransferProgress>,
}

/// What the viewer shows about a quoted picture that the quote does not carry.
#[derive(Clone)]
pub struct QuotedFile {
    pub filename: String,
    pub size: Option<u64>,
    pub encrypted: bool,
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
        let Some(toggle) = reaction_toggle(&item.reactions, &emoji) else {
            return;
        };
        #[cfg(feature = "local-qa")]
        {
            let removing = matches!(toggle, ReactionToggle::Remove(_));
            let (event_id, emoji) = (event_id.clone(), emoji.clone());
            self.store.update(cx, |store, _| {
                store.record_command(crate::store::DispatchedCommand::Reaction {
                    event_id,
                    key: emoji,
                    removing,
                });
            });
        }
        self.command("react", cx, move |request_id| match toggle {
            ReactionToggle::Remove(reaction_event_id) => TimelineCommand::RedactReaction {
                request_id,
                key,
                event_id,
                reaction_key: emoji,
                reaction_event_id,
            },
            ReactionToggle::Add => TimelineCommand::SendReaction {
                request_id,
                key,
                event_id,
                reaction_key: emoji,
            },
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReactionToggle {
    Add,
    Remove(String),
}

/// What a click on `emoji` does. `reacted_by_me` is known before the id of my
/// own reaction event; until it arrives there is nothing to remove, and
/// sending again would add a second reaction, so nothing is sent.
pub(crate) fn reaction_toggle(reactions: &[ReactionGroup], emoji: &str) -> Option<ReactionToggle> {
    match reactions.iter().find(|g| g.key == emoji && g.reacted_by_me) {
        None => Some(ReactionToggle::Add),
        Some(group) => group
            .my_reaction_event_id
            .clone()
            .map(ReactionToggle::Remove),
    }
}

#[cfg(test)]
mod reaction_tests {
    use super::*;

    fn group(key: &str, mine: bool, id: Option<&str>) -> ReactionGroup {
        serde_json::from_value(serde_json::json!({
            "key": key, "count": 1, "reacted_by_me": mine,
            "my_reaction_event_id": id, "sender_preview": [],
        }))
        .unwrap()
    }

    #[core::prelude::v1::test]
    fn adds_removes_and_waits_for_the_id() {
        let groups = [
            group("👍", true, Some("$r")),
            group("🎉", true, None),
            group("❤️", false, None),
        ];
        assert_eq!(
            reaction_toggle(&groups, "👍"),
            Some(ReactionToggle::Remove("$r".into()))
        );
        // Mine, but the id has not arrived: no second reaction.
        assert_eq!(reaction_toggle(&groups, "🎉"), None);
        assert_eq!(reaction_toggle(&groups, "❤️"), Some(ReactionToggle::Add));
        assert_eq!(reaction_toggle(&groups, "🚀"), Some(ReactionToggle::Add));
    }
}

/// Per-row interaction state, kept while the row is drawn.
#[derive(Default)]
pub(crate) struct RowUi {
    pub hovered: bool,
    pub toolbar_hovered: bool,
    pub menu_open: bool,
    pub more_open: bool,
    pub media_hovered: bool,
    pub media_details_hovered: bool,
    pub media_details_open: bool,
    pub media_focus: Option<FocusHandle>,
    spoilers: std::collections::HashSet<usize>,
    spoiler_scope: u64,
}

impl RowUi {
    pub fn hovered(&self) -> bool {
        self.hovered || self.toolbar_hovered
    }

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

/// A notice line: a room or member change, or a bot's `m.notice`. The shipped
/// timeline draws both as one muted line in the text column, not as a message.
fn is_notice_row(item: &TimelineItem) -> bool {
    item.message_kind == TimelineMessageKind::Notice
        && !item.is_redacted
        // Core words it as a notice, but it is a message with things to do.
        && item.unable_to_decrypt.is_none()
        && item.media.is_none()
        && item.poll.is_none()
        && (item.notice_i18n.is_some()
            || item.formatted.is_some()
            || item.body.as_deref().is_some_and(|b| !b.trim().is_empty()))
        && !matches!(item.id, TimelineItemId::Transaction { .. })
}

/// A run of notices Core folds into one line: its key, size and the row's place.
pub struct NoticeGroup<'a> {
    pub id: &'a str,
    pub count: u32,
    pub position: u32,
}

pub fn notice_group(item: &TimelineItem) -> Option<NoticeGroup<'_>> {
    let meta = item.display_metadata.as_ref()?;
    let id = meta.group_id.as_deref()?;
    (meta.group_count > 1).then_some(NoticeGroup {
        id,
        count: meta.group_count,
        position: meta.group_position,
    })
}

/// A row of a closed group other than its head: it keeps its list slot but has
/// no height.
pub fn is_folded(item: &TimelineItem, group_open: bool) -> bool {
    !group_open && notice_group(item).is_some_and(|g| g.position > 0)
}

/// Compact density joins consecutive messages of one sender under a single
/// header; the other densities give every message its own. A notice, a thread
/// reply and a row after the unread marker start a new group.
pub fn continues(previous: &TimelineItem, item: &TimelineItem) -> bool {
    !previous.is_hidden
        && !matches!(previous.id, TimelineItemId::Synthetic { .. })
        && !is_notice_row(previous)
        && !is_notice_row(item)
        && previous.thread_root.is_none()
        && item.thread_root.is_none()
        && previous.sender.is_some()
        && previous.sender == item.sender
}

/// `.read-marker`: a rule, a small bold label and a rule, edge to edge.
fn divider(label: String, cx: &App) -> Div {
    let line = || div().flex_1().h(px(1.)).bg(cx.theme().border);
    h_flex()
        .w_full()
        .my(px(4.))
        .min_h(px(18.))
        .gap(px(8.))
        .items_center()
        .child(line())
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().muted_foreground)
                .child(label.clone())
                .test_text(label),
        )
        .child(line())
}

pub fn render(props: RowProps, window: &mut Window, cx: &mut App) -> AnyElement {
    let item = &props.item;
    let id = item_id(item);
    if let TimelineItemId::Synthetic { synthetic_id } = &item.id {
        return if synthetic_id.starts_with("date-divider") {
            divider(
                item.timestamp_ms
                    .map(crate::format::divider_day)
                    .unwrap_or_default(),
                cx,
            )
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
        divider(t("timeline.unreadMarker").to_string(), cx)
            .id(SharedString::from(format!("{id}:unread")))
    });
    let read_marker = props.read_marker.then(|| {
        let label = t("timeline.readMarker");
        divider(label.to_string(), cx)
            .id(SharedString::from(format!("{id}:read-marker")))
            .debug_selector(|| "read-marker".to_owned())
            .test_support()
            .aria_label(label)
    });
    let row = if is_notice_row(item) {
        notice_row(
            item,
            &id,
            props.highlighted,
            props.group_open,
            &env,
            window,
            cx,
        )
    } else {
        message_row(&props, &env, &id, unread.is_some(), window, cx)
    };
    #[cfg(feature = "official-driver")]
    let row = {
        let label = if item.unable_to_decrypt.is_some() {
            "unable-to-decrypt".to_owned()
        } else {
            item.body.clone().unwrap_or_default()
        };
        div()
            .id(SharedString::from(format!("{id}:test-row")))
            .test_support()
            .aria_label(SharedString::from(label))
            .child(row)
            .into_any_element()
    };
    if unread.is_some() || read_marker.is_some() {
        v_flex()
            .w_full()
            .children(unread)
            .child(row)
            .children(read_marker)
            .into_any_element()
    } else {
        row
    }
}

/// The notice as the sender's name and a sentence in the active language: an
/// actor's sentence starts with the sender, so the bold name is not repeated.
fn notice_parts(item: &TimelineItem) -> Option<(String, String)> {
    let notice = item.notice_i18n.as_ref()?;
    let id = serde_json::to_value(notice.key).ok()?.as_str()?.to_owned();
    let sender = sender_name(item);
    let value = notice.value.clone().unwrap_or_default();
    let old_name = notice.old_name.clone().unwrap_or_default();
    let new_name = notice.new_name.clone().unwrap_or_default();
    let subject_is_value = notice.key.subject_is_value();
    if subject_is_value || crate::i18n::starts_with_sender(&id) {
        let subject = if subject_is_value {
            value.clone()
        } else {
            sender.clone()
        };
        let sentence = crate::i18n::tf(
            &id,
            &[
                (
                    "sender",
                    if subject_is_value {
                        sender.as_str()
                    } else {
                        ""
                    },
                ),
                ("value", if subject_is_value { "" } else { value.as_str() }),
                ("oldName", &old_name),
                ("newName", &new_name),
            ],
        )
        .to_string();
        Some((subject, sentence))
    } else {
        let sentence = crate::i18n::tf(
            &id,
            &[
                ("sender", &sender),
                ("value", &value),
                ("oldName", &old_name),
                ("newName", &new_name),
            ],
        )
        .to_string();
        Some((sender, format!(" {sentence}")))
    }
}

fn notice_row(
    item: &TimelineItem,
    id: &str,
    highlighted: bool,
    group_open: bool,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let m = metrics::Metrics::current(&env.store, cx);
    let ui = window.use_keyed_state(SharedString::from(format!("{id}:ui")), cx, |_, _| {
        RowUi::default()
    });
    let (hovered, popup_open) = {
        let ui = ui.read(cx);
        (ui.hovered(), ui.popup_open())
    };
    let controls = ((hovered || popup_open) && matches!(item.id, TimelineItemId::Event { .. }))
        .then(|| {
            toolbar::render(
                item,
                id,
                false,
                toolbar::Placement::InlineNotice,
                &ui,
                env,
                cx,
            )
        });
    let hover_ui = ui.clone();
    let (name, rest) = notice_parts(item).unwrap_or_else(|| {
        // A bot's notice keeps what it wrote.
        let name = sender_name(item);
        let body = item.body.clone().unwrap_or_default();
        // Core's sentence may already start with the name it belongs to.
        let rest = body.strip_prefix(&name).map(str::to_owned).unwrap_or(body);
        (name, format!(" {rest}"))
    });
    let rest = rest.trim_start().to_owned();
    let group = notice_group(item);
    // An opened group tells each event's own time.
    let time = group
        .as_ref()
        .filter(|_| group_open)
        .and(item.timestamp_ms)
        .map(|ms| crate::format::message_time(ms, false));
    let toggle = group.filter(|g| g.position == 0).map(|g| {
        let (view, group_id) = (env.view.clone(), g.id.to_owned());
        let label = tf(
            "timeline.noticeGroupToggle",
            &[("count", &g.count.to_string())],
        );
        div()
            .id(SharedString::from(format!("{id}:group")))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .flex_none()
            .px(px(4.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(theme.muted_foreground)
            .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
            .child(format!("· {}", g.count))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                let group_id = group_id.clone();
                view.update(cx, |view, cx| view.toggle_notice_group(&group_id, cx));
            })
    });
    let replacement = item
        .notice_i18n
        .as_ref()
        .and_then(|notice| notice.replacement_room_id.as_deref())
        .map(str::trim)
        .filter(|room_id| !room_id.is_empty())
        .map(|room_id| {
            let (store, room_id) = (env.store.clone(), room_id.to_owned());
            let label = t("timeline.openReplacementRoom");
            div()
                .id(SharedString::from(format!("{id}:replacement-room")))
                .debug_selector(|| "open-replacement-room".to_owned())
                .test_support()
                .role(Role::Link)
                .aria_label(label.clone())
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.primary)
                .hover(|s| s.underline())
                .child(label.clone())
                .test_text(label)
                .on_click(move |_, _, cx| {
                    links::open_room(room_id.clone(), Vec::new(), &store, cx);
                })
        });
    h_flex()
        .id(SharedString::from(id.to_owned()))
        .w_full()
        .px(px(20.))
        .py(px(m.notice_pad_y))
        .pl(px(20. + m.column() + 12.))
        .gap(px(4.))
        .flex_wrap()
        .items_baseline()
        .text_size(px(12.))
        .line_height(px(17.4))
        .text_color(theme.muted_foreground)
        .when(highlighted, |this| this.bg(theme.primary.opacity(0.18)))
        .on_hover(move |hovered, _, cx| {
            hover_ui.update(cx, |ui, cx| {
                if ui.hovered != *hovered {
                    ui.hovered = *hovered;
                    cx.notify();
                }
            })
        })
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name.clone())
                .test_text(name),
        )
        .children(time)
        .child(div().min_w_0().child(rest.clone()).test_text(rest))
        .children(replacement)
        .children(toggle)
        .children(controls)
        .into_any_element()
}

fn body_view(
    item: &TimelineItem,
    id: &str,
    upload: Option<MediaTransferProgress>,
    ui: &Entity<RowUi>,
    m: &metrics::Metrics,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let theme = cx.theme().clone();
    let muted = |text: SharedString| {
        div()
            .italic()
            .text_color(theme.muted_foreground)
            .child(text)
            .into_any_element()
    };
    if item.is_redacted {
        return Some(muted(t("timeline.redactedMessage")));
    }
    if item.unable_to_decrypt.is_some() {
        return Some(undecryptable(item, id, env, cx));
    }
    let scope = {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let mut hash = DefaultHasher::new();
        id.hash(&mut hash);
        item.body.hash(&mut hash);
        item.formatted.as_ref().map(|f| &f.html).hash(&mut hash);
        for span in &item.spoiler_spans {
            (span.start_utf16, span.end_utf16).hash(&mut hash);
        }
        hash.finish()
    };
    if ui.read(cx).spoiler_scope != scope {
        ui.update(cx, |ui, _| {
            ui.spoilers.clear();
            ui.spoiler_scope = scope;
        });
    }
    let revealed = &ui.read(cx).spoilers;
    let mut spoiler_controls = Vec::new();
    let name = escape_name(item);
    let emote = item.message_kind == TimelineMessageKind::Emote;
    let prefix = if emote {
        format!("<em>* {name}</em>&nbsp;")
    } else {
        String::new()
    };
    let caption = match (&item.media, &item.formatted, &item.body) {
        // A poll's body is the plain-text fallback of what is drawn.
        _ if item.poll.is_some() => None,
        (Some(media), None, Some(body)) if *body == media.filename => None,
        (Some(_), None, None) => None,
        _ => Some(()),
    };
    let text = caption.and_then(|_| {
        if let Some(formatted) = &item.formatted {
            let html = body::formatted_html(&formatted.html, revealed, &mut spoiler_controls);
            let html = body::mark_unformatted_tex(html, item.body.as_deref());
            Some(format!("{prefix}{html}"))
        } else {
            item.body.as_ref().map(|text| {
                format!(
                    "{prefix}{}",
                    body::plain_html(
                        text,
                        &item.link_ranges,
                        &item.spoiler_spans,
                        revealed,
                        &mut spoiler_controls
                    )
                )
            })
        }
    });
    let big = item.media.is_none()
        && item.formatted.is_none()
        && !emote
        && item.body.as_deref().is_some_and(body::is_emoji_only);
    if text.is_none() && item.media.is_none() && item.poll.is_none() {
        return Some(muted(t("timeline.redactedMessage")));
    }
    let mut column = v_flex().min_w_0().gap_1();
    if let Some(media) = &item.media {
        column = column.child(media_view::render(item, media, id, ui, env, window, cx));
        column = column.children(upload.and_then(|progress| upload_line(progress, id, cx)));
    }
    if let Some(poll) = &item.poll {
        column = column.child(poll::render(item, poll, id, env, cx));
    }
    if let Some(html) = text {
        let mut view = text::typeset(id, html, item.formatted.is_some(), m.body, &env.store, cx);
        // The view sets its own colour, so a failed message needs it here.
        if matches!(item.send_state, Some(TimelineSendState::NotSent { .. })) {
            view = view.text_color(theme.danger);
        }
        let view = if big {
            div().text_size(px(32.)).line_height(px(40.)).child(view)
        } else if item.message_kind == TimelineMessageKind::Notice {
            div().child(view.text_color(theme.muted_foreground))
        } else {
            div().child(view)
        };
        column = column.child(view.min_w_0());
    }
    if !spoiler_controls.is_empty() {
        let numbered = spoiler_controls.len() > 1;
        let mut toggles = h_flex().flex_wrap().gap_1();
        for (ordinal, (index, open)) in spoiler_controls.into_iter().enumerate() {
            let ui = ui.clone();
            let base = if open {
                t("accessToken.hide")
            } else {
                t("timeline.revealSpoiler")
            };
            let label = if numbered {
                SharedString::from(format!("{base} ({})", ordinal + 1))
            } else {
                base
            };
            toggles = toggles.child(
                Button::new(SharedString::from(format!("{id}:spoiler:{index}")))
                    .debug_selector(move || {
                        format!("spoiler-{index}-{}", if open { "open" } else { "closed" })
                    })
                    .xsmall()
                    .ghost()
                    .label(label)
                    .on_click(move |_, _, cx| {
                        ui.update(cx, |ui, cx| {
                            if ui.spoiler_scope != scope {
                                return;
                            }
                            if open {
                                ui.spoilers.remove(&index);
                            } else {
                                ui.spoilers.insert(index);
                            }
                            cx.notify();
                        })
                    }),
            );
        }
        column = column.child(toggles);
    }
    Some(column.into_any_element())
}

/// Whole percent of an upload; `None` until the size is known.
fn upload_percent(progress: MediaTransferProgress) -> Option<u32> {
    (progress.total > 0).then(|| {
        (progress.current.min(progress.total) as f64 * 100. / progress.total as f64).round() as u32
    })
}

/// How far a pending attachment has been uploaded: a percentage and a thin bar.
fn upload_line(progress: MediaTransferProgress, id: &str, cx: &App) -> Option<AnyElement> {
    let percent = upload_percent(progress)?;
    let theme = cx.theme();
    Some(
        v_flex()
            .id(SharedString::from(format!("{id}:upload")))
            .debug_selector(|| "upload-progress".to_owned())
            .test_support()
            .role(Role::ProgressIndicator)
            .aria_label(tf(
                "timeline.mediaUploadProgress",
                &[("percent", &percent.to_string())],
            ))
            .w(px(240.))
            .max_w_full()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(tf(
                        "timeline.mediaUploadProgress",
                        &[("percent", &percent.to_string())],
                    )),
            )
            .child(
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(theme.muted)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(percent as f32 / 100.))
                            .bg(theme.primary),
                    ),
            )
            .into_any_element(),
    )
}

/// A message that could not be decrypted: why, where the key hunt stands, and
/// the request Core allows.
fn undecryptable(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let can_request = item
        .unable_to_decrypt
        .as_ref()
        .is_some_and(|u| u.can_request_keys);
    let status = item.request_state.as_ref().map(|state| {
        let stuck = matches!(
            state.stage,
            RoomKeyRequestStage::Withheld | RoomKeyRequestStage::StillWaiting
        );
        (t(request_status_id(state)), stuck)
    });
    let history = env
        .store
        .read(cx)
        .state()
        .room_management
        .history_keys
        .get(env.key.room_id())
        .cloned();
    let (stage, guidance) = item.unable_to_decrypt.as_ref().map_or((None, None), |u| {
        (u.recovery_stage.as_deref(), u.recovery_guidance.as_deref())
    });
    let event_id = match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id.clone()),
        _ => None,
    };
    let button = can_request.then_some(event_id).flatten().map(|event_id| {
        let env = env.clone();
        controls::action(
            format!("{id}:request-keys"),
            "key-round",
            t("timeline.requestRoomKey"),
            false,
            cx,
        )
        .on_click(move |_, _, cx| env.request_keys(&event_id, cx))
    });
    // Keys from another client help unless the message itself is broken.
    let import = item
        .unable_to_decrypt
        .as_ref()
        .is_some_and(|u| u.reason != TimelineUnableToDecryptReason::Malformed)
        .then(|| {
            let store = env.store.clone();
            controls::action(
                format!("{id}:import-keys"),
                "key-round",
                t("timeline.importElementKeys"),
                false,
                cx,
            )
            .debug_selector(|| "import-keys".to_owned())
            .on_click(move |_, window, cx| {
                crate::settings::migration::open(store.clone(), window, cx)
            })
        });
    v_flex()
        .gap_1()
        .items_start()
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .italic()
                .text_color(theme.muted_foreground)
                .child(actions::icon("lock").size_3p5())
                .child(t("timeline.pinnedEventUnableToDecrypt")),
        )
        .child(recovery::history_keys(id, history.as_ref(), env, cx))
        .child(
            controls::row()
                .flex_wrap()
                .children(button)
                .children(import),
        )
        .children(recovery::stage_line(stage, cx))
        .children(recovery::guidance_line(guidance, cx))
        .children(status.map(|(text, stuck)| {
            div()
                .text_xs()
                .text_color(if stuck {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .child(text)
        }))
        .into_any_element()
}

/// The catalogue text for how a key request stands.
fn request_status_id(state: &RoomKeyRequestStateDto) -> &'static str {
    match state.stage {
        RoomKeyRequestStage::Sent | RoomKeyRequestStage::Automatic => "timeline.keyRequestAwaiting",
        RoomKeyRequestStage::StillWaiting => "timeline.keyRequestStillWaiting",
        RoomKeyRequestStage::DecryptionRecovered => "timeline.keyRequestRecovered",
        RoomKeyRequestStage::SendFailed => "timeline.keyRequestWithheld",
        RoomKeyRequestStage::Withheld => match state.withheld_code {
            Some(RoomKeyRequestWithheldCode::Blacklisted) => "timeline.keyRequestBlacklisted",
            Some(RoomKeyRequestWithheldCode::Unverified) => "timeline.keyRequestUnverified",
            Some(RoomKeyRequestWithheldCode::Unauthorised) => "timeline.keyRequestUnauthorised",
            Some(RoomKeyRequestWithheldCode::Unavailable) => "timeline.keyRequestUnavailable",
            None => "timeline.keyRequestWithheld",
        },
    }
}

fn escape_name(item: &TimelineItem) -> String {
    body::escape(&sender_name(item))
}

/// Resend and delete under a message that did not go out. One still going has
/// its cancel in the header: a line here would come and go with every message.
fn send_actions(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let TimelineItemId::Transaction { transaction_id } = &item.id else {
        return None;
    };
    let txn = transaction_id.clone();
    match item.send_state.as_ref()? {
        TimelineSendState::NotSent { reason } => {
            let can_write = env
                .store
                .read(cx)
                .state()
                .conversation_access()
                .send_admitted;
            let recoverable = *reason == TimelineSendFailureReason::Recoverable && can_write;
            let (retry_env, cancel_env) = (env.clone(), env.clone());
            let (retry_txn, cancel_txn) = (txn.clone(), txn);
            Some(
                controls::row()
                    .when(recoverable, |this| {
                        this.child(
                            controls::action(
                                format!("{id}:retry"),
                                "refresh-cw",
                                t("timeline.resendSend"),
                                false,
                                cx,
                            )
                            .debug_selector(|| "send-retry".to_owned())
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
                        controls::action(
                            format!("{id}:cancel"),
                            "trash",
                            t("timeline.deleteSend"),
                            true,
                            cx,
                        )
                        .debug_selector(|| "send-remove".to_owned())
                        .on_click(move |_, _, cx| cancel_send(&cancel_env, &cancel_txn, cx)),
                    )
                    .into_any_element(),
            )
        }
        _ => None,
    }
}

pub(crate) fn cancel_send(env: &Env, transaction_id: &str, cx: &mut App) {
    let key = env.key.clone();
    let transaction_id = transaction_id.to_owned();
    env.command("cancel sending", cx, move |request_id| {
        TimelineCommand::CancelSend {
            request_id,
            key,
            transaction_id,
        }
    });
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
    let m = metrics::Metrics::current(&env.store, cx);
    let grouped = m.compact && !after_unread && props.continues_group;
    let ui = window.use_keyed_state(SharedString::from(format!("{id}:ui")), cx, |_, _| {
        RowUi::default()
    });
    let (hovered, popup_open) = {
        let ui = ui.read(cx);
        (ui.hovered(), ui.popup_open())
    };
    let theme = cx.theme().clone();
    let tokens = crate::theme::tokens(cx);
    let name = sender_name(item);
    let geometry = m.compact.then(status::CompactGeometry::default);
    // A reply to a thread, shown in the room's own timeline.
    let thread_reply = !props.in_thread
        && item.thread_root.is_some()
        && matches!(
            env.key.kind,
            koushi_gpui_bridge::protocol::TimelineKind::Room { .. }
        );

    let gutter = if grouped {
        div().w(px(m.column())).flex_none()
    } else {
        let picture = item.sender_avatar.clone().or_else(|| {
            let state = env.store.read(cx).state();
            item.sender
                .as_deref()
                .and_then(|id| avatar::user_avatar(state, id))
        });
        let face = avatar::avatar(
            &env.store,
            picture.as_ref(),
            &name,
            item.sender.as_deref().unwrap_or(&name),
            m.avatar,
            cx,
        );
        let avatar_el = header::profile_button(item, &format!("{id}:avatar"), face, env);
        let avatar_el = if let Some(geometry) = &geometry {
            let geometry = geometry.clone();
            div()
                .relative()
                .debug_selector(|| "row-avatar".to_owned())
                .child(avatar_el)
                .child(
                    canvas(
                        move |bounds, _, _| geometry.avatar.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .into_any_element()
        } else {
            avatar_el
        };
        div().w(px(m.column())).flex_none().child(avatar_el)
    };

    let pinned = m.compact && status::pinned(item, env, cx);
    let header_el = header::render(item, id, 16., !grouped, m.compact, pinned, env, cx);
    let quote_el = quote::view(
        item,
        id,
        props.quoted_file.as_ref(),
        props.on_screen,
        env,
        cx,
    );
    let body_el = (!remote_gif::replaces(item, props.on_screen, env, cx))
        .then(|| body_view(item, id, props.upload, &ui, &m, env, window, cx))
        .flatten()
        .map(|body| {
            div()
                .debug_selector(|| "row-body".to_owned())
                .mt(px(3.))
                .text_size(px(m.body))
                .line_height(px(m.line_height()))
                .child(body)
        });
    let gif_el = remote_gif::cards(item, id, props.on_screen, env, cx);
    let thread_open_el = thread_reply.then(|| thread_open(props, id, env, cx));
    let link_el = link_preview::render(item, id, env, cx);
    let send_el = send_actions(item, id, env, cx);
    let summary_el = if props.in_thread {
        None
    } else {
        status::thread_summary(item, id, env, cx)
    };

    let mut column = v_flex().flex_1().min_w_0();
    if thread_reply {
        column = column.child(thread_origin(props, cx));
    }
    column = column.child(header_el);
    if m.compact {
        let geometry = geometry.clone().expect("compact geometry");
        let body_column = v_flex()
            .min_w_0()
            .pr(px(status::COMPACT_RIGHT_RESERVE))
            .children(quote_el)
            .children(body_el)
            .children(gif_el)
            .children(thread_open_el)
            .children(link_el)
            .children(send_el);
        column = column
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(body_column)
                    .child(
                        canvas(
                            move |bounds, _, _| geometry.body.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .children(summary_el);
    } else {
        column = column
            .children(quote_el)
            .children(body_el)
            .children(gif_el)
            .children(thread_open_el)
            .children(link_el)
            .children(send_el)
            .children(summary_el)
            .children(status::row(item, id, m.strip, env, cx));
    }

    let corners =
        geometry.and_then(|geometry| status::compact_corners(item, id, env, geometry, cx));
    let show_toolbar = (hovered || popup_open) && matches!(item.id, TimelineItemId::Event { .. });
    let toolbar_placement = if m.compact {
        toolbar::Placement::CompactTopRight
    } else {
        toolbar::Placement::RowTopRight
    };
    let hover_ui = ui.clone();
    let selector = if thread_reply { "row-thread" } else { "row" };
    div()
        .id(SharedString::from(id.to_owned()))
        .debug_selector(move || selector.to_owned())
        .test_support()
        .relative()
        .w_full()
        .px(px(20.))
        .pt(px(m.pad_top))
        .pb(px(m.pad_bottom))
        .when(grouped, |this| this.pt(px(2.)))
        .when(hovered || popup_open, |this| this.bg(theme.muted))
        .when(thread_reply, |this| {
            this.rounded(px(8.))
                .border_1()
                .border_color(rgb(tokens.brand_weak))
                .bg(rgb(tokens.brand_weak).opacity(0.35))
        })
        .when(props.highlighted, |this| {
            this.bg(theme
                .primary
                .opacity(if theme.is_dark() { 0.3 } else { 0.18 }))
        })
        .on_hover(move |hovered, _, cx| {
            hover_ui.update(cx, |ui, cx| {
                if ui.hovered != *hovered {
                    ui.hovered = *hovered;
                    cx.notify();
                }
            })
        })
        .child(
            h_flex()
                .items_start()
                .gap(px(12.))
                .child(gutter)
                .child(column),
        )
        .when(show_toolbar, |this| {
            this.child(toolbar::render(
                item,
                id,
                props.in_thread,
                toolbar_placement,
                &ui,
                env,
                cx,
            ))
        })
        .children(corners)
        .into_any_element()
}

/// "Reply to Name's post · time" above a thread reply.
fn thread_origin(props: &RowProps, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let root = props.root.as_ref();
    let mut text = match root.and_then(|r| r.sender_label.clone()) {
        Some(name) => tf("timeline.replyToThreadAuthor", &[("sender", &name)]).to_string(),
        None => t("timeline.threadReply").to_string(),
    };
    if let Some(ms) = root.and_then(|r| r.timestamp_ms) {
        text.push_str(" · ");
        text.push_str(&crate::format::message_time(ms, true));
    }
    h_flex()
        .debug_selector(|| "thread-origin".to_owned())
        .mb(px(3.))
        .gap(px(4.))
        .items_center()
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(actions::icon("reply").size(px(13.)).flex_none())
        .child(div().min_w_0().child(text))
        .into_any_element()
}

/// "N replies · Open thread" under a thread reply.
fn thread_open(props: &RowProps, id: &str, env: &Env, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let count = props
        .root
        .as_ref()
        .and_then(|r| r.thread_summary.as_ref())
        .map(|s| s.reply_count)
        .filter(|n| *n > 0)
        .map(|n| match n {
            1 => t("timeline.threadReplyCountOne").to_string(),
            n => tf(
                "timeline.threadReplyCountMany",
                &[("count", &n.to_string())],
            )
            .to_string(),
        });
    let label = match count {
        Some(count) => format!("{count} · {}", t("threads.open")),
        None => t("threads.open").to_string(),
    };
    let (view, root) = (
        env.view.clone(),
        props.item.thread_root.clone().unwrap_or_default(),
    );
    div()
        .id(SharedString::from(format!("{id}:thread-open")))
        .test_support()
        .role(Role::Button)
        .aria_label(SharedString::from(label.clone()))
        .mt(px(5.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.primary)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label)
        .on_click(move |_, _, cx| {
            let root_event_id = root.clone();
            view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
        })
        .into_any_element()
}
