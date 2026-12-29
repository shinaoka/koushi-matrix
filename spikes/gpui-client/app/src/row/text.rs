//! Message text as the shipped timeline draws it: the same safe HTML, quote,
//! code block and formula look wherever a message-like text is shown.

use std::sync::{Arc, Mutex};

use gpui_kit::{
    component::{
        ActiveTheme as _, h_flex,
        text::{TextView, TextViewStyle},
        tooltip::Tooltip,
    },
    *,
};

use super::{actions, body, links};
use crate::{i18n::t, math, store::Store};

pub(crate) fn hex(colour: Hsla) -> u32 {
    let rgba: Rgba = colour.into();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    byte(rgba.r) << 16 | byte(rgba.g) << 8 | byte(rgba.b)
}

/// Untrusted formatted HTML drawn like a message: `size` is the text size in
/// pixels, `reveal_spoilers` shows what a sender hid. The caller passes Core's
/// HTML as it is; this makes it safe first.
pub(crate) fn message_text(
    id: &str,
    html: &str,
    reveal_spoilers: bool,
    size: f32,
    store: &Entity<Store>,
    cx: &App,
) -> TextView {
    let html = body::sanitize_html(html, reveal_spoilers);
    typeset(id, html, false, size, store, cx)
}

/// Typeset prepared HTML. Only the formatted timeline body needs bare links
/// added here; the plain timeline body already has anchors from Core's ranges.
pub(crate) fn typeset(
    id: &str,
    html: String,
    autolink: bool,
    size: f32,
    store: &Entity<Store>,
    cx: &App,
) -> TextView {
    typeset_with_code_actions(id, html, autolink, size, store, None, cx)
}

/// Like [`typeset`], also recording each code block's action bar bounds during
/// prepaint so a compact hover toolbar can stay clear of single-line code copy
/// buttons without hanging into the next row.
pub(crate) fn typeset_with_code_actions(
    id: &str,
    html: String,
    autolink: bool,
    size: f32,
    store: &Entity<Store>,
    code_actions: Option<Arc<Mutex<Vec<Bounds<Pixels>>>>>,
    cx: &App,
) -> TextView {
    let theme = cx.theme();
    let wrap = store
        .read(cx)
        .state()
        .settings
        .values
        .display
        .code_block_wrap;
    let html = body::mention_pills(&html, crate::theme::tokens(cx).pill);
    let html = math::formulas(&html, size, hex(theme.foreground));
    let html = if autolink {
        body::link_formatted_html(&html)
    } else {
        html
    };
    let mut code = StyleRefinement::default()
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .rounded(px(8.))
        .p(px(8.))
        .max_w(relative(1.));
    code.max_size.height = Some(px(320.).into());
    code.overflow.y = Some(Overflow::Scroll);
    code.overflow.x = Some(if wrap {
        Overflow::Visible
    } else {
        Overflow::Scroll
    });
    let quote = StyleRefinement::default()
        .bg(theme.muted)
        .border_color(theme.primary)
        .rounded(px(6.))
        .py(px(6.))
        .px(px(10.))
        .text_color(theme.muted_foreground);
    TextView::html(SharedString::from(format!("{id}:text")), html)
        .selectable(true)
        .style(TextViewStyle::default().code_block(code))
        .blockquote_style(quote)
        .code_block_actions(move |block, _, cx| {
            let code = block.code();
            let language = block.lang();
            let (muted, hover) = (cx.theme().muted_foreground, cx.theme().accent);
            let mut row = h_flex()
                .relative()
                .gap(px(6.))
                .items_center()
                .text_color(muted)
                .children(language.map(|l| div().text_size(px(11.)).child(l)))
                .child(
                    div()
                        .id(SharedString::from(format!("code-copy:{}", code.len())))
                        .debug_selector(|| "code-copy".to_owned())
                        .test_support()
                        .role(Role::Button)
                        .aria_label(t("timeline.copyCode"))
                        .tooltip(|window, cx| {
                            Tooltip::new(t("timeline.copyCode")).build(window, cx)
                        })
                        .cursor_pointer()
                        .p(px(4.))
                        .rounded(px(6.))
                        .hover(move |s| s.bg(hover))
                        .child(actions::icon("copy").size(px(14.)))
                        // Writes the reader's clipboard: only a click does that.
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()))
                        }),
                );
            if let Some(record) = code_actions.clone() {
                row = row.child(
                    canvas(
                        move |bounds, _, _| {
                            if let Ok(mut rects) = record.lock() {
                                rects.push(bounds);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                );
            }
            row
        })
        .image_source({
            let store = store.clone();
            move |uri| {
                if let Some(mxc) = uri.strip_prefix(body::EMOJI_SCHEME) {
                    let (store, mxc) = (store.clone(), mxc.to_owned());
                    return ImageSource::Custom(Arc::new(move |_, cx| {
                        crate::avatar::emoji_image(&store, &mxc, cx).map(Ok)
                    }));
                }
                math::source(uri).unwrap_or_else(|| ImageSource::Custom(Arc::new(|_, _| None)))
            }
        })
        .on_link_click({
            let store = store.clone();
            move |url, _, _, cx| {
                if links::open(url, &store, cx) {
                    return;
                }
                if body::is_openable(url) {
                    cx.open_url(url);
                }
            }
        })
}
