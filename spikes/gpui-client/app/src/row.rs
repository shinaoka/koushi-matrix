//! Draws one timeline item.

mod actions;
mod body;
pub(crate) mod link_preview;
mod media_view;
mod poll;
mod toolbar;

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        text::{TextView, TextViewStyle},
        tooltip::Tooltip,
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::protocol::{
    CoreCommand, ReactionGroup, RoomKeyRequestStage, RoomKeyRequestStateDto,
    RoomKeyRequestWithheldCode, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
    TimelineMessageKind, TimelineSendFailureReason, TimelineSendState,
};

use crate::{avatar, i18n::{t, tf}, media::MediaCache, store::Store, timeline_view::TimelineView};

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
    /// The notice group this row belongs to is opened.
    pub group_open: bool,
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
        let Some(toggle) = reaction_toggle(&item.reactions, &emoji) else {
            return;
        };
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

const WEEKDAYS_JA: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
const WEEKDAYS_ZH_HANS: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const WEEKDAYS_ZH_HANT: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const WEEKDAYS_EN: [&str; 7] = [
    "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
];
const MONTHS_EN: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const WEEKDAYS_KO: [&str; 7] = ["일", "월", "화", "수", "목", "금", "토"];

/// The date separator text for `date`, in the language `tag`.
fn format_day(date: jiff::civil::Date, today: jiff::civil::Date, tag: &str) -> String {
    if date == today {
        return t("timeline.timestampToday").to_string();
    }
    if today.yesterday().ok() == Some(date) {
        return t("timeline.timestampYesterday").to_string();
    }
    let this_year = date.year() == today.year();
    let weekday = usize::try_from(date.weekday().to_sunday_zero_offset()).unwrap_or(0) % 7;
    let (y, m, d) = (date.year(), date.month(), date.day());
    match tag {
        "ja" => {
            let w = WEEKDAYS_JA[weekday];
            if this_year {
                format!("{m}月{d}日（{w}）")
            } else {
                format!("{y}年{m}月{d}日（{w}）")
            }
        }
        "zh-Hans" | "zh-Hant" => {
            let w = if tag == "zh-Hans" {
                WEEKDAYS_ZH_HANS[weekday]
            } else {
                WEEKDAYS_ZH_HANT[weekday]
            };
            if this_year {
                format!("{m}月{d}日 星期{w}")
            } else {
                format!("{y}年{m}月{d}日")
            }
        }
        "ko" => {
            let w = WEEKDAYS_KO[weekday];
            if this_year {
                format!("{m}월 {d}일 {w}요일")
            } else {
                format!("{y}년 {m}월 {d}일")
            }
        }
        _ => {
            let w = WEEKDAYS_EN[weekday];
            let month = MONTHS_EN[usize::from(m.unsigned_abs()).saturating_sub(1) % 12];
            if this_year {
                format!("{w}, {month} {d}")
            } else {
                format!("{month} {d}, {y}")
            }
        }
    }
}

fn day_label(ms: Option<u64>) -> String {
    let Some(day) = ms.and_then(local_zoned) else {
        return String::new();
    };
    format_day(
        day.date(),
        jiff::ZonedDateTime::now().date(),
        crate::i18n::language_tag(),
    )
}

#[cfg(test)]
mod day_tests {
    use super::format_day;
    use jiff::civil::date;

    #[core::prelude::v1::test]
    fn dates_follow_the_language() {
        let today = date(2026, 12, 22);
        let day = date(2026, 12, 1); // a Tuesday
        assert_eq!(format_day(day, today, "ja"), "12月1日（火）");
        assert_eq!(format_day(day, today, "ko"), "12월 1일 화요일");
        assert_eq!(format_day(day, today, "zh-Hans"), "12月1日 星期二");
        assert_eq!(format_day(date(2025, 3, 4), today, "ja"), "2025年3月4日（火）");
        assert_eq!(format_day(date(2025, 3, 4), today, "ko"), "2025년 3월 4일");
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
    if item.is_hidden || is_folded(item, props.group_open) {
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
        divider(t("timeline.unreadMarker").to_string(), cx.theme().danger, cx)
            .id(SharedString::from(format!("{id}:unread")))
    });
    let row = if is_state_notice(item) {
        notice_row(item, &id, props.highlighted, props.group_open, &env, cx)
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

fn notice_row(
    item: &TimelineItem,
    id: &str,
    highlighted: bool,
    group_open: bool,
    env: &Env,
    cx: &App,
) -> AnyElement {
    let body = item.body.clone().unwrap_or_default();
    // Notices Core localises name no one; membership ones already do.
    let text = match &item.notice_i18n {
        Some(_) => format!("{} {body}", sender_name(item)),
        None => body,
    };
    let group = notice_group(item);
    // An opened group tells each event's own time.
    let time = group
        .as_ref()
        .filter(|_| group_open)
        .map(|_| clock(item.timestamp_ms))
        .filter(|t| !t.is_empty());
    let toggle = group.filter(|g| g.position == 0).map(|g| {
        let (view, group_id) = (env.view.clone(), g.id.to_owned());
        let label = tf("timeline.noticeGroupToggle", &[("count", &g.count.to_string())]);
        Button::new(SharedString::from(format!("{id}:group")))
            .xsmall()
            .ghost()
            .label(format!("· {}", g.count))
            .tooltip(label)
            .selected(group_open)
            .on_click(move |_, _, cx| {
                let group_id = group_id.clone();
                view.update(cx, |view, cx| view.toggle_notice_group(&group_id, cx));
            })
    });
    h_flex()
        .id(SharedString::from(id.to_owned()))
        .w_full()
        .px_6()
        .py(px(2.))
        .gap_1()
        .justify_center()
        .items_center()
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
        .children(time)
        .children(toggle)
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
                .unwrap_or_else(|| t("timeline.replyQuoteUnavailable").to_string()),
            quote.can_open.then(|| quote.event_id.clone()),
        ),
        (None, Some(event_id)) => (
            String::new(),
            t("timeline.replyQuoteLoading").to_string(),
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

/// The tooltip of a reaction: who reacted, as far as Core lists them.
fn reaction_tip(group: &ReactionGroup) -> String {
    let names: Vec<String> = group
        .sender_preview
        .iter()
        .map(|s| s.display_label.clone().unwrap_or_else(|| s.user_id.clone()))
        .collect();
    let more = (group.count as usize).saturating_sub(names.len());
    let mut tip = names.join(", ");
    if more > 0 {
        let more = tf("timeline.reactionSenderOverflow", &[("count", &more.to_string())]);
        if tip.is_empty() {
            tip = more.to_string();
        } else {
            tip = format!("{tip}, {more}");
        }
    }
    tip
}

fn reactions_view(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
    if item.reactions.is_empty() {
        return None;
    }
    let theme = cx.theme().clone();
    let chips: Vec<AnyElement> = item
        .reactions
        .iter()
        .map(|group| {
            let tip = reaction_tip(group);
            let tip = if tip.is_empty() {
                None
            } else {
                Some(SharedString::from(format!(
                    "{}\n{tip}",
                    tf("timeline.reactionSenders", &[("key", &display_key(&group.key))])
                )))
            };
            let (env, item, emoji) = (env.clone(), item.clone(), group.key.clone());
            // A custom emoji reacts with its content URI.
            let glyph = if group.key.starts_with("mxc://") {
                match avatar::emoji_image(&env.store, &group.key, cx) {
                    Some(picture) => img(ImageSource::Render(picture))
                        .size(px(16.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => div().size(px(16.)).rounded_sm().bg(theme.muted).into_any_element(),
                }
            } else {
                div().child(group.key.clone()).into_any_element()
            };
            h_flex()
                .id(SharedString::from(format!("{id}:chip:{}", group.key)))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{} {}", group.key, group.count)))
                .h(px(24.))
                .px_1p5()
                .gap_1()
                .items_center()
                .rounded_md()
                .border_1()
                .text_xs()
                .cursor_pointer()
                .border_color(if group.reacted_by_me { theme.primary } else { theme.border })
                .when(group.reacted_by_me, |this| this.bg(theme.primary.opacity(0.18)))
                .hover(|s| s.bg(theme.muted))
                .child(glyph)
                .child(group.count.to_string())
                .when_some(tip, |this, tip| {
                    this.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .on_click(move |_, _, cx| env.toggle_reaction(&item, &emoji, cx))
                .into_any_element()
        })
        .collect();
    Some(
        h_flex()
            .flex_wrap()
            .gap_1()
            .mt_1()
            .children(chips)
            .into_any_element(),
    )
}

/// A reaction key as text: a custom emoji has no glyph to name.
fn display_key(key: &str) -> String {
    if key.starts_with("mxc://") {
        String::from("emoji")
    } else {
        key.to_owned()
    }
}

/// Who has read up to this message, as Core's live signals list them.
fn receipts_view(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    use koushi_gpui_bridge::protocol::TimelineKind;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let state = Arc::clone(env.store.read(cx).state());
    let signals = state.live_signals.rooms.get(env.key.room_id())?;
    let summary = match &env.key.kind {
        TimelineKind::Room { .. } => signals.receipts_by_event.get(event_id),
        TimelineKind::Thread { root_event_id, .. } => signals
            .thread_receipts_by_event
            .get(root_event_id)?
            .get(event_id),
        TimelineKind::Focused {
            event_id: target, ..
        } => signals.focused_receipts_by_event.get(target)?.get(event_id),
    }?;
    if summary.readers.is_empty() {
        return None;
    }
    let theme = cx.theme().clone();
    let shown = summary.readers.iter().take(MAX_RECEIPT_AVATARS);
    let names: Vec<String> = summary
        .readers
        .iter()
        .map(|r| r.display_name.clone().unwrap_or_else(|| r.user_id.clone()))
        .collect();
    let hidden = summary.total_count.saturating_sub(MAX_RECEIPT_AVATARS as u64);
    let mut tip = tf(
        "timeline.readBy",
        &[("count", &summary.total_count.to_string())],
    )
    .to_string();
    tip.push_str(&format!("\n{}", names.join(", ")));
    if summary.overflow_count > 0 {
        tip.push_str(&format!(
            ", {}",
            tf(
                "timeline.readReceiptOverflow",
                &[("count", &summary.overflow_count.to_string())]
            )
        ));
    }
    let faces: Vec<AnyElement> = shown
        .map(|reader| {
            let name = reader
                .display_name
                .clone()
                .unwrap_or_else(|| reader.user_id.clone());
            div()
                .rounded_full()
                .border_1()
                .border_color(theme.background)
                .child(avatar::avatar(&env.store, reader.avatar.as_ref(), &name, 16., cx))
                .into_any_element()
        })
        .collect();
    Some(
        h_flex()
            .id(SharedString::from(format!("{id}:receipts")))
            .flex_none()
            .self_end()
            .gap_0p5()
            .items_center()
            .children(faces)
            .when(hidden > 0, |this| {
                this.child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.muted_foreground)
                        .child(format!("+{hidden}")),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element(),
    )
}

const MAX_RECEIPT_AVATARS: usize = 3;

fn thread_chip(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let summary = item.thread_summary.as_ref()?;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let theme = cx.theme();
    let replies = match summary.reply_count {
        // An anchored timeline knows the thread but not its size.
        0 => t("threads.open").to_string(),
        1 => t("timeline.threadReplyCountOne").to_string(),
        count => tf("timeline.threadReplyCountMany", &[("count", &count.to_string())]).to_string(),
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
    let reveal = ui.read(cx).spoilers;
    let has_spoiler = !item.spoiler_spans.is_empty()
        || item
            .formatted
            .as_ref()
            .is_some_and(|f| f.html.contains("data-mx-spoiler"));
    let edited = if item.is_edited {
        format!(" <em>({})</em>", body::escape(&t("timeline.editedMessage")))
    } else {
        String::new()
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
        return Some(muted(t("timeline.redactedMessage")));
    }
    let mut column = v_flex().min_w_0().gap_1();
    if let Some(media) = &item.media {
        column = column.child(media_view::render(item, media, id, env, window, cx));
    }
    if let Some(poll) = &item.poll {
        column = column.child(poll::render(item, poll, id, env, cx));
    }
    if let Some(html) = text {
        let mut view = text_view(id, html, ui, cx);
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
    if has_spoiler {
        let ui = ui.clone();
        column = column.child(
            Button::new(SharedString::from(format!("{id}:spoiler")))
                .xsmall()
                .ghost()
                .label(if reveal {
                    t("accessToken.hide")
                } else {
                    t("timeline.revealSpoiler")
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

/// A message that could not be decrypted: why, where the key hunt stands, and
/// the request Core allows.
fn undecryptable(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let can_request = item
        .unable_to_decrypt
        .as_ref()
        .is_some_and(|u| u.can_request_keys);
    let status = item
        .request_state
        .as_ref()
        .map(|state| t(request_status_id(state)));
    let event_id = match &item.id {
        TimelineItemId::Event { event_id } => Some(event_id.clone()),
        _ => None,
    };
    let button = can_request.then_some(event_id).flatten().map(|event_id| {
        let env = env.clone();
        Button::new(SharedString::from(format!("{id}:request-keys")))
            .xsmall()
            .outline()
            .label(t("timeline.requestRoomKey"))
            .on_click(move |_, _, cx| env.request_keys(&event_id, cx))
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
        .children(status.map(|text| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        }))
        .children(button)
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
            .child(t("timeline.notSent"))
            .when(recoverable, |this| {
                this.child(
                    Button::new(SharedString::from(format!("{id}:retry")))
                        .xsmall()
                        .outline()
                        .label(t("timeline.resendSend"))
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
                    .label(t("timeline.cancelSend"))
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

/// The mark beside a sender who has devices they never confirmed.
fn advisory_mark(item: &TimelineItem, id: &str, env: &Env, cx: &App) -> Option<AnyElement> {
    let sender = item.sender.as_deref()?;
    let state = env.store.read(cx).state();
    state
        .sender_device_advisories
        .rooms
        .get(env.key.room_id())
        .filter(|senders| senders.contains(sender))?;
    let name = sender_name(item);
    let text = format!(
        "{}\n{}",
        t("people.unverifiedDevices.tooltipTitle"),
        tf("people.unverifiedDevices.tooltipBody", &[("name", &name)])
    );
    Some(
        div()
            .id(SharedString::from(format!("{id}:advisory")))
            .flex_none()
            .text_color(cx.theme().warning)
            .child(actions::icon("shield-alert").size_3p5())
            .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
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
                .children(advisory_mark(item, id, env, cx))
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
        .children(link_preview::render(item, id, env, cx))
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
        .child(
            h_flex()
                .items_start()
                .gap_3()
                .child(gutter)
                .child(column)
                .children(receipts_view(item, id, env, cx)),
        )
        .when(show_toolbar, |this| {
            this.child(toolbar::render(item, id, props.in_thread, &ui, env, cx))
        })
        .into_any_element()
}
