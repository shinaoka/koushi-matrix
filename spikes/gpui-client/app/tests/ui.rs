//! A list row fills its list, whatever it holds.

extern crate gpui_kit as gpui;

use std::rc::Rc;

use gpui_kit::{
    AppContext as _, Bounds, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, Styled as _, TestAppContext, Window,
    component::{Root, h_flex, v_flex, v_virtual_list},
    div, px, size,
};
use koushi_gpui_client::ui;

const WIDTH: f32 = 240.;
const NAMES: [&str; 2] = [
    "A",
    "A room name that is far too long for the narrow column it has to be shown in",
];

struct Column;

impl Render for Column {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sizes = Rc::new(vec![size(px(0.), px(32.)); NAMES.len()]);
        div().w(px(WIDTH)).h(px(200.)).child(v_virtual_list(
            cx.entity(),
            "rows",
            sizes,
            |_, range, _, cx| {
                range
                    .map(|ix| {
                        ui::list_row(("row", ix), false, cx)
                            .debug_selector(move || format!("row-{ix}"))
                            .child(
                                ui::label(NAMES[ix]).debug_selector(move || format!("label-{ix}")),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(20.))
                                    .debug_selector(move || format!("end-{ix}")),
                            )
                    })
                    .collect::<Vec<_>>()
            },
        ))
    }
}

#[gpui::test]
fn rows_fill_the_list_and_keep_their_trailing_part(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let column = cx.new(|_| Column);
        Root::new(column, window, cx)
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    let mut bounds = |name: &'static str| -> Bounds<Pixels> {
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} is not drawn"))
    };
    for (row, label, end) in [("row-0", "label-0", "end-0"), ("row-1", "label-1", "end-1")] {
        let (row, label, end) = (bounds(row), bounds(label), bounds(end));
        assert_eq!(row.size.width, px(WIDTH));
        assert_eq!(end.right(), row.right() - px(8.), "at the right edge");
        assert_eq!(end.size.width, px(20.), "never squeezed");
        assert!(label.right() <= end.left(), "the name gives way");
    }
}

/// A message row as the timeline builds it: an avatar, then a column.
struct Picture(f32);

impl Render for Picture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let column = v_flex().min_w_0().gap_1().child(ui::picture_frame(
            400.,
            200.,
            div().size_full().debug_selector(|| "picture".into()),
        ));
        div().w(px(self.0)).child(
            h_flex()
                .w_full()
                .items_start()
                .debug_selector(|| "row".into())
                .child(div().w(px(40.)).h(px(10.)).flex_none())
                .child(v_flex().flex_1().min_w_0().child(column)),
        )
    }
}

fn picture_in(width: f32, cx: &mut TestAppContext) -> (Bounds<Pixels>, Bounds<Pixels>) {
    cx.update(gpui_kit::init);
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let picture = cx.new(|_| Picture(width));
        Root::new(picture, window, cx)
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    (
        cx.debug_bounds("row").unwrap(),
        cx.debug_bounds("picture").unwrap(),
    )
}

#[gpui::test]
fn a_picture_wider_than_its_column_leaves_no_empty_space(cx: &mut TestAppContext) {
    let (row, picture) = picture_in(240., cx);
    assert_eq!(picture.size, size(px(200.), px(100.)));
    assert_eq!(row.size.height, px(100.));
}

#[gpui::test]
fn a_picture_keeps_its_size_where_there_is_room(cx: &mut TestAppContext) {
    let (row, picture) = picture_in(700., cx);
    assert_eq!(picture.size, size(px(400.), px(200.)));
    assert_eq!(row.size.height, px(200.));
}
