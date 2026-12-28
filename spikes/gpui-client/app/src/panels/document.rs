//! A Markdown attachment as a document in the side panel (`MarkdownDocumentPanel`
//! and `MarkdownDocumentDiffPanel`): a table of contents, the text, a reply that
//! quotes the section being read, and a comparison of two versions. Core
//! renders, extracts the quotable blocks and computes the diff; the view draws.

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::Button,
        h_flex,
        scroll::ScrollableElement as _,
        text::{TextView, TextViewState},
        v_flex,
    },
    *,
};
use koushi_gpui_bridge::documents::{
    Document, MarkdownDiffLineKind, MarkdownDocumentBlock, MarkdownDocumentDiff,
    format_markdown_block_quote,
};

use crate::{
    i18n::{t, tf},
    store::Store,
    theme::tokens,
    ui::note,
};

/// A section of a document the reader wants to answer, for the window to put
/// into the thread of the file's message.
pub struct QuoteReply {
    pub room_id: String,
    pub file_event_id: String,
    /// Set when the file itself was posted inside a thread.
    pub thread_root_event_id: Option<String>,
    /// The quote as Core formats it, ready for the composer.
    pub text: String,
}

struct QuoteHandler(Rc<dyn Fn(QuoteReply, &mut Window, &mut App)>);
impl Global for QuoteHandler {}

/// Registered by the window: what to do with a [`QuoteReply`]. Without it the
/// reply button is not offered.
pub fn set_quote_handler(
    cx: &mut App,
    handler: impl Fn(QuoteReply, &mut Window, &mut App) + 'static,
) {
    cx.set_global(QuoteHandler(Rc::new(handler)));
}

/// Hands a quote to the window; false when none is registered.
pub fn request_quote(quote: QuoteReply, window: &mut Window, cx: &mut App) -> bool {
    let Some(handler) = cx.try_global::<QuoteHandler>().map(|h| h.0.clone()) else {
        return false;
    };
    handler(quote, window, cx);
    true
}

// ── Table of contents ──────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Heading {
    pub level: u8,
    pub text: String,
    /// Byte range of the heading's line in the source, when it was found.
    pub source: Option<std::ops::Range<usize>>,
}

/// The h1 to h3 headings Core rendered (`<hN id="md-h<i>">`), each with its
/// line in the file. Core numbers every heading in order; the lines are found
/// by reading the file's `#` headings in the same order.
pub(crate) fn headings(html: &str, source: &str) -> Vec<Heading> {
    let lines = atx_lines(source);
    let mut next = 0;
    let mut found = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<h") {
        rest = &rest[at + 2..];
        let Some(level) = rest.chars().next().and_then(|c| c.to_digit(10)) else {
            continue;
        };
        let Some(open_end) = rest.find('>') else {
            break;
        };
        if !rest[1..open_end].contains("id=\"md-h") {
            continue;
        }
        let close = format!("</h{level}>");
        let Some(close_at) = rest.find(&close) else {
            break;
        };
        let text = plain(&rest[open_end + 1..close_at]);
        rest = &rest[close_at..];
        // The same heading in the file: the next `#` line that says it.
        let line = lines[next..]
            .iter()
            .position(|(_, line_text, _)| *line_text == text)
            .map(|offset| next + offset);
        if let Some(index) = line {
            next = index + 1;
        }
        if level <= 3 {
            found.push(Heading {
                level: level as u8,
                text,
                source: line.map(|index| lines[index].2.clone()),
            });
        }
    }
    found
}

/// `#` headings of `source` outside code fences: (level, text, line range).
fn atx_lines(source: &str) -> Vec<(u8, String, std::ops::Range<usize>)> {
    let mut lines = Vec::new();
    let mut fence = false;
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let range = start..start + line.trim_end_matches(['\n', '\r']).len();
        start += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if fence || level == 0 || level > 6 || line.len() - trimmed.len() > 3 {
            continue;
        }
        let Some(text) = trimmed[level..].strip_prefix([' ', '\t']) else {
            continue;
        };
        let text = text.trim().trim_end_matches('#').trim();
        lines.push((level as u8, plain(&strip_markup(text)), range));
    }
    lines
}

/// Emphasis and code marks of a heading line, which the rendered text lacks.
fn strip_markup(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect()
}

/// The text of an html fragment: tags dropped, entities read.
fn plain(html: &str) -> String {
    let mut text = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => text.push(c),
            _ => {}
        }
    }
    strip_markup(
        &text
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&"),
    )
    .trim()
    .to_owned()
}

/// The one block of the document that contains the selected text; `None` when
/// nothing is selected or it is in none or in several blocks.
pub(crate) fn selected_block<'a>(
    blocks: &'a [MarkdownDocumentBlock],
    selected: &str,
) -> Option<&'a MarkdownDocumentBlock> {
    let selected = selected.split_whitespace().collect::<Vec<_>>().join(" ");
    if selected.is_empty() {
        return None;
    }
    let mut hits = blocks
        .iter()
        .filter(|block| block.quote_text.contains(&selected));
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// Markdown by name, as the timeline row decides it; any other text is plain.
fn is_markdown_name(filename: &str) -> bool {
    let name = filename.to_ascii_lowercase();
    [".md", ".markdown", ".mdown"]
        .iter()
        .any(|e| name.ends_with(e))
}

/// Plain text keeps its own line breaks inside a code block whose fence is
/// longer than any backtick run in the text.
fn fenced(text: &str) -> String {
    let run = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((run + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

// ── The document ───────────────────────────────────────────────────────────

enum Load {
    Loading,
    /// Core's own message is the same whatever the reason, as in the shipped client.
    Failed,
    Ready(Loaded),
}

struct Loaded {
    text: Entity<TextViewState>,
    toc: Vec<Heading>,
    blocks: Vec<MarkdownDocumentBlock>,
    /// Repaints when the selection changes, which decides the reply button.
    _observe: Subscription,
}

pub struct DocumentPanel {
    room_id: String,
    event_id: String,
    filename: String,
    thread_root_event_id: Option<String>,
    load: Load,
    reply_hover: bool,
}

impl DocumentPanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        event_id: String,
        filename: String,
        thread_root_event_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = futures::channel::oneshot::channel();
        store
            .read(cx)
            .bridge()
            .fetch_document(room_id.clone(), event_id.clone(), move |result| {
                let _ = tx.send(result);
            });
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.load = match result {
                    Ok(Ok(document)) => Load::Ready(this.loaded(document, cx)),
                    Ok(Err(_)) | Err(_) => Load::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        Self {
            room_id,
            event_id,
            filename,
            thread_root_event_id,
            load: Load::Loading,
            reply_hover: false,
        }
    }

    fn loaded(&self, document: Document, cx: &mut Context<Self>) -> Loaded {
        if !is_markdown_name(&self.filename) {
            let source = fenced(&document.source);
            let text = cx.new(|cx| TextViewState::markdown(&source, cx));
            return Loaded {
                toc: Vec::new(),
                blocks: Vec::new(),
                _observe: cx.observe(&text, |_, _, cx| cx.notify()),
                text,
            };
        }
        let text = cx.new(|cx| TextViewState::markdown(&document.source, cx));
        Loaded {
            toc: headings(&document.rendered.formatted.html, &document.source),
            blocks: document.rendered.blocks,
            _observe: cx.observe(&text, |_, _, cx| cx.notify()),
            text,
        }
    }

    fn go_to(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let Load::Ready(loaded) = &self.load else {
            return;
        };
        loaded.text.update(cx, |state, cx| {
            if let Some(shown) = state.rendered_text().range_for_source(range) {
                let _ = state.reveal_range(shown.start..shown.start, cx);
            }
        });
    }

    fn reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Ready(loaded) = &self.load else {
            return;
        };
        let selected = loaded.text.read(cx).selected_text();
        let Some(block) = selected_block(&loaded.blocks, &selected) else {
            return;
        };
        let Some(text) =
            format_markdown_block_quote(&self.filename, &block.heading_path, &block.quote_text)
        else {
            return;
        };
        loaded
            .text
            .update(cx, |state, cx| state.clear_selection(cx));
        request_quote(
            QuoteReply {
                room_id: self.room_id.clone(),
                file_event_id: self.event_id.clone(),
                thread_root_event_id: self.thread_root_event_id.clone(),
                text,
            },
            window,
            cx,
        );
        cx.notify();
    }
}

impl Render for DocumentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
        // The text view drops its selection on press, which would remove the
        // button before its click; the reply is taken on the press, ahead of it.
        let root = v_flex()
            .id("document-panel")
            .debug_selector(|| "document-panel".to_owned())
            .size_full()
            .min_w_0()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if event.button == MouseButton::Left && this.reply_hover {
                    this.reply_hover = false;
                    this.reply(window, cx);
                    cx.stop_propagation();
                }
            }));
        let loaded = match &self.load {
            Load::Loading => return root.child(note(t("activity.loading"), cx)),
            Load::Failed => {
                return root.child(note(t("timeline.mediaTextPreviewFailed"), cx));
            }
            Load::Ready(loaded) => loaded,
        };
        let can_reply = cx.has_global::<QuoteHandler>()
            && selected_block(&loaded.blocks, &loaded.text.read(cx).selected_text()).is_some();
        let toc = (!loaded.toc.is_empty()).then(|| {
            div()
                .flex_none()
                .w_full()
                .debug_selector(|| "document-toc-frame".to_owned())
                .border_b_1()
                .border_color(border)
                .child(
                    v_flex()
                        .h_auto()
                        .w_full()
                        .max_h(rems(10.))
                        .overflow_y_scrollbar()
                        .id("document-toc")
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .pb_1()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(t("timeline.mediaDocumentContents")),
                        )
                        .children(loaded.toc.iter().enumerate().map(|(index, heading)| {
                            let range = heading.source.clone();
                            div()
                                .id(SharedString::from(format!("document-toc-{index}")))
                                .test_support()
                                .role(Role::Button)
                                .aria_label(heading.text.clone())
                                .w_full()
                                .min_w_0()
                                .py(px(2.))
                                .pl(px(12. * f32::from(heading.level - 1)))
                                .text_sm()
                                .truncate()
                                .cursor_pointer()
                                .when(range.is_none(), |this| this.text_color(muted))
                                .child(heading.text.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(range) = range.clone() {
                                        this.go_to(range, cx);
                                    }
                                }))
                        })),
                )
        });
        root.relative()
            .children(toc)
            .child(
                div().flex_1().min_h_0().w_full().px_3().py_3().child(
                    TextView::new(&loaded.text)
                        .scrollable(true)
                        .selectable(true),
                ),
            )
            .when(can_reply, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_2()
                        .right_3()
                        .id("document-reply-box")
                        .on_hover(
                            cx.listener(|this, hovered: &bool, _, _| this.reply_hover = *hovered),
                        )
                        .child(
                            Button::new("document-reply")
                                .small()
                                .icon(Icon::empty().path("icons/reply.svg"))
                                .label(t("timeline.mediaDocumentReply"))
                                .tooltip(t("timeline.mediaDocumentReplyBlock"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.reply(window, cx)),
                                ),
                        ),
                )
            })
    }
}

// ── The comparison ─────────────────────────────────────────────────────────

enum DiffLoad {
    Loading,
    Failed,
    Ready(MarkdownDocumentDiff),
}

pub struct DocumentDiffPanel {
    previous_version: u32,
    current_version: u32,
    load: DiffLoad,
}

impl DocumentDiffPanel {
    pub fn new(
        store: Entity<Store>,
        room_id: String,
        previous_event_id: String,
        previous_version: u32,
        current_event_id: String,
        current_version: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = futures::channel::oneshot::channel();
        store.read(cx).bridge().fetch_document_diff(
            room_id,
            previous_event_id,
            current_event_id,
            move |result| {
                let _ = tx.send(result);
            },
        );
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.load = match result {
                    Ok(Ok(diff)) => DiffLoad::Ready(diff),
                    _ => DiffLoad::Failed,
                };
                cx.notify();
            });
        })
        .detach();
        Self {
            previous_version,
            current_version,
            load: DiffLoad::Loading,
        }
    }
}

impl Render for DocumentDiffPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tokens = tokens(cx);
        let (success, danger): (Hsla, Hsla) = (rgb(tokens.success).into(), theme.danger);
        let mut summary = h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .child(div().min_w_0().font_weight(FontWeight::MEDIUM).child(tf(
                "timeline.mediaDocumentDiffVersions",
                &[
                    ("previousVersion", &self.previous_version.to_string()),
                    ("currentVersion", &self.current_version.to_string()),
                ],
            )));
        let mut body = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .id("document-diff-body");
        match &self.load {
            DiffLoad::Loading => {
                body = body.child(note(t("timeline.mediaDocumentDiffLoading"), cx));
            }
            DiffLoad::Failed => {
                body = body.child(
                    note(t("timeline.mediaDocumentDiffFailed"), cx).text_color(theme.danger),
                );
            }
            DiffLoad::Ready(diff) => {
                summary = summary.child(
                    h_flex()
                        .gap_1p5()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            div()
                                .text_color(success)
                                .child(format!("+{}", diff.added_lines)),
                        )
                        .child(
                            div()
                                .text_color(danger)
                                .child(format!("-{}", diff.removed_lines)),
                        ),
                );
                if diff.hunks.is_empty() {
                    body = body.child(note(t("timeline.mediaDocumentDiffEmpty"), cx));
                }
                for (hunk_index, hunk) in diff.hunks.iter().enumerate() {
                    let mut lines = v_flex()
                        .w_full()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone());
                    for (index, line) in hunk.lines.iter().enumerate() {
                        let (marker, tint) = match line.kind {
                            MarkdownDiffLineKind::Added => ("+", Some(success)),
                            MarkdownDiffLineKind::Removed => ("-", Some(danger)),
                            MarkdownDiffLineKind::Context => (" ", None),
                        };
                        let number = |n: Option<u32>| {
                            div()
                                .flex_none()
                                .w(rems(2.6))
                                .pr_1p5()
                                .text_right()
                                .text_color(rgb(tokens.faint))
                                .child(n.map(|n| n.to_string()).unwrap_or_default())
                        };
                        lines = lines.child(
                            h_flex()
                                .id(SharedString::from(format!("diff-{hunk_index}-{index}")))
                                .w_full()
                                .items_baseline()
                                .px_2()
                                .when_some(tint, |this, tint| this.bg(tint.opacity(0.14)))
                                .child(number(line.old_line))
                                .child(number(line.new_line))
                                .child(
                                    div()
                                        .flex_none()
                                        .w(rems(1.2))
                                        .text_center()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .when_some(tint, |this, tint| this.text_color(tint))
                                        .child(marker),
                                )
                                .child(div().flex_1().min_w_0().child(line.text.clone())),
                        );
                    }
                    body = body.child(
                        v_flex()
                            .w_full()
                            .flex_none()
                            .mb_2()
                            .border_y_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .w_full()
                                    .px_3()
                                    .py_1()
                                    .bg(theme.list_hover)
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .text_color(theme.muted_foreground)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_size(px(11.))
                                    .child(format!(
                                        "@@ -{},{} +{},{} @@",
                                        hunk.old_start,
                                        hunk.old_count,
                                        hunk.new_start,
                                        hunk.new_count
                                    )),
                            )
                            .child(lines),
                    );
                }
            }
        }
        v_flex()
            .id("document-diff")
            .size_full()
            .min_w_0()
            .child(summary)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    struct Pane(Entity<DocumentPanel>);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(420.)).h(px(480.)).child(self.0.clone())
        }
    }

    fn with_document(
        cx: &mut gpui_kit::TestAppContext,
        toc: Vec<Heading>,
        check: impl FnOnce(&mut gpui_kit::VisualTestContext),
    ) {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::Root;

        cx.update(gpui_kit::init);
        let (_, vcx) = cx.add_window_view(|window, cx| {
            let panel = cx.new(|cx| {
                let text = cx.new(|cx| TextViewState::markdown("# Title\n\nBody", cx));
                let observe = cx.observe(&text, |_, _, cx| cx.notify());
                DocumentPanel {
                    room_id: "!room:example.invalid".into(),
                    event_id: "$event".into(),
                    filename: "plan.md".into(),
                    thread_root_event_id: None,
                    load: Load::Ready(Loaded {
                        text,
                        toc,
                        blocks: Vec::new(),
                        _observe: observe,
                    }),
                    reply_hover: false,
                }
            });
            let pane = cx.new(|_| Pane(panel));
            Root::new(pane, window, cx)
        });
        let redraw = |vcx: &mut gpui_kit::VisualTestContext| {
            vcx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
            });
        };
        redraw(vcx);
        check(vcx);
    }

    #[gpui_kit::test]
    fn a_short_toc_keeps_its_natural_height(cx: &mut gpui_kit::TestAppContext) {
        let heading = Heading {
            level: 1,
            text: "Title".into(),
            source: None,
        };
        with_document(cx, vec![heading], |vcx| {
            let panel = vcx.debug_bounds("document-panel").expect("panel bounds");
            let frame = vcx
                .debug_bounds("document-toc-frame")
                .expect("toc frame bounds");
            assert!(
                frame.size.height <= px(80.),
                "a one-heading TOC should not stretch to 10rem: {frame:?}"
            );
            assert!(
                frame.top() >= panel.top() && frame.bottom() <= panel.bottom(),
                "toc frame {frame:?} is outside panel {panel:?}"
            );
        });
    }

    #[gpui_kit::test]
    fn a_long_toc_is_capped_inside_its_frame(cx: &mut gpui_kit::TestAppContext) {
        let toc: Vec<Heading> = (0..40)
            .map(|index| Heading {
                level: 1,
                text: format!("Heading {index}"),
                source: None,
            })
            .collect();
        with_document(cx, toc, |vcx| {
            let panel = vcx.debug_bounds("document-panel").expect("panel bounds");
            let frame = vcx
                .debug_bounds("document-toc-frame")
                .expect("toc frame bounds");
            assert!(
                frame.size.height <= px(162.),
                "long TOC frame should be capped at 10rem: {frame:?}"
            );
            assert!(
                frame.top() >= panel.top() && frame.bottom() <= panel.bottom(),
                "toc frame {frame:?} is outside panel {panel:?}"
            );
        });
    }

    #[core::prelude::v1::test]
    fn plain_text_is_fenced_beyond_its_own_backticks() {
        assert_eq!(super::fenced("a\nb\n"), "```\na\nb\n```");
        assert_eq!(super::fenced("x ```` y"), "`````\nx ```` y\n`````");
    }

    #[core::prelude::v1::test]
    fn only_markdown_names_are_documents() {
        assert!(super::is_markdown_name("Plan.MD"));
        assert!(super::is_markdown_name("a.markdown"));
        assert!(!super::is_markdown_name("notes.txt"));
        assert!(!super::is_markdown_name("md"));
    }

    use super::*;

    #[core::prelude::v1::test]
    fn headings_follow_core_numbering_and_find_their_lines() {
        let source = "# Title\n\n```\n# not a heading\n```\n\n## *Sub* part\n\n#### deep\n";
        let html = "<h1 id=\"md-h0\">Title</h1><h2 id=\"md-h1\"><em>Sub</em> part</h2><h4 id=\"md-h2\">deep</h4>";
        let found = headings(html, source);
        assert_eq!(found.len(), 2, "only h1 to h3");
        assert_eq!((found[0].level, found[0].text.as_str()), (1, "Title"));
        assert_eq!(&source[found[0].source.clone().unwrap()], "# Title");
        assert_eq!(&source[found[1].source.clone().unwrap()], "## *Sub* part");
    }

    #[core::prelude::v1::test]
    fn a_selection_names_one_block_or_none() {
        let block = |index, text: &str| MarkdownDocumentBlock {
            index,
            heading_path: Vec::new(),
            quote_text: text.to_owned(),
        };
        let blocks = [
            block(0, "Do the first thing."),
            block(1, "Do the second thing."),
        ];
        assert_eq!(selected_block(&blocks, "first  thing").unwrap().index, 0);
        assert!(
            selected_block(&blocks, "Do the").is_none(),
            "in both blocks"
        );
        assert!(selected_block(&blocks, "absent").is_none());
        assert!(selected_block(&blocks, "  ").is_none());
    }
}
