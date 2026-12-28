//! Small pieces the panels share.

use gpui_kit::{
    component::{
        ActiveTheme as _, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::{Scrollable, ScrollableElement as _},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::{
    protocol::{AppCommand, CoreCommand, EventNavigationMissingTargetPolicy},
    state::EventNavigationSource,
};

use crate::{i18n::tf, sidebar::dispatch, store::Store};

/// Sent by a main-pane view when its close button is pressed; the window then
/// drops the view, which tells Core it is closed.
pub struct Close;

/// The header of a main-pane view: icon and title, a close button at the end
/// (`.channel-header`: 62px, 20px sides, a line below, 20px bold title).
pub fn main_header(
    icon: &'static str,
    title: SharedString,
    close_id: &'static str,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .flex_none()
        .min_h(px(62.))
        .px(px(20.))
        .gap_3()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .items_center()
                .child(Icon::empty().path(icon).size_5())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(20.))
                        .font_weight(FontWeight::BOLD)
                        .child(title.clone()),
                ),
        )
        .child(
            Button::new(close_id)
                .ghost()
                .icon(Icon::empty().path("icons/x.svg"))
                .tooltip(tf("action.close", &[("title", &title)]))
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
}

/// One tab of a strip (`.tab`): a bold label over a 3px line that is brand
/// coloured while active.
pub fn tab(
    id: impl Into<ElementId>,
    label: SharedString,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .id(id)
        .test_support()
        .role(Role::Tab)
        .aria_selected(active)
        .aria_label(label.clone())
        .flex_none()
        .h(px(44.))
        .flex()
        .items_center()
        .px(px(2.))
        .border_b_3()
        .border_color(if active {
            theme.primary
        } else {
            transparent_black()
        })
        .text_color(if active {
            theme.foreground
        } else {
            theme.muted_foreground
        })
        .font_weight(FontWeight::BOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label)
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// The row of tabs under a header (`.tabs`).
pub fn tab_strip(label: SharedString, cx: &App) -> Stateful<Div> {
    h_flex()
        .id("tab-strip")
        .role(Role::TabList)
        .aria_label(label)
        .w_full()
        .flex_none()
        .min_h(px(44.))
        .px(px(20.))
        .gap_x(px(18.))
        // Long translations wrap onto a second line instead of leaving the pane.
        .flex_wrap()
        .items_end()
        .border_b_1()
        .border_color(cx.theme().border)
}

/// The scrolling body of a panel.
pub fn body(id: impl Into<ElementId>) -> Scrollable<Stateful<Div>> {
    let id = id.into();
    body_frame(id.clone()).overflow_y_scrollbar().id(id)
}

/// The scrolling body of a panel, tracked by a handle its caller keeps.
pub fn body_scrolled(
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
    build: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
) -> Div {
    let body = build(body_frame(id).overflow_y_scroll().track_scroll(scroll));
    div()
        .relative()
        .size_full()
        .min_w_0()
        .child(body)
        .vertical_scrollbar(scroll)
}

fn body_frame(id: impl Into<ElementId>) -> Stateful<Div> {
    v_flex().id(id).size_full().min_w_0().p_3().gap_4()
}

/// What Core expects for a jump from `source`; anything else is refused.
pub fn missing_policy(source: EventNavigationSource) -> EventNavigationMissingTargetPolicy {
    match source {
        EventNavigationSource::Activity | EventNavigationSource::Search => {
            EventNavigationMissingTargetPolicy::LiveFallback
        }
        _ => EventNavigationMissingTargetPolicy::Fail,
    }
}

/// Takes the timeline to a message. The panel covers the room on a narrow
/// window, so it closes there once the jump is sent.
pub fn jump(
    store: &Entity<Store>,
    room_id: String,
    event_id: String,
    source: EventNavigationSource,
    window: &Window,
    cx: &mut App,
) {
    // Core accepts one policy per source: a pinned or quoted message that is
    // gone is an error, a search or activity hit falls back to the live end.
    let missing_target_policy = missing_policy(source);
    dispatch(store, cx, "open the message", |request_id| {
        CoreCommand::App(AppCommand::NavigateToEvent {
            request_id,
            room_id,
            event_id,
            source,
            missing_target_policy,
        })
    });
    if narrow(window) {
        super::close(cx);
    }
}

/// The same threshold the window uses to put the right column over the room.
pub fn narrow(window: &Window) -> bool {
    window.viewport_size().width < px(960.) * (window.rem_size() / px(16.))
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use gpui_kit::component::{Root, Theme, scroll::ScrollbarMode};
    use gpui_kit::{Context, IntoElement, MouseButton, Render, TestAppContext, Window, point, px};

    struct LongBody {
        scroll: ScrollHandle,
    }

    impl Render for LongBody {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            body_scrolled("test-body", &self.scroll, |body| {
                body.children((0..40).map(|index| {
                    div()
                        .flex_none()
                        .h(px(40.))
                        .debug_selector(move || format!("body-row-{index}"))
                }))
            })
        }
    }

    struct PlainBody;

    impl Render for PlainBody {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            body("plain-body").children((0..40).map(|index| {
                div()
                    .flex_none()
                    .h(px(40.))
                    .debug_selector(move || format!("plain-row-{index}"))
            }))
        }
    }

    #[gpui_kit::test]
    fn a_plain_panel_body_has_a_scrollbar_that_drags(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let body = cx.new(|_| PlainBody);
            Root::new(body, window, cx)
        });
        let redraw = |vcx: &mut VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("plain panel body scrollbar overlay");
        let before = vcx.debug_bounds("plain-row-0").expect("first row");
        let start = point(overlay.right() - px(5.), overlay.top() + px(10.));
        let end = point(start.x, overlay.center().y);
        let left = MouseButton::Left;
        vcx.simulate_mouse_move(start, None, Modifiers::default());
        redraw(vcx);
        vcx.simulate_mouse_down(start, left, Modifiers::default());
        vcx.simulate_mouse_move(end, left, Modifiers::default());
        vcx.simulate_mouse_up(end, left, Modifiers::default());
        redraw(vcx);
        assert!(
            vcx.debug_bounds("plain-row-0")
                .is_none_or(|after| after.top() < before.top()),
            "dragging the scrollbar did not move the body"
        );
    }

    #[gpui_kit::test]
    fn a_panel_body_scrolls_by_its_scrollbar(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut view = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
            let body = cx.new(|_| LongBody {
                scroll: ScrollHandle::new(),
            });
            view = Some(body.clone());
            Root::new(body, window, cx)
        });
        let view = view.unwrap();
        let redraw = |vcx: &mut VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        vcx.run_until_parked();
        redraw(vcx);
        let overlay = vcx
            .debug_bounds("scrollbar-overlay")
            .expect("panel body scrollbar overlay");
        let before_row = vcx.debug_bounds("body-row-0").expect("first body row");
        let before = vcx.read(|cx| view.read(cx).scroll.offset().y);
        let start = point(overlay.right() - px(5.), overlay.top() + px(10.));
        let end = point(start.x, overlay.center().y);
        let left = MouseButton::Left;
        vcx.simulate_mouse_move(start, None, Modifiers::default());
        redraw(vcx);
        vcx.simulate_mouse_down(start, left, Modifiers::default());
        vcx.simulate_mouse_move(end, left, Modifiers::default());
        vcx.simulate_mouse_up(end, left, Modifiers::default());
        redraw(vcx);
        assert!(vcx.read(|cx| view.read(cx).scroll.offset().y) < before);
        assert!(
            vcx.debug_bounds("body-row-0")
                .is_none_or(|after| after.top() < before_row.top()),
            "dragging the scrollbar did not move the body content"
        );
    }

    #[core::prelude::v1::test]
    fn pinned_jumps_fail_on_a_missing_target_and_search_falls_back() {
        assert_eq!(
            missing_policy(EventNavigationSource::Pinned),
            EventNavigationMissingTargetPolicy::Fail
        );
        for source in [
            EventNavigationSource::Search,
            EventNavigationSource::Activity,
        ] {
            assert_eq!(
                missing_policy(source),
                EventNavigationMissingTargetPolicy::LiveFallback
            );
        }
    }
}
