//! The diagnostics dialog: the report Core writes, to save or copy for a bug
//! report. It holds no private data, which the note above it says.

use std::{ops::Range, rc::Rc};

use futures::channel::oneshot;
use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::diagnostics::{REPORT_FILE_NAME, save_report};

use crate::{i18n::t, store::Store};

const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " GPUI");
/// Long records continue on further lines of this many characters, since the
/// lines of a virtual list are equally high.
const LINE_CHARS: usize = 96;

pub struct Diagnostics {
    report: Option<Rc<Report>>,
    status: Option<&'static str>,
    saving: bool,
    scroll: UniformListScrollHandle,
}

struct Report {
    text: String,
    lines: Vec<Range<usize>>,
}

impl Report {
    fn new(text: String) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            let mut from = start;
            for (count, (at, _)) in line.char_indices().enumerate() {
                if count > 0 && count % LINE_CHARS == 0 {
                    lines.push(from..start + at);
                    from = start + at;
                }
            }
            lines.push(from..start + line.len());
            start += line.len() + 1;
        }
        Self { text, lines }
    }
}

pub fn open(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<Diagnostics> {
    let view = cx.new(|cx| Diagnostics::new(&store, cx));
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let width = (f32::from(window.viewport_size().width) - 48.).clamp(300., 680.);
        dialog
            .title(t("diagnostics.title"))
            .w(px(width))
            .on_ok(|_, _, _| false)
            .child(content.clone())
    });
    view
}

impl Diagnostics {
    fn new(store: &Entity<Store>, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = oneshot::channel();
        store
            .read(cx)
            .bridge()
            .diagnostics_report(VERSION.to_owned(), move |report| {
                // Closing the dialog early leaves nobody to read it.
                let _ = tx.send(report);
            });
        cx.spawn(async move |this, cx| {
            let Ok(report) = rx.await else { return };
            this.update(cx, |this, cx| {
                this.report = Some(Rc::new(Report::new(report)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            report: None,
            status: Some("diagnostics.collecting"),
            saving: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(report) = &self.report else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(report.text.clone()));
        if !self.saving {
            self.status = Some("diagnostics.copied");
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(report) = self.report.clone() else {
            return;
        };
        self.saving = true;
        self.status = Some("diagnostics.saving");
        cx.notify();
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let downloads = home.map(|home| home.join("Downloads")).unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&downloads, Some(REPORT_FILE_NAME));
        cx.spawn(async move |this, cx| {
            let status = match chosen.await {
                Ok(Ok(Some(path))) => match save_report(&path, &report.text) {
                    Ok(()) => Some("diagnostics.saved"),
                    Err(_) => Some("diagnostics.saveFailed"),
                },
                Ok(Err(_)) => Some("diagnostics.saveFailed"),
                // Dismissed.
                _ => None,
            };
            this.update(cx, |this, cx| {
                this.saving = false;
                this.status = status;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Diagnostics {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let height = (window.viewport_size().height - px(330.)).clamp(px(120.), px(520.));
        let ready = self.report.is_some();
        let saving = self.saving;
        let status = match (ready, self.status) {
            (true, Some("diagnostics.collecting")) => None,
            (_, status) => status,
        };
        let status_text = status.map(t);
        let note = h_flex()
            .items_start()
            .gap_2()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.primary.opacity(0.25))
            .bg(theme.primary.opacity(0.1))
            .text_xs()
            .child(
                Icon::empty()
                    .path("icons/shield-check.svg")
                    .size_4()
                    .flex_none()
                    .text_color(theme.primary),
            )
            .child(div().flex_1().min_w_0().child(t("diagnostics.privacyNote")));
        let lines = self.report.clone().map(|report| {
            div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "diagnostics-lines",
                        report.lines.len(),
                        move |range, _, _| {
                            range
                                .map(|ix| {
                                    let line = &report.text[report.lines[ix].clone()];
                                    div().whitespace_nowrap().child(line.to_owned())
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                    .track_scroll(&self.scroll)
                    .size_full(),
                )
                .vertical_scrollbar(&self.scroll)
        });
        v_flex()
            .gap_3()
            .child(note)
            .child(
                div()
                    .id("diagnostics-output")
                    .test_support()
                    .h(height)
                    .w_full()
                    .p(px(12.))
                    .overflow_hidden()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(11.))
                    .children(lines),
            )
            .child(
                div()
                    .id("diagnostics-status")
                    .test_support()
                    .h(px(18.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .when_some(status_text, |this, text| {
                        this.child(div().child(text.clone()).test_text(text))
                    }),
            )
            .child(
                h_flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("diagnostics-save")
                            .icon(Icon::empty().path("icons/download.svg"))
                            .label(t("diagnostics.save"))
                            .disabled(!ready || saving)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(
                        Button::new("diagnostics-copy")
                            .primary()
                            .icon(Icon::empty().path("icons/copy.svg"))
                            .label(t("diagnostics.copy"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Report;

    #[core::prelude::v1::test]
    fn long_records_are_folded_without_losing_or_splitting_a_character() {
        let long = "あ".repeat(200);
        let report = Report::new(format!("first\n\n{long}\nlast"));
        let lines: Vec<&str> = report
            .lines
            .iter()
            .map(|line| &report.text[line.clone()])
            .collect();
        assert_eq!(lines[..2], ["first", ""]);
        assert_eq!(lines[2..5].concat(), long);
        assert_eq!(lines[5..], ["last"]);
    }
}
