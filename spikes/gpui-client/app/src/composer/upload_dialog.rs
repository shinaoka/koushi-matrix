//! The staged files in a dialog that fills the window, as the shipped client
//! shows them: each picture large, how it is sent, its caption, and one button
//! that sends the files. The message draft underneath stays untouched.

use super::*;
use gpui_kit::component::{dialog::DialogId, WindowExt as _, scroll::ScrollableElement as _};

/// Clear of the window's own title bar with its buttons.
const TOP: f32 = 48.;
const EDGE: f32 = 16.;
const PADDING: f32 = 12.;
/// Without a picture the dialog is only as large as its fields.
const PLAIN_WIDTH: f32 = 560.;
const PICTURE_MIN: f32 = 180.;
const PICTURE_MAX: f32 = 480.;

/// The dialog's content; the composer owns everything it shows.
pub(super) struct UploadDialog {
    composer: WeakEntity<Composer>,
    id: Option<DialogId>,
    _subscriptions: Vec<Subscription>,
}

impl Render for UploadDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.composer
            .update(cx, |composer, cx| composer.upload_dialog(window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

fn is_ready_picture(item: &StagedUploadItem) -> bool {
    matches!(item.kind, StagedUploadKind::Image { .. })
        && matches!(item.preparation, StagedUploadPreparation::Ready { .. })
}

impl Composer {
    /// Opens the dialog when files are staged and closes it when they are
    /// gone: sent, cleared, or left behind with their room.
    pub(super) fn sync_upload_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.staged_items(cx).is_empty() {
            self.upload_dismissed = false;
            if let Some(dialog) = self.upload_dialog.take()
                && let Some(id) = dialog.read(cx).id
            {
                window.close_dialog_by_id(id, cx);
            }
            return;
        }
        if self.upload_dialog.is_some() || self.upload_dismissed {
            return;
        }
        let composer = cx.entity();
        let view = cx.new(|cx| UploadDialog {
            composer: composer.downgrade(),
            id: None,
            _subscriptions: vec![
                cx.observe(&composer, |_, _, cx| cx.notify()),
                cx.observe_release_in(
                    &composer,
                    window,
                    |this: &mut UploadDialog, _, window, cx| {
                        if let Some(id) = this.id.take() {
                            window.close_dialog_by_id(id, cx);
                        }
                    },
                ),
            ],
        });
        self.upload_dialog = Some(view.clone());
        // The composer may be in the middle of being built or drawn.
        window.defer(cx, move |window, cx| {
            let Some(composer) = view.read(cx).composer.upgrade() else {
                return;
            };
            if composer.read(cx).upload_dialog.as_ref() != Some(&view) {
                return;
            }
            let (content, weak) = (view.clone(), composer.downgrade());
            let id = window.open_dialog(cx, move |dialog, window, cx| {
                let viewport = window.viewport_size();
                let picture = weak.upgrade().is_some_and(|composer| {
                    composer
                        .read(cx)
                        .staged_items(cx)
                        .iter()
                        .any(is_ready_picture)
                });
                let width = f32::from(viewport.width) - 2. * EDGE;
                let height = px(f32::from(viewport.height) - TOP - EDGE);
                let weak = weak.clone();
                dialog
                    .w(px(if picture {
                        width
                    } else {
                        width.min(PLAIN_WIDTH)
                    }))
                    .when(picture, |dialog| dialog.h(height))
                    .max_h(height)
                    .p(px(PADDING))
                    .margin_top(px(TOP))
                    .overlay_closable(false)
                    .keyboard(true)
                    .title(t("upload.dialogTitle"))
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, _, cx| {
                        weak.update(cx, |composer, cx| composer.dismiss_uploads(cx))
                            .ok();
                        true
                    })
                    .child(content.clone())
            });
            view.update(cx, |view, _| view.id = Some(id));
            composer.update(cx, |composer, cx| composer.focus_first_caption(window, cx));
        });
    }

    fn focus_first_caption(&self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.staged_items(cx).into_iter().next();
        if let Some(view) = first.and_then(|item| self.staged.get(&item.staged_id)) {
            view.caption.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Formats the caption the keyboard is in, if it is in one.
    pub fn format_caption(
        &mut self,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let focused = self
            .staged
            .values()
            .map(|view| view.caption.clone())
            .find(|caption| caption.focus_handle(cx).is_focused(window));
        if let Some(caption) = &focused {
            self.format_in(caption, format, window, cx);
        }
        focused.is_some()
    }

    fn dismiss_uploads(&mut self, cx: &mut Context<Self>) {
        self.upload_dialog = None;
        self.upload_dismissed = true;
        self.clear_staged(cx);
    }

    fn can_send_staged(&self, cx: &App) -> bool {
        self.send_admitted(cx)
            && self.staging_pending == 0
            && !self.sending_staged
            && staged_uploads_are_sendable(&self.staged_items(cx))
    }

    pub(super) fn send_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Enter again while the files go out must not send them twice.
        if self.can_send_staged(cx) {
            self.submit_staged(window, cx);
        }
    }

    fn upload_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let items = self.staged_items(cx);
        let viewport = window.viewport_size();
        let picture = items.iter().any(is_ready_picture);
        let single = items.len() == 1;
        // The dialog's frame: its padding, title and the gap below that.
        let inner = f32::from(viewport.height) - TOP - EDGE - 2. * PADDING - 40.;
        let each = (f32::from(viewport.height) * 0.42).clamp(PICTURE_MIN, PICTURE_MAX);
        let cards: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let height = (!single).then_some(each);
                self.upload_card(index, item, single, height, window, cx)
            })
            .collect();
        let can_send = self.can_send_staged(cx);
        let danger = cx.theme().danger;
        let status = if let Some(notice) = &self.notice {
            Some((notice.clone(), danger))
        } else if !self.send_admitted(cx) {
            Some((t("composer.sendBlockedSecureBackup"), danger))
        } else if self.staging_pending > 0 {
            Some((t("upload.preparing"), cx.theme().muted_foreground))
        } else {
            None
        };
        let list = v_flex()
            .id("upload-list")
            .test_support()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap_2()
            .children(cards);
        v_flex()
            .id("upload-dialog")
            .test_support()
            .relative()
            .w_full()
            .map(|this| {
                if picture {
                    this.h(px(inner))
                } else {
                    this.max_h(px(inner))
                }
            })
            .gap_2()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_paths(paths.paths().to_vec(), false, cx);
            }))
            .child(if single && picture {
                list.into_any_element()
            } else {
                list.overflow_y_scrollbar().into_any_element()
            })
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .when_some(status, |this, (text, colour)| {
                                this.text_color(colour).child(text)
                            }),
                    )
                    .child(
                        Button::new("upload-send")
                            .primary()
                            .label(t("upload.sendAttachments"))
                            .disabled(!can_send)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.send_attachments(window, cx)
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// One file: its name, the picture, how it is sent, and its caption. A
    /// `height` of none gives the picture all the room that is left.
    fn upload_card(
        &self,
        index: usize,
        item: &StagedUploadItem,
        single: bool,
        height: Option<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let id = item.staged_id.clone();
        let is_picture = is_ready_picture(item);
        let icon = if matches!(item.kind, StagedUploadKind::Image { .. }) {
            "icons/image.svg"
        } else {
            "icons/file-text.svg"
        };
        let remove_id = id.clone();
        let head = h_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .items_center()
            .child(Icon::empty().path(icon).size_4().text_color(muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(item.filename.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::format::size(item.byte_count)),
            )
            .when(!single, |row| {
                row.child(
                    Button::new(("remove-attachment", index))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(t("composer.removeAttachment"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.remove_staged(&remove_id, cx)),
                        ),
                )
            });
        let picture = is_picture.then(|| self.upload_picture(index, item, height, window, cx));
        v_flex()
            .id(("staged", index))
            .test_support()
            .w_full()
            .map(|this| {
                if single && is_picture {
                    this.flex_1().min_h_0()
                } else {
                    this.flex_none()
                }
            })
            .gap(px(6.))
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(head)
            .children(picture)
            .children(self.upload_status(index, item, cx))
            .children(self.compression_choice_row(index, item, cx))
            .children(self.caption_editor(index, &id, cx))
            .into_any_element()
    }

    /// The picture, fitted into its area; a click shows its own size.
    fn upload_picture(
        &self,
        index: usize,
        item: &StagedUploadItem,
        height: Option<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let view = self.staged.get(&item.staged_id);
        let recompressing = matches!(
            item.preparation,
            StagedUploadPreparation::Ready {
                pending: Some(_),
                ..
            }
        );
        let actual = view.is_some_and(|view| view.actual_size);
        let content: AnyElement = match view.map(|view| &view.thumb) {
            Some(Thumb::Ready(image)) => {
                let picture = img(ImageSource::Render(image.clone()))
                    .debug_selector(|| "upload-picture".to_owned())
                    .when(recompressing, |this| this.opacity(0.45));
                if actual {
                    let size = image.size(0);
                    let scale = window.scale_factor();
                    div()
                        .id(("staged-actual", index))
                        .size_full()
                        .overflow_scroll()
                        .child(
                            picture
                                .flex_none()
                                .w(px(size.width.0 as f32 / scale))
                                .h(px(size.height.0 as f32 / scale)),
                        )
                        .into_any_element()
                } else {
                    picture
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                }
            }
            Some(Thumb::Failed) => Icon::empty()
                .path("icons/image-off.svg")
                .size_8()
                .text_color(theme.muted_foreground)
                .into_any_element(),
            _ => crate::ui::muted(t("upload.preparing"), cx).into_any_element(),
        };
        let id = item.staged_id.clone();
        div()
            .id(("staged-picture", index))
            .test_support()
            .role(Role::Button)
            .aria_label(t(if actual {
                "upload.previewFit"
            } else {
                "upload.previewActualSize"
            }))
            .relative()
            .w_full()
            .map(|this| match height {
                Some(height) => this.flex_none().h(px(height)),
                None => this.flex_1().min_h(px(PICTURE_MIN)),
            })
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(6.))
            // Shows where the picture is transparent.
            .bg(checkerboard(theme.border.opacity(0.6), 16.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(view) = this.staged.get_mut(&id) {
                    view.actual_size = !view.actual_size;
                    cx.notify();
                }
            }))
            .child(content)
            .when(recompressing, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .bg(theme.background)
                        .text_xs()
                        .child(t("upload.recompressing")),
                )
            })
            .into_any_element()
    }

    fn upload_status(
        &self,
        index: usize,
        item: &StagedUploadItem,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (kind, can_use_original) = match &item.preparation {
            StagedUploadPreparation::Preparing => {
                return Some(crate::ui::muted(t("upload.preparing"), cx).into_any_element());
            }
            StagedUploadPreparation::Failed {
                failure_kind,
                can_use_original,
            } => (failure_kind, *can_use_original),
            StagedUploadPreparation::Ready { .. } => return None,
        };
        let reason = match kind {
            MediaPreparationFailureKind::Empty => "upload.preparationFailure.empty",
            MediaPreparationFailureKind::Unsupported => "upload.preparationFailure.unsupported",
            MediaPreparationFailureKind::Decode => "upload.preparationFailure.decode",
            MediaPreparationFailureKind::Encode => "upload.preparationFailure.encode",
            MediaPreparationFailureKind::MissingPreparedBytes => {
                "upload.preparationFailure.missingPreparedBytes"
            }
        };
        let (retry_id, original_id) = (item.staged_id.clone(), item.staged_id.clone());
        Some(
            v_flex()
                .w_full()
                .flex_none()
                .gap_1()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(t("upload.preparationFailed"))
                .child(t(reason))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new(("staged-retry", index))
                                .small()
                                .label(t("upload.retryPreparation"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_staging(cx, |drafts, target| {
                                        drafts.retry_staged(target, retry_id.clone())
                                    })
                                })),
                        )
                        .when(can_use_original, |row| {
                            row.child(
                                Button::new(("staged-original", index))
                                    .small()
                                    .label(t("upload.useOriginal"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.with_staging(cx, |drafts, target| {
                                            drafts.use_original_staged(target, original_id.clone())
                                        })
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// Size and format an image is uploaded in, and what comes out of it. Core
    /// owns the selection and prepares each pair when it is first asked for.
    fn compression_choice_row(
        &self,
        index: usize,
        item: &StagedUploadItem,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        type F = StagedUploadFormatChoice;
        type R = StagedUploadResizeChoice;
        let StagedUploadPreparation::Ready {
            variants, selected, ..
        } = &item.preparation
        else {
            return None;
        };
        if !matches!(item.kind, StagedUploadKind::Image { .. }) {
            return None;
        }
        let selected = *selected;
        let row = h_flex()
            .id(("staged-choice", index))
            .w_full()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .items_center();
        let row = if item.mime_type == "image/gif" {
            row.child(crate::ui::muted(t("upload.gifAnimationPreserved"), cx))
        } else {
            let sizes = [
                (R::Original, "upload.resizeOriginal"),
                (R::Half, "upload.resizeHalf"),
                (R::Quarter, "upload.resizeQuarter"),
                (R::Eighth, "upload.resizeEighth"),
            ]
            .map(|(resize, label)| {
                let to = StagedUploadOutputSelection { resize, ..selected };
                (label, to)
            });
            let formats = [
                (F::Keep, "upload.formatKeep"),
                (F::Webp, "upload.formatWebp"),
                (F::Jpeg, "upload.formatJpeg"),
                (F::Png, "upload.formatPng"),
            ]
            .map(|(format, label)| {
                let to = StagedUploadOutputSelection { format, ..selected };
                (label, to)
            });
            let id = &item.staged_id;
            row.child(self.choice_group("upload.resizeChoice", index, id, selected, sizes, cx))
                .child(self.choice_group("upload.formatChoice", index, id, selected, formats, cx))
        };
        let result = variants
            .iter()
            .find(|v| v.resize == selected.resize && v.format_choice == selected.format)
            .map(|v| {
                let mut parts = Vec::new();
                if let (Some(w), Some(h)) = (v.width, v.height) {
                    parts.push(format!("{w} × {h}"));
                }
                parts.push(crate::format::size(v.byte_count));
                if v.savings_percent > 0 {
                    let percent = v.savings_percent.to_string();
                    parts.push(tf("upload.savings", &[("percent", percent.as_str())]).to_string());
                }
                parts.join(" · ")
            });
        Some(
            row.children(result.map(|text| crate::ui::muted(text, cx).ml_auto()))
                .into_any_element(),
        )
    }

    /// One bordered group of choices, the chosen one filled.
    fn choice_group(
        &self,
        name: &'static str,
        index: usize,
        staged_id: &str,
        selected: StagedUploadOutputSelection,
        options: [(&'static str, StagedUploadOutputSelection); 4],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        h_flex()
            .id((name, index))
            .role(Role::RadioGroup)
            .aria_label(t(name))
            .flex_none()
            .gap(px(2.))
            .p(px(2.))
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_xs()
            .child(
                div()
                    .px(px(6.))
                    .text_color(theme.muted_foreground)
                    .child(t(name)),
            )
            .children(options.map(|(label, to)| {
                let chosen = to == selected;
                let (click_id, key_id) = (staged_id.to_owned(), staged_id.to_owned());
                let choose = move |this: &mut Self, id: &str, cx: &mut Context<Self>| {
                    if !chosen {
                        this.with_staging(cx, |drafts, target| {
                            drafts.select_staged_output(target, id.to_owned(), to)
                        })
                    }
                };
                let hover = theme.accent;
                div()
                    .id((label, index))
                    .test_support()
                    .role(Role::RadioButton)
                    .aria_label(t(label))
                    .aria_selected(chosen)
                    .focusable()
                    .h(px(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .focus_visible(|style| style.border_1().border_color(theme.primary))
                    .map(|this| {
                        if chosen {
                            this.bg(theme.primary).text_color(theme.primary_foreground)
                        } else {
                            this.hover(move |style| style.bg(hover))
                        }
                    })
                    .child(t(label))
                    .on_click(cx.listener(move |this, _, _, cx| choose(this, &click_id, cx)))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            choose(this, &key_id, cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    /// The caption is written like a message: marks, math, emoji.
    fn caption_editor(
        &self,
        index: usize,
        staged_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let caption = self.staged.get(staged_id)?.caption.clone();
        let weak = cx.weak_entity();
        let theme = cx.theme().clone();
        Some(
            v_flex()
                .id(("caption", index))
                .w_full()
                .flex_none()
                .border_1()
                .border_color(theme.border)
                .rounded(px(8.))
                .bg(theme.background)
                .overflow_hidden()
                .child(
                    h_flex()
                        .w_full()
                        .min_h(px(34.))
                        .px_2()
                        .gap_1()
                        .items_center()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_color(theme.muted_foreground)
                        .children(self.format_buttons(index + 1, &caption, false, cx))
                        .child(self.math_chip(("caption-math", index), cx)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&caption)
                                    .appearance(false)
                                    .bordered(false)
                                    .on_paste(move |item, _, cx| {
                                        weak.update(cx, |this, cx| this.paste(item, cx))
                                            .unwrap_or(false)
                                    }),
                            ),
                        )
                        .child(div().flex_none().p_1().child(self.emoji_button(
                            index + 1,
                            &caption,
                            false,
                            cx,
                        ))),
                )
                .into_any_element(),
        )
    }
}
