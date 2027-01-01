//! Compact density corner status: reactions in the avatar gutter at lower
//! left and readers in a fixed slot at lower right, with a narrow/short-head
//! fallback into the reserved right slot.

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Selectable, h_flex, hover_card::HoverCard, popover::Popover,
        tooltip::Tooltip, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::protocol::{ReactionGroup, TimelineItem, TimelineItemId};

use super::super::{
    Env, actions,
    readers::{Person, hovered_reactors, hovered_readers, open_reactors, open_readers},
};
use super::{display_key, reaction_glyph, reactors};
use crate::i18n::{t, tf};

/// Extra right padding added to every compact message's body on top of the
/// row's existing 20 px outer inset: 20 + 28 = 48 px from the row edge, which
/// holds the 4 px gap and the 40 px reader slot while reusing the inset.
pub(crate) const COMPACT_RIGHT_RESERVE: f32 = 28.;
/// The reader slot width, inside the 48 px budget from the row edge
/// (4 px outer margin + 40 px slot + 4 px gap).
const RIGHT_SLOT: f32 = 40.;
const CONTROL_H: f32 = 18.;
const NARROW_PANE: f32 = 420.;
const AVATAR_GAP: f32 = 8.;
const CONTROL_GAP: f32 = 2.;
/// Gap between a corner control and the message body text.
const CORNER_GAP: f32 = 4.;
/// Outer margin of a corner control; reuses part of the row's 20 px inset.
const CORNER_MARGIN: f32 = 4.;

/// Bounds of the message body and avatar, recorded during prepaint so the
/// corner controls can align with the body bottom without affecting layout.
#[derive(Default, Clone)]
pub(crate) struct CompactGeometry {
    pub body: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub avatar: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// A persistent keyboard focus handle for a corner control painted outside
/// the normal element tree (inside the compact overlay).
fn tab_focus(window: &mut Window, cx: &mut App, key: String) -> FocusHandle {
    window
        .use_keyed_state(SharedString::from(format!("{key}:focus")), cx, |_, cx| {
            cx.focus_handle().tab_index(0).tab_stop(true)
        })
        .read(cx)
        .clone()
}

pub(crate) fn compact_pin_badge(id: &str, cx: &App) -> AnyElement {
    let label = t("timeline.pinnedMessage");
    h_flex()
        .id(SharedString::from(format!("{id}:pin")))
        .debug_selector(|| "row-pin".to_owned())
        .test_support()
        .aria_label(label.clone())
        .flex_none()
        .h(px(CONTROL_H))
        .my(px(-4.))
        .items_center()
        .text_color(cx.theme().muted_foreground)
        .child(actions::icon("pin").size(px(12.)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .into_any_element()
}

fn capped_count(count: u64) -> String {
    if count > 99 {
        String::from("99+")
    } else {
        count.to_string()
    }
}

fn compact_reaction_pill(
    group: &ReactionGroup,
    item: &TimelineItem,
    id_prefix: &str,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let tokens = crate::theme::tokens(cx);
    let (env, item, emoji) = (env.clone(), item.clone(), group.key.clone());
    let glyph = reaction_glyph(&group.key, 13., &env, cx);
    let own = group.reacted_by_me;
    let label = tf(
        "timeline.reactionSummary",
        &[
            ("key", &display_key(&group.key)),
            ("count", &group.count.to_string()),
        ],
    );
    let focus = tab_focus(window, cx, format!("{id_prefix}:chip:{}", group.key));
    h_flex()
        .id(SharedString::from(format!(
            "{id_prefix}:chip:{}",
            group.key
        )))
        .debug_selector({
            let name = if group.key.starts_with("mxc://") {
                format!("reaction-{}-custom", if own { "own" } else { "other" })
            } else {
                format!(
                    "reaction-{}-{}",
                    if own { "own" } else { "other" },
                    group.key
                )
            };
            move || name.clone()
        })
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .track_focus(&focus)
        .flex_none()
        .h(px(CONTROL_H))
        .px(px(4.))
        .gap(px(2.))
        .items_center()
        .rounded_full()
        .border_1()
        .text_size(px(10.))
        .line_height(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .border_color(if own {
            theme.primary.opacity(0.42)
        } else {
            theme.border
        })
        .bg(if own {
            gpui_kit::rgb(tokens.pill).into()
        } else {
            theme.background
        })
        .text_color(if own {
            gpui_kit::rgb(tokens.pill_text).into()
        } else {
            theme.muted_foreground
        })
        .hover(|s| {
            let s = s.bg(theme.muted);
            if own {
                s
            } else {
                s.text_color(theme.foreground)
            }
        })
        .child(glyph)
        .child(
            div()
                .child(group.count.to_string())
                .test_text(SharedString::from(group.count.to_string())),
        )
        .when(
            group.count > 0 || !group.sender_preview.is_empty(),
            |this| {
                let (env, group) = (env.clone(), group.clone());
                this.tooltip(move |window, cx| {
                    let people = reactors(&env, &group, cx);
                    let (store, key) = (env.store.clone(), display_key(&group.key));
                    let total = u64::from(group.count);
                    Tooltip::element(move |_, cx| {
                        hovered_reactors(&store, &key, &people, total, cx)
                    })
                    .build(window, cx)
                })
            },
        )
        .on_click({
            let (env, item, emoji) = (env.clone(), item.clone(), emoji.clone());
            move |_, _, cx| env.toggle_reaction(&item, &emoji, cx)
        })
        .on_mouse_down(MouseButton::Right, {
            let (env, group) = (env.clone(), group.clone());
            move |_, window, cx| {
                open_reactors(
                    env.store.clone(),
                    env.room_id(),
                    &display_key(&group.key),
                    reactors(&env, &group, cx),
                    u64::from(group.count),
                    window,
                    cx,
                )
            }
        })
        .into_any_element()
}

fn reaction_summary_label(item: &TimelineItem) -> SharedString {
    let parts: Vec<String> = item
        .reactions
        .iter()
        .map(|group| {
            tf(
                "timeline.reactionSummary",
                &[
                    ("key", &display_key(&group.key)),
                    ("count", &group.count.to_string()),
                ],
            )
            .to_string()
        })
        .collect();
    SharedString::from(parts.join(", "))
}

#[derive(IntoElement)]
struct CompactTrigger {
    id: ElementId,
    focus_key: String,
    selector: &'static str,
    aria_label: SharedString,
    tooltip: Option<SharedString>,
    open: bool,
    inner: AnyElement,
}

impl Selectable for CompactTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for CompactTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = tab_focus(window, cx, self.focus_key);
        let mut el = h_flex()
            .id(self.id)
            .debug_selector({
                let name = self.selector.to_owned();
                move || name.clone()
            })
            .test_support()
            .role(Role::Button)
            .aria_label(self.aria_label.clone())
            .track_focus(&focus)
            .cursor_pointer()
            .items_center()
            .child(self.inner);
        if let Some(tip) = self.tooltip {
            el = el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        }
        el
    }
}

fn reaction_summary_control(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    cx: &mut App,
    anchor: Anchor,
) -> AnyElement {
    let label = reaction_summary_label(item);
    let total: u64 = item.reactions.iter().map(|g| u64::from(g.count)).sum();
    let first_key = item
        .reactions
        .first()
        .map(|g| g.key.clone())
        .unwrap_or_default();
    let theme = cx.theme().clone();
    let glyph = reaction_glyph(&first_key, 12., env, cx);
    let total_label = SharedString::from(capped_count(total));
    let inner = h_flex()
        .h(px(CONTROL_H))
        .px(px(1.))
        .gap(px(1.))
        .items_center()
        .rounded(px(4.))
        .text_size(px(9.))
        .line_height(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
        .child(glyph)
        .child(div().child(total_label.clone()).test_text(total_label))
        .into_any_element();
    let trigger = CompactTrigger {
        id: SharedString::from(format!("{id}:reaction-summary")).into(),
        focus_key: format!("{id}:reaction-summary"),
        selector: "reaction-summary",
        aria_label: label,
        tooltip: Some(t("timeline.moreReactions")),
        open: false,
        inner,
    };
    let (item, env, row_id) = (item.clone(), env.clone(), id.to_owned());
    Popover::new(SharedString::from(format!("{id}:reaction-summary-popover")))
        .anchor(anchor)
        .trigger(trigger)
        .content(move |_, window, cx| {
            let pills: Vec<AnyElement> = item
                .reactions
                .iter()
                .map(|group| {
                    compact_reaction_pill(group, &item, &format!("{row_id}:list"), &env, window, cx)
                })
                .collect();
            h_flex()
                .debug_selector(|| "reaction-list-popover".to_owned())
                .flex_wrap()
                .max_w(px(260.))
                .gap(px(4.))
                .children(pills)
        })
        .into_any_element()
}

#[derive(Clone)]
struct ReceiptInfo {
    event_id: String,
    total: u64,
    overflow: u64,
    shown: Rc<[Person]>,
    tip: SharedString,
}

fn receipt_info(item: &TimelineItem, env: &Env, cx: &App) -> Option<ReceiptInfo> {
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
    if summary.readers.is_empty() && summary.overflow_count == 0 {
        return None;
    }
    let total = summary.total_count;
    let shown: Rc<[Person]> = summary.readers.iter().map(Person::from_receipt).collect();
    let mut lines = vec![tf("timeline.readBy", &[("count", &total.to_string())]).to_string()];
    lines.extend(shown.iter().map(|person| match &person.meta {
        Some(time) => format!("{} {time}", person.name),
        None => person.name.clone(),
    }));
    if summary.overflow_count > 0 {
        lines.push(
            tf(
                "timeline.readReceiptOverflow",
                &[("count", &summary.overflow_count.to_string())],
            )
            .to_string(),
        );
    }
    Some(ReceiptInfo {
        event_id: event_id.clone(),
        total,
        overflow: summary.overflow_count,
        shown,
        tip: SharedString::from(lines.join("\n")),
    })
}

fn receipt_badge_label(hidden: u64) -> SharedString {
    if hidden > 99 {
        SharedString::from("99+")
    } else {
        SharedString::from(format!("+{hidden}"))
    }
}

fn compact_receipt_control(
    info: &ReceiptInfo,
    id: &str,
    env: &Env,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let face_count =
        if info.total <= 2 && info.overflow == 0 && info.shown.len() as u64 == info.total {
            info.shown.len()
        } else if info.shown.is_empty() {
            0
        } else {
            1
        };
    let hidden = info.total.saturating_sub(face_count as u64);
    let badge = if hidden > 0 {
        Some(hidden)
    } else if info.overflow > 0 {
        Some(info.overflow)
    } else {
        None
    };
    let focus = tab_focus(window, cx, format!("{id}:receipts"));
    let mut stack = h_flex()
        .id(SharedString::from(format!("{id}:receipts")))
        .debug_selector(|| "row-receipts".to_owned())
        .test_support()
        .role(Role::Button)
        .aria_label(info.tip.clone())
        .track_focus(&focus)
        .flex_none()
        .h(px(CONTROL_H))
        .items_center()
        .cursor_pointer()
        .on_click({
            let (env, event_id) = (env.clone(), info.event_id.clone());
            let shown = info.shown.clone();
            let total = info.total;
            move |_, window, cx| {
                let source = env.view.read(cx).receipt_source(&event_id);
                open_readers(
                    env.store.clone(),
                    env.room_id(),
                    source,
                    shown.to_vec(),
                    total,
                    window,
                    cx,
                );
            }
        });
    for (ix, person) in info.shown.iter().take(face_count).enumerate() {
        stack = stack.child(
            div()
                .flex_none()
                .when(ix > 0, |this| this.ml(px(-4.)))
                .rounded_full()
                .border_1()
                .border_color(theme.background)
                .child(person.avatar(&env.store, 12., cx)),
        );
    }
    if let Some(count) = badge {
        let label = receipt_badge_label(count);
        stack = stack.child(
            div()
                .flex_none()
                .when(face_count > 0, |this| this.ml(px(-4.)))
                .h(px(14.))
                .min_w(px(14.))
                .px(px(2.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(theme.background)
                .bg(theme.muted)
                .text_color(theme.foreground)
                .text_size(px(8.))
                .font_weight(FontWeight::BOLD)
                .child(label.clone())
                .test_text(label),
        );
    }
    let (view, store, event_id) = (env.view.clone(), env.store.clone(), info.event_id.clone());
    let shown = info.shown.clone();
    let total = info.total;
    let overflow = info.overflow;
    div()
        .flex_none()
        .child(
            HoverCard::new(SharedString::from(format!("{id}:readers")))
                .anchor(Anchor::BottomRight)
                .open_delay(Duration::from_millis(150))
                .close_delay(Duration::from_millis(100))
                .trigger(stack)
                .content(move |_, window, cx| {
                    let source = if overflow > 0 {
                        view.read(cx).receipt_source(&event_id)
                    } else {
                        None
                    };
                    hovered_readers(&store, source, &shown, total, overflow, window, cx)
                }),
        )
        .into_any_element()
}

fn details_control(
    item: &TimelineItem,
    info: Option<&ReceiptInfo>,
    id: &str,
    env: &Env,
    anchor: Anchor,
    cx: &mut App,
) -> AnyElement {
    let reactions = if item.reactions.is_empty() || item.is_redacted {
        String::new()
    } else {
        reaction_summary_label(item).to_string()
    };
    let readers = info
        .map(|info| tf("timeline.readBy", &[("count", &info.total.to_string())]).to_string())
        .unwrap_or_default();
    let label = match (reactions.is_empty(), readers.is_empty()) {
        (false, false) => format!("{reactions} · {readers}"),
        (false, true) => reactions,
        (true, false) => readers,
        (true, true) => t("timeline.moreReactions").to_string(),
    };
    let theme = cx.theme().clone();
    let inner = h_flex()
        .h(px(CONTROL_H))
        .w(px(18.))
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(theme.muted_foreground)
        .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
        .child(actions::icon("info").size(px(13.)))
        .into_any_element();
    let trigger = CompactTrigger {
        id: SharedString::from(format!("{id}:corner-details")).into(),
        focus_key: format!("{id}:corner-details"),
        selector: "corner-details",
        aria_label: SharedString::from(label.clone()),
        tooltip: Some(SharedString::from(label)),
        open: false,
        inner,
    };
    let (item, env, row_id, info) = (item.clone(), env.clone(), id.to_owned(), info.cloned());
    Popover::new(SharedString::from(format!("{id}:corner-details-popover")))
        .anchor(anchor)
        .trigger(trigger)
        .content(move |_, window, cx| {
            let mut col = v_flex()
                .debug_selector(|| "corner-details-popover".to_owned())
                .w(px(260.))
                .gap(px(6.));
            if !item.reactions.is_empty() && !item.is_redacted {
                let pills: Vec<AnyElement> = item
                    .reactions
                    .iter()
                    .map(|group| {
                        compact_reaction_pill(
                            group,
                            &item,
                            &format!("{row_id}:details"),
                            &env,
                            window,
                            cx,
                        )
                    })
                    .collect();
                col = col.child(h_flex().flex_wrap().gap(px(4.)).children(pills));
            }
            if let Some(info) = &info {
                let (view, store, event_id) =
                    (env.view.clone(), env.store.clone(), info.event_id.clone());
                let source = if info.overflow > 0 {
                    view.read(cx).receipt_source(&event_id)
                } else {
                    None
                };
                let shown = info.shown.clone();
                let total = info.total;
                let overflow = info.overflow;
                let rows = hovered_readers(&store, source, &shown, total, overflow, window, cx);
                let click_env = env.clone();
                let click_event = info.event_id.clone();
                let click_shown = info.shown.clone();
                let readers_label = info.tip.clone();
                let reader_focus = tab_focus(window, cx, format!("{row_id}:details-readers"));
                col = col.child(
                    div()
                        .id(SharedString::from(format!("{row_id}:details-readers")))
                        .test_support()
                        .role(Role::Button)
                        .aria_label(readers_label)
                        .track_focus(&reader_focus)
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            let source = click_env.view.read(cx).receipt_source(&click_event);
                            open_readers(
                                click_env.store.clone(),
                                click_env.room_id(),
                                source,
                                click_shown.to_vec(),
                                total,
                                window,
                                cx,
                            );
                        })
                        .child(rows),
                );
            }
            col
        })
        .into_any_element()
}

fn measure(
    element: &mut AnyElement,
    space: Size<AvailableSpace>,
    window: &mut Window,
    cx: &mut App,
) -> Size<Pixels> {
    element.layout_as_root(space, window, cx)
}

fn corner_space() -> Size<AvailableSpace> {
    size(
        AvailableSpace::MaxContent,
        AvailableSpace::Definite(px(CONTROL_H)),
    )
}

fn fits(size: Size<Pixels>, budget: f32) -> bool {
    f32::from(size.width) <= budget + 0.01
}

/// The reaction corner control that fits `budget`: a direct pill for one
/// reaction, else the compact summary, else `None` so the caller can fall back
/// to the fixed-width details button.
fn reaction_control(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    anchor: Anchor,
    budget: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyElement, Size<Pixels>)> {
    let space = corner_space();
    if item.reactions.len() == 1 {
        let mut el = compact_reaction_pill(&item.reactions[0], item, id, env, window, cx);
        let sz = measure(&mut el, space, window, cx);
        if fits(sz, budget) {
            return Some((el, sz));
        }
    }
    let mut el = reaction_summary_control(item, id, env, cx, anchor);
    let sz = measure(&mut el, space, window, cx);
    fits(sz, budget).then_some((el, sz))
}

fn receipt_control(
    info: &ReceiptInfo,
    id: &str,
    env: &Env,
    budget: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyElement, Size<Pixels>)> {
    let space = corner_space();
    let mut el = compact_receipt_control(info, id, env, window, cx);
    let sz = measure(&mut el, space, window, cx);
    fits(sz, budget).then_some((el, sz))
}

fn details_fallback(
    item: &TimelineItem,
    info: Option<&ReceiptInfo>,
    id: &str,
    env: &Env,
    anchor: Anchor,
    budget: f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyElement, Size<Pixels>)> {
    let space = corner_space();
    let mut el = details_control(item, info, id, env, anchor, cx);
    let sz = measure(&mut el, space, window, cx);
    fits(sz, budget).then_some((el, sz))
}

struct CompactCorners {
    id: String,
    item: TimelineItem,
    env: Env,
    geometry: CompactGeometry,
    info: Option<ReceiptInfo>,
}

pub(crate) fn compact_corners(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    geometry: CompactGeometry,
    cx: &mut App,
) -> Option<AnyElement> {
    let info = receipt_info(item, env, cx);
    let has_reactions = !item.reactions.is_empty() && !item.is_redacted;
    if !has_reactions && info.is_none() {
        return None;
    }
    Some(
        CompactCorners {
            id: id.to_owned(),
            item: item.clone(),
            env: env.clone(),
            geometry,
            info,
        }
        .into_any_element(),
    )
}

impl Element for CompactCorners {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.).into()),
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let Some(body) = self.geometry.body.get() else {
            return Vec::new();
        };
        let avatar = self.geometry.avatar.get();
        let gutter_ok = f32::from(bounds.size.width) >= NARROW_PANE
            && avatar.is_none_or(|avatar| {
                f32::from(body.bottom()) - CONTROL_H >= f32::from(avatar.bottom()) + AVATAR_GAP
            });
        let has_reactions = !self.item.reactions.is_empty() && !self.item.is_redacted;
        let row_left = f32::from(bounds.left());
        let row_right = f32::from(bounds.right());
        let left_edge = row_left + CORNER_MARGIN;
        let left_budget = (f32::from(body.left()) - CORNER_GAP - left_edge).max(0.);
        let right_edge = row_right - CORNER_MARGIN;
        // `body` is the padded body column, so its content ends one
        // COMPACT_RIGHT_RESERVE inside its right edge.
        let body_content_right = f32::from(body.right()) - COMPACT_RIGHT_RESERVE;
        let right_budget = RIGHT_SLOT.min((right_edge - CORNER_GAP - body_content_right).max(0.));
        let body_bottom = f32::from(body.bottom());
        let mut drawn = Vec::new();

        if gutter_ok {
            if has_reactions {
                let chosen = reaction_control(
                    &self.item,
                    &self.id,
                    &self.env,
                    Anchor::BottomLeft,
                    left_budget,
                    window,
                    cx,
                )
                .or_else(|| {
                    details_fallback(
                        &self.item,
                        self.info.as_ref(),
                        &self.id,
                        &self.env,
                        Anchor::BottomLeft,
                        left_budget,
                        window,
                        cx,
                    )
                });
                if let Some((mut el, sz)) = chosen {
                    let y = body_bottom - f32::from(sz.height);
                    el.prepaint_at(point(px(left_edge), px(y)), window, cx);
                    drawn.push(el);
                }
            }
            if let Some(info) = &self.info {
                let chosen = receipt_control(info, &self.id, &self.env, right_budget, window, cx)
                    .or_else(|| {
                        details_fallback(
                            &self.item,
                            self.info.as_ref(),
                            &self.id,
                            &self.env,
                            Anchor::BottomRight,
                            right_budget,
                            window,
                            cx,
                        )
                    });
                if let Some((mut el, sz)) = chosen {
                    let x = right_edge - f32::from(sz.width);
                    let y = body_bottom - f32::from(sz.height);
                    el.prepaint_at(point(px(x), px(y)), window, cx);
                    drawn.push(el);
                }
            }
        } else {
            match (has_reactions, self.info.as_ref()) {
                (true, Some(info)) => {
                    let reader =
                        receipt_control(info, &self.id, &self.env, right_budget, window, cx);
                    let reaction = reader.as_ref().and_then(|(_, rd_sz)| {
                        let budget = right_budget - CONTROL_GAP - f32::from(rd_sz.width);
                        reaction_control(
                            &self.item,
                            &self.id,
                            &self.env,
                            Anchor::BottomRight,
                            budget.max(0.),
                            window,
                            cx,
                        )
                    });
                    if let (Some((mut rel, rel_sz)), Some((mut rd, rd_sz))) = (reaction, reader) {
                        let total_w =
                            f32::from(rel_sz.width) + CONTROL_GAP + f32::from(rd_sz.width);
                        let start_x = right_edge - total_w;
                        let rel_y = body_bottom - f32::from(rel_sz.height);
                        let rd_y = body_bottom - f32::from(rd_sz.height);
                        rel.prepaint_at(point(px(start_x), px(rel_y)), window, cx);
                        rd.prepaint_at(
                            point(
                                px(start_x + f32::from(rel_sz.width) + CONTROL_GAP),
                                px(rd_y),
                            ),
                            window,
                            cx,
                        );
                        drawn.push(rel);
                        drawn.push(rd);
                    } else if let Some((mut det, sz)) = details_fallback(
                        &self.item,
                        self.info.as_ref(),
                        &self.id,
                        &self.env,
                        Anchor::BottomRight,
                        right_budget,
                        window,
                        cx,
                    ) {
                        let x = right_edge - f32::from(sz.width);
                        let y = body_bottom - f32::from(sz.height);
                        det.prepaint_at(point(px(x), px(y)), window, cx);
                        drawn.push(det);
                    }
                }
                (true, None) => {
                    let chosen = reaction_control(
                        &self.item,
                        &self.id,
                        &self.env,
                        Anchor::BottomRight,
                        right_budget,
                        window,
                        cx,
                    )
                    .or_else(|| {
                        details_fallback(
                            &self.item,
                            self.info.as_ref(),
                            &self.id,
                            &self.env,
                            Anchor::BottomRight,
                            right_budget,
                            window,
                            cx,
                        )
                    });
                    if let Some((mut el, sz)) = chosen {
                        let x = right_edge - f32::from(sz.width);
                        let y = body_bottom - f32::from(sz.height);
                        el.prepaint_at(point(px(x), px(y)), window, cx);
                        drawn.push(el);
                    }
                }
                (false, Some(info)) => {
                    let chosen =
                        receipt_control(info, &self.id, &self.env, right_budget, window, cx)
                            .or_else(|| {
                                details_fallback(
                                    &self.item,
                                    self.info.as_ref(),
                                    &self.id,
                                    &self.env,
                                    Anchor::BottomRight,
                                    right_budget,
                                    window,
                                    cx,
                                )
                            });
                    if let Some((mut el, sz)) = chosen {
                        let x = right_edge - f32::from(sz.width);
                        let y = body_bottom - f32::from(sz.height);
                        el.prepaint_at(point(px(x), px(y)), window, cx);
                        drawn.push(el);
                    }
                }
                (false, None) => {}
            }
        }
        drawn
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for el in prepaint.iter_mut() {
            el.paint(window, cx);
        }
    }
}
