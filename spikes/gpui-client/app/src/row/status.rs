//! What hangs under a message: the thread summary, reactions and read
//! receipts, sized as `.thread-summary-chip`, `.reaction-pill` and
//! `.message-receipts` are in the shipped stylesheet.

use std::{rc::Rc, sync::Arc, time::Duration};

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

use super::{
    Env, RowEvent, actions,
    readers::{Person, Picture, hovered_reactors, hovered_readers, open_reactors, open_readers},
};
use crate::{
    avatar,
    i18n::{t, tf},
};

/// A reaction key as text: a custom emoji has no glyph to name.
fn display_key(key: &str) -> String {
    if key.starts_with("mxc://") {
        String::from("emoji")
    } else {
        key.to_owned()
    }
}

/// Who reacted with `group`'s emoji, as far as Core lists them.
fn reactors(env: &Env, group: &ReactionGroup, cx: &App) -> Vec<Person> {
    let me = actions::own_user_id(env.store.read(cx).state());
    group
        .sender_preview
        .iter()
        .map(|s| Person {
            user_id: s.user_id.clone(),
            picture: Picture::Profile,
            name: s.display_label.clone().unwrap_or_else(|| s.user_id.clone()),
            meta: (Some(s.user_id.as_str()) == me).then(|| t("people.you").to_string()),
        })
        .collect()
}

fn reaction_pill(
    group: &ReactionGroup,
    item: &TimelineItem,
    id: &str,
    compact: bool,
    env: &Env,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let tokens = crate::theme::tokens(cx);
    let (env, item, emoji) = (env.clone(), item.clone(), group.key.clone());
    let (height, emoji_size, pad_x, gap, text) = if compact {
        (COMPACT_STRIP, 14., 6., 4., 11.)
    } else {
        (STRIP, 16., 8., 5., 12.)
    };
    // A custom emoji reacts with its content URI.
    let glyph = if group.key.starts_with("mxc://") {
        match avatar::emoji_image(&env.store, &group.key, cx) {
            Some(picture) => img(ImageSource::Render(picture))
                .size(px(emoji_size))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .size(px(emoji_size))
                .rounded_sm()
                .bg(theme.muted)
                .into_any_element(),
        }
    } else {
        div().child(group.key.clone()).into_any_element()
    };
    let own = group.reacted_by_me;
    h_flex()
        .id(SharedString::from(format!("{id}:chip:{}", group.key)))
        .debug_selector({
            let name = format!(
                "reaction-{}-{}",
                if own { "own" } else { "other" },
                group.key
            );
            move || name.clone()
        })
        .test_support()
        .role(Role::Button)
        .aria_label(SharedString::from(format!("{} {}", group.key, group.count)))
        .flex_none()
        .h(px(height))
        .px(px(pad_x))
        .gap(px(gap))
        .items_center()
        .rounded_full()
        .border_1()
        .text_size(px(text))
        .line_height(px(text))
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
        .child(group.count.to_string())
        .when(
            group.count > 0 || !group.sender_preview.is_empty(),
            |this| {
                let (env, group) = (env.clone(), group.clone());
                // A press closes it, so it never stands next to the pinned list.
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
        // The list of who reacted; a click has its own meaning here.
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

fn reactions(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    if item.reactions.is_empty() || item.is_redacted {
        return None;
    }
    let chips: Vec<AnyElement> = item
        .reactions
        .iter()
        .map(|group| reaction_pill(group, item, id, false, env, cx))
        .collect();
    Some(
        h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap(px(6.))
            .children(chips)
            .into_any_element(),
    )
}

/// Who has read up to this message, as Core's live signals list them: the
/// readers Core names, then how many more there are.
fn receipts(
    item: &TimelineItem,
    id: &str,
    compact: bool,
    env: &Env,
    cx: &mut App,
) -> Option<AnyElement> {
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
    let theme = cx.theme().clone();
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
    let tip = SharedString::from(lines.join("\n"));
    let faces: Vec<AnyElement> = shown
        .iter()
        .enumerate()
        .map(|(ix, person)| {
            div()
                .flex_none()
                .when(ix > 0, |this| this.ml(px(-5.)))
                .rounded_full()
                .border_2()
                .border_color(theme.background)
                .child(person.avatar(&env.store, 14., cx))
                .into_any_element()
        })
        .collect();
    let stack = h_flex()
        .id(SharedString::from(format!("{id}:receipts")))
        .debug_selector(|| "row-receipts".to_owned())
        .test_support()
        .role(Role::Button)
        .aria_label(tip)
        .flex_none()
        .h(px(if compact { COMPACT_STRIP } else { STRIP }))
        .items_center()
        .cursor_pointer()
        .on_click({
            let (env, event_id) = (env.clone(), event_id.clone());
            let shown = shown.clone();
            move |_, window, cx| {
                // Read now, not while the row is drawn: the list is being updated then.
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
        })
        .children(faces)
        .when(summary.overflow_count > 0, |this| {
            let badge = SharedString::from(format!("+{}", summary.overflow_count));
            this.child(
                div()
                    .flex_none()
                    .ml(px(-5.))
                    .h(px(18.))
                    .min_w(px(22.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(theme.background)
                    .bg(theme.muted)
                    .text_color(theme.foreground)
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .child(badge.clone())
                    .test_text(badge),
            )
        });
    let (view, store, event_id) = (env.view.clone(), env.store.clone(), event_id.clone());
    let overflow = summary.overflow_count;
    Some(
        div()
            .flex_none()
            .when(!compact, |this| this.ml_auto())
            .child(
                HoverCard::new(SharedString::from(format!("{id}:readers")))
                    .anchor(if compact {
                        Anchor::BottomLeft
                    } else {
                        Anchor::BottomRight
                    })
                    .open_delay(Duration::from_millis(150))
                    .close_delay(Duration::from_millis(100))
                    .trigger(stack)
                    .content(move |_, window, cx| {
                        // Only a visible card with missing rows needs a reader window.
                        let source = if overflow > 0 {
                            view.read(cx).receipt_source(&event_id)
                        } else {
                            None
                        };
                        hovered_readers(&store, source, &shown, total, overflow, window, cx)
                    }),
            )
            .into_any_element(),
    )
}

fn pinned(item: &TimelineItem, env: &Env, cx: &App) -> bool {
    let TimelineItemId::Event { event_id } = &item.id else {
        return false;
    };
    env.store
        .read(cx)
        .state()
        .room_interactions
        .get(env.key.room_id())
        .is_some_and(|r| r.pinned_events.iter().any(|p| p.event_id == *event_id))
}

/// Height of the strip under the text, which holds one line of what it shows.
const STRIP: f32 = 22.;
/// Height of inline compact status items on the header line (matching header pills).
const COMPACT_STRIP: f32 = 18.;
/// Horizontal gap between inline compact status groups (pin, reactions, receipts).
const COMPACT_GROUP_GAP: f32 = 6.;
/// Horizontal gap between inline compact reaction pills and their `+N` button.
const COMPACT_CHIP_GAP: f32 = 4.;

fn pin_badge(item: &TimelineItem, compact: bool, env: &Env, cx: &App) -> Option<Div> {
    pinned(item, env, cx).then(|| {
        h_flex()
            .debug_selector(|| "row-pin".to_owned())
            .flex_none()
            .when(compact, |this| this.h(px(COMPACT_STRIP)))
            .gap(px(if compact { 3. } else { 4. }))
            .items_center()
            .text_size(px(if compact { 11. } else { 12. }))
            .font_weight(FontWeight::BOLD)
            .text_color(cx.theme().muted_foreground)
            .child(actions::icon("pin").size(px(if compact { 11. } else { 12. })))
            .child(t("timeline.pinnedMessage"))
    })
}

/// Compact icon-only pin badge with tooltip, used when the full "Pinned message"
/// text would crowd out reactions or read receipts on a narrow header line.
fn pin_icon_badge(id: &str, cx: &App) -> AnyElement {
    let label = t("timeline.pinnedMessage");
    h_flex()
        .id(SharedString::from(format!("{id}:pin")))
        .debug_selector(|| "row-pin".to_owned())
        .test_support()
        .aria_label(label.clone())
        .flex_none()
        .h(px(COMPACT_STRIP))
        .px(px(2.))
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(actions::icon("pin").size(px(12.)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .into_any_element()
}

/// The reserved strip under the text (default and comfortable densities): pin
/// badge, reactions, then the readers at the end. Kept even when empty so rows
/// never shift when reactions or readers appear.
pub(crate) fn row(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> AnyElement {
    let pin = pin_badge(item, false, env, cx);
    let reactions = reactions(item, id, env, cx);
    let receipts = receipts(item, id, false, env, cx);
    h_flex()
        .debug_selector(|| "row-strip".to_owned())
        .mt(px(2.))
        .min_h(px(STRIP))
        .gap(px(10.))
        .items_center()
        .children(pin)
        .children(reactions)
        .children(receipts)
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PinDisplay {
    None,
    Full,
    Icon,
}

/// Decides how to display any pin badge and how many leading reaction pills fit
/// on one compact header line alongside read receipts and (when not all fit) a
/// `+N` overflow control. When space is short, the pin badge gives way first
/// (collapsing from full text to icon-only with a tooltip) before reactions
/// collapse into `+N`.
fn fit_compact_status(
    avail: f32,
    pin: Option<(f32, f32)>,
    receipts_w: Option<f32>,
    chip_widths: &[f32],
    measure_more: impl FnMut(usize) -> f32,
) -> (PinDisplay, usize, bool) {
    let n = chip_widths.len();
    let all_chips_w: f32 = if n == 0 {
        0.
    } else {
        chip_widths.iter().sum::<f32>() + COMPACT_CHIP_GAP * (n - 1) as f32
    };
    if let Some((full_w, icon_w)) = pin {
        let mut full_total = full_w;
        if n > 0 {
            full_total += COMPACT_GROUP_GAP + all_chips_w;
        }
        if let Some(rw) = receipts_w {
            full_total += COMPACT_GROUP_GAP + rw;
        }
        if full_total <= avail {
            return (PinDisplay::Full, n, false);
        }
        let (shown, show_overflow) =
            fit_compact_reactions(avail, Some(icon_w), receipts_w, chip_widths, measure_more);
        return (PinDisplay::Icon, shown, show_overflow);
    }
    let (shown, show_overflow) =
        fit_compact_reactions(avail, None, receipts_w, chip_widths, measure_more);
    (PinDisplay::None, shown, show_overflow)
}

/// Decides how many leading reaction pills fit on one compact header line
/// alongside any pin badge, read receipts, and (when not all fit) a `+N`
/// overflow control. Returns `(shown_count, show_overflow)`.
fn fit_compact_reactions(
    avail: f32,
    pin_w: Option<f32>,
    receipts_w: Option<f32>,
    chip_widths: &[f32],
    mut measure_more: impl FnMut(usize) -> f32,
) -> (usize, bool) {
    let n = chip_widths.len();
    if n == 0 {
        return (0, false);
    }
    let pin_reserve = pin_w.map_or(0., |w| w + COMPACT_GROUP_GAP);
    let receipts_reserve = receipts_w.map_or(0., |w| w + COMPACT_GROUP_GAP);
    let budget = (avail - pin_reserve - receipts_reserve).max(0.);
    let all_w: f32 = chip_widths.iter().sum::<f32>() + COMPACT_CHIP_GAP * (n - 1) as f32;
    if all_w <= budget {
        return (n, false);
    }
    // Width of the first `k` chips plus the gap before `+N` (for `k = 0..n`).
    let mut prefix = Vec::with_capacity(n);
    let mut acc = 0.;
    for &w in &chip_widths[..n - 1] {
        prefix.push(acc);
        acc += w + COMPACT_CHIP_GAP;
    }
    prefix.push(acc);
    for shown in (0..n).rev() {
        let used_chips = prefix[shown];
        if used_chips > budget {
            continue;
        }
        if used_chips + measure_more(n - shown) <= budget {
            return (shown, true);
        }
    }
    (0, true)
}

#[derive(IntoElement)]
struct MoreReactionsTrigger {
    id: ElementId,
    hidden: usize,
    open: bool,
    interactive: bool,
}

impl Selectable for MoreReactionsTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for MoreReactionsTrigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let label = SharedString::from(format!("+{}", self.hidden));
        let pill = h_flex()
            .flex_none()
            .h(px(COMPACT_STRIP))
            .px(px(6.))
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(if self.open {
                theme.primary.opacity(0.42)
            } else {
                theme.border
            })
            .bg(if self.open {
                theme.muted
            } else {
                theme.background
            })
            .text_color(if self.open {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .text_size(px(11.))
            .line_height(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(theme.muted).text_color(theme.foreground))
            .child(label.clone());
        if !self.interactive {
            return pill.into_any_element();
        }
        pill.id(self.id)
            .debug_selector(|| "reaction-overflow".to_owned())
            .test_support()
            .role(Role::Button)
            .aria_label(t("timeline.moreReactions"))
            .test_text(label)
            .tooltip(move |window, cx| Tooltip::new(t("timeline.moreReactions")).build(window, cx))
            .into_any_element()
    }
}

fn more_reactions_popover(item: &TimelineItem, id: &str, shown: usize, env: &Env) -> AnyElement {
    let hidden = item.reactions.len().saturating_sub(shown);
    let rest: Vec<ReactionGroup> = item.reactions[shown..].to_vec();
    let (item, env, row_id) = (item.clone(), env.clone(), id.to_owned());
    Popover::new(SharedString::from(format!("{id}:more-reactions")))
        .anchor(Anchor::TopLeft)
        .trigger(MoreReactionsTrigger {
            id: SharedString::from(format!("{id}:more-reactions-trigger")).into(),
            hidden,
            open: false,
            interactive: true,
        })
        .content(move |_, _, cx| {
            let pills: Vec<AnyElement> = rest
                .iter()
                .map(|group| {
                    reaction_pill(group, &item, &format!("{row_id}:overflow"), false, &env, cx)
                })
                .collect();
            h_flex()
                .debug_selector(|| "reaction-overflow-popover".to_owned())
                .flex_wrap()
                .max_w(px(260.))
                .gap(px(6.))
                .children(pills)
        })
        .into_any_element()
}

/// Lays out compact inline status items (pin badge, single-line reactions that
/// fit plus `+N` popover for the rest, and read receipts) inside the width
/// remaining after the sender name and timestamp.
struct CompactInlineStatus {
    id: String,
    item: TimelineItem,
    env: Env,
    pin_full: Option<AnyElement>,
    pin_icon: Option<AnyElement>,
    chips: Vec<AnyElement>,
    receipts: Option<AnyElement>,
}

struct CompactInlineLayout {
    pin_full_size: Option<Size<Pixels>>,
    pin_icon_size: Option<Size<Pixels>>,
    receipts_size: Option<Size<Pixels>>,
    chip_sizes: Vec<Size<Pixels>>,
    all_hidden_more_w: Option<f32>,
}

struct CompactInlinePrepaint {
    drawn: Vec<AnyElement>,
    used_width: Pixels,
}

impl Element for CompactInlineStatus {
    type RequestLayoutState = CompactInlineLayout;
    type PrepaintState = CompactInlinePrepaint;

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
    ) -> (LayoutId, Self::RequestLayoutState) {
        let measure_space = size(
            AvailableSpace::MaxContent,
            AvailableSpace::Definite(px(COMPACT_STRIP)),
        );
        let pin_full_size = self
            .pin_full
            .as_mut()
            .map(|el| el.layout_as_root(measure_space, window, cx));
        let pin_icon_size = self
            .pin_icon
            .as_mut()
            .map(|el| el.layout_as_root(measure_space, window, cx));
        let receipts_size = self
            .receipts
            .as_mut()
            .map(|el| el.layout_as_root(measure_space, window, cx));
        let chip_sizes: Vec<Size<Pixels>> = self
            .chips
            .iter_mut()
            .map(|el| el.layout_as_root(measure_space, window, cx))
            .collect();
        let all_hidden_more_w = (!self.chips.is_empty()).then(|| {
            let hidden = self.chips.len();
            let mut probe = MoreReactionsTrigger {
                id: SharedString::from(format!("{}:more-probe-min:{hidden}", self.id)).into(),
                hidden,
                open: false,
                interactive: false,
            }
            .into_any_element();
            f32::from(probe.layout_as_root(measure_space, window, cx).width)
        });
        let reactions_min_w = all_hidden_more_w.map(|more_w| {
            let all_chips_w: f32 = chip_sizes.iter().map(|s| f32::from(s.width)).sum::<f32>()
                + COMPACT_CHIP_GAP * (chip_sizes.len() - 1) as f32;
            all_chips_w.min(more_w)
        });
        let min_w = compact_inline_min_width(
            pin_icon_size.map(|s| f32::from(s.width)),
            reactions_min_w,
            receipts_size.map(|s| f32::from(s.width)),
        );
        let mut style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: px(0.).into(),
            size: size(Length::Auto, px(COMPACT_STRIP).into()),
            min_size: size(px(min_w).into(), Length::Auto),
            align_self: Some(AlignSelf::Center),
            ..Default::default()
        };
        // Never makes the header line higher: status comes and goes.
        style.margin.top = px(-4.).into();
        style.margin.bottom = px(-4.).into();
        (
            window.request_layout(style, None, cx),
            CompactInlineLayout {
                pin_full_size,
                pin_icon_size,
                receipts_size,
                chip_sizes,
                all_hidden_more_w,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let measure_space = size(
            AvailableSpace::MaxContent,
            AvailableSpace::Definite(bounds.size.height),
        );
        let pin_sizes = layout.pin_full_size.zip(layout.pin_icon_size);
        let pin_widths =
            pin_sizes.map(|(full, icon)| (f32::from(full.width), f32::from(icon.width)));
        let receipts_size = layout.receipts_size;
        let chip_sizes = std::mem::take(&mut layout.chip_sizes);
        let chip_widths: Vec<f32> = chip_sizes.iter().map(|s| f32::from(s.width)).collect();

        let id = &self.id;
        let total_chips = chip_widths.len();
        let all_hidden_more_w = layout.all_hidden_more_w;
        let mut more_cache: Option<(usize, f32)> = None;
        let (pin_display, shown, show_overflow) = fit_compact_status(
            f32::from(bounds.size.width),
            pin_widths,
            receipts_size.map(|s| f32::from(s.width)),
            &chip_widths,
            |hidden| {
                if hidden == total_chips
                    && let Some(width) = all_hidden_more_w
                {
                    return width;
                }
                if let Some((cached, width)) = more_cache
                    && cached == hidden
                {
                    return width;
                }
                let mut probe = MoreReactionsTrigger {
                    id: SharedString::from(format!("{id}:more-probe:{hidden}")).into(),
                    hidden,
                    open: false,
                    interactive: false,
                }
                .into_any_element();
                let width = f32::from(probe.layout_as_root(measure_space, window, cx).width);
                more_cache = Some((hidden, width));
                width
            },
        );

        let center_y = |h: Pixels| bounds.origin.y + ((bounds.size.height - h) / 2.).max(px(0.));
        let mut drawn = Vec::with_capacity(
            usize::from(pin_display != PinDisplay::None)
                + shown
                + usize::from(show_overflow)
                + usize::from(self.receipts.is_some()),
        );
        let mut x = bounds.origin.x;
        let mut has_prev = false;

        let chosen_pin = match pin_display {
            PinDisplay::None => None,
            PinDisplay::Full => self.pin_full.take().zip(layout.pin_full_size),
            PinDisplay::Icon => self.pin_icon.take().zip(layout.pin_icon_size),
        };
        if let Some((mut pin, pin_size)) = chosen_pin {
            pin.prepaint_at(point(x, center_y(pin_size.height)), window, cx);
            x += pin_size.width;
            drawn.push(pin);
            has_prev = true;
        }

        if shown > 0 || show_overflow {
            if has_prev {
                x += px(COMPACT_GROUP_GAP);
            }
            for (ix, (mut chip, chip_size)) in self
                .chips
                .drain(..shown)
                .zip(chip_sizes.into_iter().take(shown))
                .enumerate()
            {
                if ix > 0 {
                    x += px(COMPACT_CHIP_GAP);
                }
                chip.prepaint_at(point(x, center_y(chip_size.height)), window, cx);
                x += chip_size.width;
                drawn.push(chip);
            }
            if show_overflow {
                if shown > 0 {
                    x += px(COMPACT_CHIP_GAP);
                }
                let mut more = more_reactions_popover(&self.item, &self.id, shown, &self.env);
                let more_size = more.layout_as_root(measure_space, window, cx);
                more.prepaint_at(point(x, center_y(more_size.height)), window, cx);
                x += more_size.width;
                drawn.push(more);
            }
            has_prev = true;
        }

        if let (Some(mut receipts), Some(receipts_size)) = (self.receipts.take(), receipts_size) {
            if has_prev {
                x += px(COMPACT_GROUP_GAP);
            }
            receipts.prepaint_at(point(x, center_y(receipts_size.height)), window, cx);
            x += receipts_size.width;
            drawn.push(receipts);
        }

        CompactInlinePrepaint {
            drawn,
            used_width: (x - bounds.origin.x).max(px(0.)),
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if prepaint.used_width > bounds.size.width {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for el in &mut prepaint.drawn {
                    el.paint(window, cx);
                }
            });
        } else {
            for el in &mut prepaint.drawn {
                el.paint(window, cx);
            }
        }
    }
}

/// Minimum width the compact inline status keeps using the measured widths of
/// its collapsed parts (icon-only pin badge, `+N` or all chips, and read
/// receipts) so `+N` and readers stay reachable inside narrow panes.
fn compact_inline_min_width(
    pin_icon_w: Option<f32>,
    reactions_min_w: Option<f32>,
    receipts_w: Option<f32>,
) -> f32 {
    let mut total = 0.0f32;
    let mut count = 0usize;
    for width in [pin_icon_w, reactions_min_w, receipts_w]
        .into_iter()
        .flatten()
    {
        if width > 0. {
            total += width;
            count += 1;
        }
    }
    if count == 0 {
        return 0.;
    }
    total + COMPACT_GROUP_GAP * (count - 1) as f32
}

/// Inline status on the header line (compact density): pin badge, reactions
/// and readers sit after the timestamp without changing the header's height or
/// adding a reserved row underneath. Takes `flex-basis: 0` (`flex-grow: 1`) so
/// the pin badge collapses to icon-only and extra reaction pills collapse into
/// `+N` before the sender's name shrinks, while keeping a measured floor so
/// the collapsed pin icon, `+N`, and readers stay reachable on tight headers.
pub(crate) fn inline(item: &TimelineItem, id: &str, env: &Env, cx: &mut App) -> Option<AnyElement> {
    let pin_full = pin_badge(item, true, env, cx).map(IntoElement::into_any_element);
    let pin_icon = pin_full.as_ref().map(|_| pin_icon_badge(id, cx));
    let chips: Vec<AnyElement> = if item.is_redacted {
        Vec::new()
    } else {
        item.reactions
            .iter()
            .map(|group| reaction_pill(group, item, id, true, env, cx))
            .collect()
    };
    let receipts = receipts(item, id, true, env, cx);
    if pin_full.is_none() && chips.is_empty() && receipts.is_none() {
        return None;
    }
    Some(
        CompactInlineStatus {
            id: id.to_owned(),
            item: item.clone(),
            env: env.clone(),
            pin_full,
            pin_icon,
            chips,
            receipts,
        }
        .into_any_element(),
    )
}

fn capped(count: u32) -> String {
    if count > 99 {
        String::from("99+")
    } else {
        count.to_string()
    }
}

/// "N replies · Name: excerpt" as the shipped chip words it.
fn summary_text(summary: &koushi_gpui_bridge::protocol::ThreadSummaryDto) -> String {
    let count = match summary.reply_count {
        // An anchored timeline knows the thread but not its size.
        0 => t("threads.open").to_string(),
        1 => t("timeline.threadReplyCountOne").to_string(),
        n => tf(
            "timeline.threadReplyCountMany",
            &[("count", &n.to_string())],
        )
        .to_string(),
    };
    let sender = summary.latest_sender.as_ref().map(|id| {
        summary
            .latest_sender_label
            .clone()
            .unwrap_or_else(|| id.clone())
    });
    let (template, values): (&str, Vec<(&str, String)>) =
        match (sender, summary.latest_body_preview.clone()) {
            (Some(sender), Some(preview)) => (
                "timeline.threadSummaryWithPreview",
                vec![("count", count), ("sender", sender), ("preview", preview)],
            ),
            (None, Some(preview)) => (
                "timeline.threadSummaryWithBody",
                vec![("count", count), ("preview", preview)],
            ),
            (Some(sender), None) => (
                "timeline.threadSummaryWithSender",
                vec![("count", count), ("sender", sender)],
            ),
            (None, None) => return count,
        };
    let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    tf(template, &values).to_string()
}

/// The thread pill under a thread's root, with when the latest reply came.
pub(crate) fn thread_summary(
    item: &TimelineItem,
    id: &str,
    env: &Env,
    cx: &App,
) -> Option<AnyElement> {
    let summary = item.thread_summary.as_ref()?;
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let theme = cx.theme();
    let text = summary_text(summary);
    // The latest reply stands somewhere in the translated line.
    let formulas = summary
        .latest_body_preview
        .as_deref()
        .and_then(|latest| text.rfind(latest))
        .map(|at| crate::preview::shifted(&summary.latest_preview_formulas, at))
        .unwrap_or_default();
    let (view, root) = (env.view.clone(), event_id.clone());
    let unread = summary.unread_count;
    let chip = h_flex()
        .id(SharedString::from(format!("{id}:thread")))
        .debug_selector(|| "thread-summary".to_owned())
        .test_support()
        .role(Role::Button)
        .aria_label(tf("timeline.openThreadSummary", &[("summary", &text)]))
        .relative()
        .mt(px(8.))
        .h(px(28.))
        .max_w(px(448.))
        .when(unread > 0, |this| this.mr(px(10.)))
        .px(px(10.))
        .gap(px(6.))
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .cursor_pointer()
        .hover(|s| {
            s.bg(theme.muted)
                .text_color(theme.foreground)
                .border_color(theme.primary.opacity(0.38))
        })
        .child(actions::icon("message-circle").size(px(13.)).flex_none())
        .child(
            crate::preview::line(&text, &formulas, 12., theme.muted_foreground)
                .flex_1()
                .min_w_0(),
        )
        .when(unread > 0, |this| {
            this.child(
                div()
                    .absolute()
                    .top(px(-7.))
                    .right(px(-9.))
                    .h(px(18.))
                    .min_w(px(18.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .rounded_bl(px(3.))
                    .border_2()
                    .border_color(theme.background)
                    .bg(theme.danger)
                    .text_color(theme.danger_foreground)
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .child(capped(unread)),
            )
        })
        .on_click(move |_, _, cx| {
            let root_event_id = root.clone();
            view.update(cx, |_, cx| cx.emit(RowEvent::OpenThread { root_event_id }));
        });
    let latest = summary.latest_timestamp_ms.map(|ms| {
        h_flex()
            .mt(px(4.))
            .gap(px(8.))
            .flex_wrap()
            .text_size(px(12.))
            .text_color(theme.muted_foreground)
            .child(t("timeline.latestReplyAt"))
            .child(crate::format::message_time(ms, true))
    });
    Some(
        v_flex()
            .items_start()
            .child(chip)
            .children(latest)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn more_reactions_text_is_in_every_catalogue() {
        crate::i18n::assert_in_every_catalogue("timeline.moreReactions");
    }

    #[test]
    fn compact_reaction_fit_accounts_for_pin_receipts_and_overflow_pill() {
        let more = |hidden: usize| if hidden < 10 { 28. } else { 34. };
        let chips = [38., 38., 38., 38., 38.];

        // All 5 chips fit when budget >= 5*38 + 4*4 = 206.
        assert_eq!(
            fit_compact_reactions(206., None, None, &chips, more),
            (5, false)
        );

        // 1px less collapses to 4 chips + `+1`: 4*38 + 4*4 + 28 = 196 <= 205.
        assert_eq!(
            fit_compact_reactions(205., None, None, &chips, more),
            (4, true)
        );

        // 111px inline budget with 18px reader (+6px gap = 24px reserved -> 87px left):
        // 3 chips (122px) don't fit; 2 chips + `+1` (112px) don't fit;
        // 1 chip + `+2` (38 + 4 + 28 = 70px <= 87px) fits.
        assert_eq!(
            fit_compact_reactions(111., None, Some(18.), &chips[..3], more),
            (1, true)
        );

        // Realistic English "Pinned message" badge (~107px) gives way to its ~16px
        // icon-only form when space is short so reactions and readers still fit.
        assert_eq!(
            fit_compact_status(114., Some((107., 16.)), Some(18.), &chips[..1], more),
            (PinDisplay::Icon, 1, false)
        );
        assert_eq!(
            fit_compact_status(114., Some((107., 16.)), Some(18.), &chips[..3], more),
            (PinDisplay::Icon, 0, true)
        );
        assert_eq!(
            fit_compact_status(116., Some((107., 16.)), Some(18.), &chips[..3], more),
            (PinDisplay::Icon, 1, true)
        );
        assert_eq!(
            fit_compact_status(74., Some((107., 16.)), Some(18.), &chips[..3], more),
            (PinDisplay::Icon, 0, true)
        );
        // With ample width (e.g. 800px pane), the full pin text stays visible.
        assert_eq!(
            fit_compact_status(320., Some((107., 16.)), Some(18.), &chips[..3], more),
            (PinDisplay::Full, 3, false)
        );
        // Measured floor sums the collapsed parts without an arbitrary 120px cap.
        assert_eq!(
            compact_inline_min_width(Some(16.), Some(28.), Some(18.)),
            74.
        );
        assert_eq!(
            compact_inline_min_width(Some(16.), Some(34.), Some(70.)),
            132.
        );

        // Empty reactions need no overflow button.
        assert_eq!(
            fit_compact_status(111., None, Some(18.), &[], more),
            (PinDisplay::None, 0, false)
        );
    }
}
