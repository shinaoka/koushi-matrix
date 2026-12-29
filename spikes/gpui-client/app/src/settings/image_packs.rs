//! Custom emoji and sticker packs: the personal pack and the packs of a room.
//! Core owns the packs and validates every change; this page lists what Core
//! holds, sends the add, rename, remove, create and delete commands, and shows
//! Core's verdict. Each image shows its thumbnail, asked of Core only while the
//! row is drawn. A pack exports as MSC2545 JSON (shown, with a copy button) and
//! JSON pasted into the import box becomes a pack or replaces its entries.

use gpui_kit::{
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState, TextareaState},
        scroll::ScrollableElement as _,
        select::{Select, SelectEvent, SelectItem, SelectState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    protocol::{
        AccountCommand, AccountEvent, CoreCommand, CoreEvent, ImagePackImageSource,
        ImagePacksRequest,
    },
    state::{
        ImagePack, ImagePackScope, ImagePackUsage, ImagePacksFailureKind, ImagePacksLoadState,
        ImagePacksOperationState, RoomSummary, normalize_cjk_search_text, normalize_shortcode,
        validate_mxc_uri,
    },
};

use super::ui;
use crate::{
    i18n::t,
    store::{Store, StoreEvent},
};

/// Larger files are refused before reading them into memory.
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

/// One of the two scopes a pack can have, as a choice of the scope select.
#[derive(Clone)]
struct ScopeChoice(usize);

impl SelectItem for ScopeChoice {
    type Value = usize;

    fn title(&self) -> SharedString {
        t(if self.0 == 0 {
            "imagePacks.scopeAccount"
        } else {
            "imagePacks.scopeRoom"
        })
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

fn room_choices<'a>(
    rooms: impl IntoIterator<Item = &'a RoomSummary>,
    filter: &str,
) -> Vec<(String, String)> {
    let filter = normalize_cjk_search_text(filter);
    rooms
        .into_iter()
        .filter(|room| {
            !filter.is_empty() && normalize_cjk_search_text(&room.display_label).contains(&filter)
        })
        .take(6)
        .map(|room| (room.room_id.clone(), room.display_label.clone()))
        .collect()
}

pub struct ImagePacksSection {
    scope_select: Entity<SelectState<Vec<ScopeChoice>>>,
    store: Entity<Store>,
    room_scope: bool,
    room: Option<String>,
    room_filter: Entity<InputState>,
    state_key: Entity<InputState>,
    pack_name: Entity<InputState>,
    shortcode: Entity<InputState>,
    body: Entity<InputState>,
    mxc: Entity<InputState>,
    rename: Entity<InputState>,
    emoticon: bool,
    sticker: bool,
    file: Option<(String, &'static str, Vec<u8>)>,
    problem: Option<ImagePacksFailureKind>,
    file_problem: bool,
    /// The last pack Core exported, as canonical JSON.
    exported: Option<(ImagePackScope, String)>,
    import_json: Entity<TextareaState>,
    import_replace: bool,
    placeholder_language: &'static str,
    loaded: bool,
    _subscriptions: Vec<Subscription>,
}

fn usage(emoticon: bool, sticker: bool) -> Vec<ImagePackUsage> {
    let mut out = Vec::new();
    if emoticon {
        out.push(ImagePackUsage::Emoticon);
    }
    if sticker {
        out.push(ImagePackUsage::Sticker);
    }
    out
}

fn failure_id(kind: ImagePacksFailureKind) -> &'static str {
    use ImagePacksFailureKind as K;
    match kind {
        K::InvalidShortcode => "imagePacks.errorInvalidShortcode",
        K::ShortcodeAlreadyExists => "imagePacks.errorDuplicateShortcode",
        K::PackAlreadyExists => "imagePacks.errorPackAlreadyExists",
        K::InvalidMxcUri => "imagePacks.errorInvalidMxc",
        K::InvalidImportJson => "imagePacks.errorInvalidJson",
        K::InvalidImage => "imagePacks.errorInvalidImage",
        K::PackNotFound | K::ImageNotFound => "imagePacks.errorNotFound",
        K::Forbidden => "imagePacks.errorForbidden",
        K::Network => "imagePacks.errorNetwork",
        _ => "imagePacks.errorGeneric",
    }
}

impl ImagePacksSection {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        let filter = ui::text_input("imagePacks.roomSelectLabel", window, cx);
        let filter_typing = cx.observe(&filter, |_, _, cx| cx.notify());
        let events = cx.subscribe(&store, |this, _, event, cx| {
            if let StoreEvent::Core(CoreEvent::Account(AccountEvent::ImagePackExported {
                scope,
                json,
                ..
            })) = event
            {
                this.exported = Some((scope.clone(), json.clone()));
                cx.notify();
            }
        });
        let import_json = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(t("imagePacks.importJsonPlaceholder"))
        });
        let import_typing = cx.observe(&import_json, |_, _, cx| cx.notify());
        let scope_select = cx.new(|cx| {
            SelectState::new(
                vec![ScopeChoice(0), ScopeChoice(1)],
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let scope_chosen = cx.subscribe(&scope_select, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(index)) = event {
                this.room_scope = *index == 1;
                this.problem = None;
                cx.notify();
            }
        });
        Self {
            scope_select,
            import_json,
            import_replace: false,
            placeholder_language: crate::i18n::language_tag(),
            exported: None,
            room_filter: filter,
            state_key: ui::text_input("imagePacks.stateKeyPlaceholder", window, cx),
            pack_name: ui::text_input("imagePacks.displayNamePlaceholder", window, cx),
            shortcode: ui::text_input("imagePacks.shortcodePlaceholder", window, cx),
            body: ui::text_input("imagePacks.bodyPlaceholder", window, cx),
            mxc: ui::text_input("imagePacks.imageMxcPlaceholder", window, cx),
            rename: ui::text_input("imagePacks.renameShortcodeLabel", window, cx),
            store,
            room_scope: false,
            room: None,
            emoticon: true,
            sticker: true,
            file: None,
            problem: None,
            file_problem: false,
            loaded: false,
            _subscriptions: vec![observe, filter_typing, events, import_typing, scope_chosen],
        }
    }

    /// Reads the packs once the page is first shown.
    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.loaded, true) {
            self.request(
                ImagePacksRequest::List { room_id: None },
                "imagePacks.refresh",
                cx,
            );
        }
    }

    fn request(&self, request: ImagePacksRequest, action: &str, cx: &mut Context<Self>) {
        ui::send(&self.store, cx, t(action), |request_id| {
            CoreCommand::Account(AccountCommand::ImagePacks {
                request_id,
                request,
            })
        });
    }

    fn scope(&self, cx: &App) -> Option<ImagePackScope> {
        if !self.room_scope {
            return Some(ImagePackScope::Account);
        }
        let state_key = self.state_key.read(cx).value().trim().to_owned();
        self.room.clone().map(|room_id| ImagePackScope::Room {
            room_id,
            state_key,
        })
    }

    fn packs(&self, cx: &App) -> Vec<ImagePack> {
        let state = &self.store.read(cx).state().image_packs;
        if self.room_scope {
            self.room
                .as_ref()
                .and_then(|room| state.room_packs.get(room))
                .cloned()
                .unwrap_or_default()
        } else {
            state.account_pack.iter().cloned().collect()
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else { return };
        let name = ui::take(&self.pack_name, window, cx);
        self.request(
            ImagePacksRequest::CreatePack {
                scope,
                display_name: name.trim().to_owned(),
                attribution: None,
                usage: usage(self.emoticon, self.sticker),
            },
            "imagePacks.createButton",
            cx,
        );
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_problem = false;
        crate::picture::choose(window, cx, |this, picture, cx| {
            // A pack image is held to a smaller size than an avatar.
            let loaded = picture
                .filter(|p| p.bytes.len() as u64 <= MAX_IMAGE_BYTES)
                .and_then(|p| {
                    let mime = match p.mime_type.as_str() {
                        "image/png" => "image/png",
                        "image/jpeg" => "image/jpeg",
                        "image/gif" => "image/gif",
                        "image/webp" => "image/webp",
                        _ => return None,
                    };
                    Some((p.name, mime, p.bytes))
                });
            this.file_problem = loaded.is_none();
            if loaded.is_some() {
                this.file = loaded;
            }
            cx.notify();
        });
    }

    fn add_image(&mut self, scope: ImagePackScope, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.shortcode.read(cx).value().to_string();
        let shortcode = match normalize_shortcode(&code) {
            Ok(code) => code,
            Err(kind) => {
                self.problem = Some(kind);
                cx.notify();
                return;
            }
        };
        let mxc = self.mxc.read(cx).value().trim().to_owned();
        let source = if let Some((filename, mime, bytes)) = self.file.take() {
            ImagePackImageSource::Upload {
                filename,
                mime_type: mime.to_owned(),
                bytes,
                width: None,
                height: None,
            }
        } else if !mxc.is_empty() {
            match validate_mxc_uri(&mxc) {
                Ok(url) => ImagePackImageSource::Mxc { url, info: None },
                Err(kind) => {
                    self.problem = Some(kind);
                    cx.notify();
                    return;
                }
            }
        } else {
            self.problem = Some(ImagePacksFailureKind::InvalidImage);
            cx.notify();
            return;
        };
        self.problem = None;
        let body = ui::take(&self.body, window, cx);
        ui::take(&self.shortcode, window, cx);
        ui::take(&self.mxc, window, cx);
        self.request(
            ImagePacksRequest::AddImage {
                scope,
                shortcode,
                body: Some(body.trim().to_owned()).filter(|b| !b.is_empty()),
                usage: usage(self.emoticon, self.sticker),
                source,
            },
            "imagePacks.addImageButton",
            cx,
        );
    }

    fn import_pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else { return };
        let json = self.import_json.read(cx).value().to_string();
        if json.trim().is_empty() {
            return;
        }
        let replace = self.import_replace;
        self.import_json
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.request(
            ImagePacksRequest::ImportPack {
                scope,
                json,
                replace,
            },
            "imagePacks.importButton",
            cx,
        );
    }

    fn rename_image(
        &mut self,
        scope: ImagePackScope,
        old: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = self.rename.read(cx).value().to_string();
        match normalize_shortcode(&new) {
            Ok(new_shortcode) => {
                self.problem = None;
                ui::take(&self.rename, window, cx);
                self.request(
                    ImagePacksRequest::SetShortcode {
                        scope,
                        old_shortcode: old,
                        new_shortcode,
                    },
                    "imagePacks.renameShortcodeButton",
                    cx,
                );
            }
            Err(kind) => {
                self.problem = Some(kind);
                cx.notify();
            }
        }
    }

    fn status(&self, cx: &App) -> Option<(SharedString, bool)> {
        let state = &self.store.read(cx).state().image_packs;
        match (state.operation, state.load) {
            (ImagePacksOperationState::Working { .. }, _) => Some((t("imagePacks.working"), false)),
            (ImagePacksOperationState::Failed { failure_kind, .. }, _) => {
                Some((t(failure_id(failure_kind)), true))
            }
            (_, ImagePacksLoadState::Loading { .. }) => Some((t("imagePacks.loading"), false)),
            (_, ImagePacksLoadState::Failed { .. }) => Some((t("imagePacks.loadFailed"), true)),
            (ImagePacksOperationState::Succeeded { .. }, _) => Some((t("imagePacks.saved"), false)),
            _ => None,
        }
    }

    fn usage_switches(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let (emoticon, sticker) = (self.emoticon, self.sticker);
        let this = cx.entity();
        let other = this.clone();
        v_flex()
            .gap_1()
            .child(ui::switch_row_when(
                (id, 0usize),
                t("imagePacks.usageEmoticon"),
                None,
                emoticon,
                false,
                move |value, _, cx| {
                    this.update(cx, |this, cx| {
                        this.emoticon = value;
                        cx.notify();
                    })
                },
                cx,
            ))
            .child(ui::switch_row_when(
                (id, 1usize),
                t("imagePacks.usageSticker"),
                None,
                sticker,
                false,
                move |value, _, cx| {
                    other.update(cx, |this, cx| {
                        this.sticker = value;
                        cx.notify();
                    })
                },
                cx,
            ))
    }

    fn room_picker(&self, cx: &mut Context<Self>) -> Div {
        let has_rooms = !self.store.read(cx).state().rooms.is_empty();
        let rooms = room_choices(
            &self.store.read(cx).state().rooms,
            &self.room_filter.read(cx).value(),
        );
        let chosen = self.room.as_ref().and_then(|id| {
            self.store
                .read(cx)
                .state()
                .rooms
                .iter()
                .find(|r| &r.room_id == id)
                .map(|r| r.display_label.clone())
        });
        v_flex()
            .gap_1()
            .child(ui::labelled(
                t("imagePacks.roomSelectLabel"),
                &self.room_filter,
                false,
            ))
            .when_some(chosen, |this, name| {
                this.child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name))
            })
            .children(rooms.into_iter().enumerate().map(|(i, (room_id, name))| {
                crate::ui::list_row(("image-pack-room", i), false, cx)
                    .test_support()
                    .child(crate::ui::label(name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.room = Some(room_id.clone());
                        this.room_filter
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.request(
                            ImagePacksRequest::LoadRoomPacks {
                                room_id: room_id.clone(),
                            },
                            "imagePacks.refresh",
                            cx,
                        );
                    }))
            }))
            .when(has_rooms, |this| {
                let label = t("imagePacks.stateKeyLabel");
                this.child(
                    v_flex()
                        .id("image-pack-state-key")
                        .test_support()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(label.clone())
                                .test_text(label),
                        )
                        .child(Input::new(&self.state_key)),
                )
            })
    }

    fn pack_view(&self, index: usize, pack: ImagePack, cx: &mut Context<Self>) -> Div {
        let scope = pack.scope.clone();
        let title = pack
            .pack
            .display_name
            .clone()
            .filter(|n| !n.is_empty())
            .map(SharedString::from)
            .unwrap_or_else(|| t("emoji.customPackPersonal"));
        let delete_scope = scope.clone();
        let export_scope = scope.clone();
        let add_scope = scope.clone();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        Button::new(("image-pack-export", index))
                            .small()
                            .label(t("imagePacks.exportPack"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request(
                                    ImagePacksRequest::ExportPack {
                                        scope: export_scope.clone(),
                                    },
                                    "imagePacks.exportPack",
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(("image-pack-delete", index))
                            .small()
                            .danger()
                            .label(t("imagePacks.deletePack"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let scope = delete_scope.clone();
                                let this = cx.entity();
                                ui::confirm(
                                    window,
                                    cx,
                                    t("imagePacks.deletePack"),
                                    t("imagePacks.deletePack"),
                                    t("imagePacks.deletePack"),
                                    move |_, cx| {
                                        let scope = scope.clone();
                                        this.update(cx, |this, cx| {
                                            this.request(
                                                ImagePacksRequest::DeletePack { scope },
                                                "imagePacks.deletePack",
                                                cx,
                                            )
                                        })
                                    },
                                );
                            })),
                    ),
            )
            .when(pack.images.is_empty(), |this| {
                this.child(crate::ui::muted(t("imagePacks.packEmpty"), cx))
            })
            .when(!pack.images.is_empty(), |this| {
                this.child(ui::labelled(
                    t("imagePacks.renameShortcodeLabel"),
                    &self.rename,
                    false,
                ))
            })
            .children(pack.images.iter().enumerate().map(|(i, (code, image))| {
                let (remove_scope, rename_scope) = (scope.clone(), scope.clone());
                let (remove_code, rename_code) = (code.clone(), code.clone());
                let detail = image
                    .body
                    .clone()
                    .filter(|b| !b.is_empty())
                    .unwrap_or_default();
                // Core makes the thumbnail; it is asked for only while this
                // row is drawn.
                let thumbnail = crate::avatar::emoji_image(&self.store, &image.url, cx);
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .size(px(32.))
                            .flex_none()
                            .when_some(thumbnail, |this, picture| {
                                this.child(
                                    img(ImageSource::Render(picture))
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(format!(":{code}:")))
                            .when(!detail.is_empty(), |this| {
                                this.child(
                                    div().text_xs().text_color(muted).truncate().child(detail),
                                )
                            }),
                    )
                    .child(
                        Button::new(("image-pack-rename", index * 1000 + i))
                            .small()
                            .label(t("imagePacks.renameShortcodeButton"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.rename_image(
                                    rename_scope.clone(),
                                    rename_code.clone(),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(("image-pack-remove", index * 1000 + i))
                            .small()
                            .label(t("imagePacks.removeImage"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request(
                                    ImagePacksRequest::RemoveImage {
                                        scope: remove_scope.clone(),
                                        shortcode: remove_code.clone(),
                                    },
                                    "imagePacks.removeImage",
                                    cx,
                                )
                            })),
                    )
            }))
            .child(
                crate::ui::section(t("imagePacks.addImageTitle"), cx)
                    .child(ui::labelled(
                        t("imagePacks.shortcodeLabel"),
                        &self.shortcode,
                        false,
                    ))
                    .child(ui::labelled(t("imagePacks.bodyLabel"), &self.body, false))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(("image-pack-file", index))
                                    .label(t("imagePacks.imageFileLabel"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_file(window, cx)
                                    })),
                            )
                            .when_some(self.file.as_ref().map(|f| f.0.clone()), |this, name| {
                                this.child(
                                    div().flex_1().min_w_0().truncate().text_sm().child(name),
                                )
                            }),
                    )
                    .child(ui::labelled(
                        t("imagePacks.imageMxcLabel"),
                        &self.mxc,
                        false,
                    ))
                    .child(self.usage_switches("image-pack-image-usage", cx))
                    .when_some(self.problem, |this, kind| {
                        this.child(
                            div()
                                .id("image-pack-add-problem")
                                .test_support()
                                .child(crate::ui::problem(t(failure_id(kind)), cx)),
                        )
                    })
                    .when(self.file_problem, |this| {
                        this.child(crate::ui::problem(t("imagePacks.errorInvalidImage"), cx))
                    })
                    .when_some(
                        self.status(cx).filter(|(_, failed)| *failed),
                        |this, (text, _)| this.child(crate::ui::problem(text, cx)),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new(("image-pack-add", index))
                                .primary()
                                .label(t("imagePacks.addImageButton"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.add_image(add_scope.clone(), window, cx)
                                })),
                        ),
                    ),
            )
    }
}

impl Render for ImagePacksSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_loaded(cx);
        if self.placeholder_language != crate::i18n::language_tag() {
            self.placeholder_language = crate::i18n::language_tag();
            self.import_json.update(cx, |input, cx| {
                input.set_placeholder(t("imagePacks.importJsonPlaceholder"), window, cx)
            });
        }
        let packs = self.packs(cx);
        let status = self.status(cx);
        let danger = cx.theme().danger;
        let scope_ready = self.scope(cx).is_some();
        let busy = matches!(
            self.store.read(cx).state().image_packs.operation,
            ImagePacksOperationState::Working { .. }
        );
        let room_scope = self.room_scope;
        crate::ui::section(t("imagePacks.title"), cx)
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(crate::ui::muted(t("imagePacks.description"), cx)),
                    )
                    .child(
                        Button::new("image-pack-refresh")
                            .outline()
                            .small()
                            .icon(Icon::empty().path("icons/refresh-cw.svg"))
                            .label(t("imagePacks.refresh"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let room_id = this.room.clone().filter(|_| this.room_scope);
                                this.request(
                                    ImagePacksRequest::List { room_id },
                                    "imagePacks.refresh",
                                    cx,
                                )
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(ui::field_name(t("imagePacks.scopeLabel"), cx))
                    .child(
                        div().w_full().max_w(rems(20.)).child(
                            Select::new(&self.scope_select)
                                .id("image-pack-scope")
                                .accessibility_label(t("imagePacks.scopeLabel")),
                        ),
                    ),
            )
            .when(room_scope, |this| this.child(self.room_picker(cx)))
            .when_some(status, |this, (text, failed)| {
                this.child(
                    div()
                        .id("image-packs-status")
                        .test_support()
                        .text_xs()
                        .when(failed, |d| d.text_color(danger))
                        .child(text.clone())
                        .test_text(text),
                )
            })
            .children(
                packs
                    .into_iter()
                    .enumerate()
                    .map(|(i, pack)| self.pack_view(i, pack, cx)),
            )
            .when(
                scope_ready
                    && self.packs(cx).is_empty()
                    && !matches!(
                        self.store.read(cx).state().image_packs.load,
                        ImagePacksLoadState::Loading { .. }
                    ),
                |this| this.child(crate::ui::muted(t("imagePacks.empty"), cx)),
            )
            .when(scope_ready, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .child(t("imagePacks.createTitle")),
                        )
                        .child(ui::labelled(
                            t("imagePacks.displayNameLabel"),
                            &self.pack_name,
                            false,
                        ))
                        .child(self.usage_switches("image-pack-usage", cx))
                        .child(
                            h_flex().child(
                                Button::new("image-pack-create")
                                    .primary()
                                    .small()
                                    .label(t("imagePacks.createButton"))
                                    .disabled(busy)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.create(window, cx)),
                                    ),
                            ),
                        ),
                )
            })
            .when_some(self.exported.clone(), |this, (_, json)| {
                let copy = json.clone();
                this.child(
                    crate::ui::section(t("imagePacks.exportedTitle"), cx)
                        .child(
                            div()
                                .w_full()
                                .max_h(px(160.))
                                .overflow_y_scrollbar()
                                .id("image-pack-exported")
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(json),
                        )
                        .child(
                            h_flex().justify_end().child(
                                Button::new("image-pack-copy-exported")
                                    .small()
                                    .label(t("imagePacks.copyExported"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ));
                                    })),
                            ),
                        ),
                )
            })
            .child(
                crate::ui::section(t("imagePacks.importTitle"), cx)
                    .child(ui::labelled_area(
                        t("imagePacks.importJsonLabel"),
                        &self.import_json,
                    ))
                    .child(ui::switch_row_when(
                        "image-pack-import-replace",
                        t("imagePacks.importReplace"),
                        None,
                        self.import_replace,
                        false,
                        {
                            let this = cx.entity();
                            move |on, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.import_replace = on;
                                    cx.notify();
                                })
                            }
                        },
                        cx,
                    ))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("image-pack-import")
                                .primary()
                                .label(t("imagePacks.importButton"))
                                .disabled(
                                    busy || !scope_ready
                                        || self.import_json.read(cx).value().trim().is_empty(),
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.import_pack(window, cx)),
                                ),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn room_pack_room_picker_matches_either_width() {
        let room = |id: &str, label: &str| -> RoomSummary {
            serde_json::from_value(serde_json::json!({
                "room_id": id,
                "display_name": label,
                "display_label": label,
                "is_dm": false,
                "unread_count": 0,
                "notification_count": 0,
                "highlight_count": 0,
                "parent_space_ids": [],
            }))
            .unwrap()
        };
        let rooms = [
            room("!full:example.invalid", "ＡＢＣ研究室"),
            room("!half:example.invalid", "ABC研究室"),
        ];
        let ids = |query: &str| -> Vec<String> {
            room_choices(&rooms, query)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(
            ids("abc"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
        assert_eq!(
            ids("ａｂｃ"),
            ["!full:example.invalid", "!half:example.invalid"]
        );
    }
}
