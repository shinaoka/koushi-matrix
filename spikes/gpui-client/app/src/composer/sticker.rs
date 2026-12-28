//! Sending a sticker from an image pack. Core lists the packs and sends the
//! `m.sticker` event; this dialog shows the pictures and asks for the send.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use koushi_gpui_bridge::{
    lookup_renderable_thumbnail,
    protocol::{AccountCommand, CoreCommand, ImagePacksRequest, TimelineCommand, TimelineKey},
    state::{ImagePackImageInfo, ImagePacksLoadState},
};
use koushi_state::{
    AvatarThumbnailState, ResolvedImagePackEntry, normalize_cjk_search_text,
    resolve_image_packs_view,
};

use crate::{
    i18n::{t, tf},
    sidebar::dispatch,
    store::Store,
    ui,
};

/// One sticker as the list shows it.
pub struct Sticker {
    pub body: String,
    pub url: String,
    pub info: Option<ImagePackImageInfo>,
}

/// The stickers of the packs that apply to `room_id`, by pack name, whose
/// name or description contains `query`.
pub fn stickers(
    state: &koushi_state::AppState,
    room_id: &str,
    query: &str,
) -> Vec<(String, Vec<Sticker>)> {
    let view = resolve_image_packs_view(&state.image_packs);
    let packs = view
        .by_room
        .get(room_id)
        .cloned()
        .unwrap_or_else(|| view.default.clone());
    let query = normalize_cjk_search_text(query.trim());
    packs
        .sticker_sections
        .iter()
        .filter_map(|section| {
            let items: Vec<Sticker> = section
                .items
                .iter()
                .filter(|item: &&ResolvedImagePackEntry| {
                    query.is_empty()
                        || normalize_cjk_search_text(&item.shortcode).contains(&query)
                        || normalize_cjk_search_text(&item.body).contains(&query)
                })
                .map(|item| Sticker {
                    body: item.body.clone(),
                    url: item.url.clone(),
                    info: item.info.clone(),
                })
                .collect();
            (!items.is_empty()).then(|| (section.display_name.clone().unwrap_or_default(), items))
        })
        .collect()
}

pub fn open(store: Entity<Store>, key: TimelineKey, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| StickerDialog::new(store, key, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t("composer.stickerPicker"))
            .w(px(420.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

struct StickerDialog {
    store: Entity<Store>,
    key: TimelineKey,
    search: Entity<InputState>,
    images: HashMap<String, Arc<RenderImage>>,
    undecodable: HashSet<String>,
    asked: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl StickerDialog {
    fn new(
        store: Entity<Store>,
        key: TimelineKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = crate::ui::text_input("composer.stickerSearch", window, cx);
        let input_sub = cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let store_sub = cx.observe(&store, |_, _, cx| cx.notify());
        let release = cx.on_release(|this, cx| {
            for (_, image) in this.images.drain() {
                cx.drop_image(image, None);
            }
        });
        let state = store.read(cx).state();
        if matches!(
            state.image_packs.load,
            ImagePacksLoadState::Idle | ImagePacksLoadState::Failed { .. }
        ) {
            let room_id = Some(key.room_id().to_owned());
            store.read(cx).bridge().send(|request_id| {
                CoreCommand::Account(AccountCommand::ImagePacks {
                    request_id,
                    request: ImagePacksRequest::List { room_id },
                })
            });
        }
        search.update(cx, |input, cx| input.focus(window, cx));
        Self {
            store,
            key,
            search,
            images: HashMap::new(),
            undecodable: HashSet::new(),
            asked: HashSet::new(),
            _subscriptions: vec![input_sub, store_sub, release],
        }
    }

    /// The decoded picture, once Core has the thumbnail; until then it is
    /// asked for (once).
    fn image_for(&mut self, mxc_uri: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(image) = self.images.get(mxc_uri) {
            return Some(image.clone());
        }
        let thumbnail = self
            .store
            .read(cx)
            .state()
            .image_packs
            .thumbnails
            .get(mxc_uri)
            .cloned()
            .unwrap_or_default();
        match thumbnail {
            AvatarThumbnailState::Ready {
                source_ref,
                mime_type,
                ..
            } => {
                if self.undecodable.contains(mxc_uri) {
                    return None;
                }
                let content = lookup_renderable_thumbnail(&source_ref)?;
                let format = crate::format::image(mime_type.as_deref(), &content.bytes);
                match Image::from_bytes(format, content.bytes).to_image_data(cx.svg_renderer()) {
                    Ok(image) => {
                        self.images.insert(mxc_uri.to_owned(), image.clone());
                        Some(image)
                    }
                    Err(_) => {
                        self.undecodable.insert(mxc_uri.to_owned());
                        None
                    }
                }
            }
            AvatarThumbnailState::NotRequested => {
                if self.asked.insert(mxc_uri.to_owned()) {
                    let mxc_uri = mxc_uri.to_owned();
                    self.store.read(cx).bridge().send(|request_id| {
                        CoreCommand::Account(AccountCommand::ImagePacks {
                            request_id,
                            request: ImagePacksRequest::DownloadThumbnail { mxc_uri },
                        })
                    });
                }
                None
            }
            _ => None,
        }
    }
}

impl Render for StickerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_string();
        let packs = stickers(self.store.read(cx).state(), self.key.room_id(), &query);
        let loading = matches!(
            self.store.read(cx).state().image_packs.load,
            ImagePacksLoadState::Idle | ImagePacksLoadState::Loading { .. }
        );
        let any_pack = !stickers(self.store.read(cx).state(), self.key.room_id(), "").is_empty();
        let muted = cx.theme().muted_foreground;
        let mut sections: Vec<AnyElement> = Vec::new();
        for (pack, (name, items)) in packs.into_iter().enumerate() {
            let rows: Vec<AnyElement> = items
                .into_iter()
                .enumerate()
                .map(|(index, sticker)| {
                    let picture: AnyElement = match self.image_for(&sticker.url, cx) {
                        Some(image) => img(ImageSource::Render(image))
                            .size(px(40.))
                            .flex_none()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => div().size(px(40.)).flex_none().into_any_element(),
                    };
                    let label = tf("composer.stickerSend", &[("name", sticker.body.as_str())]);
                    let key = self.key.clone();
                    let (body, url, info) =
                        (sticker.body.clone(), sticker.url.clone(), sticker.info);
                    ui::list_row(("sticker", pack * 1000 + index), false, cx)
                        .child(picture)
                        .child(ui::label(sticker.body))
                        .tooltip(move |window, cx| {
                            component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let (key, body, url, info) =
                                (key.clone(), body.clone(), url.clone(), info.clone());
                            dispatch(&this.store, cx, "send the sticker", move |request_id| {
                                CoreCommand::Timeline(TimelineCommand::SendSticker {
                                    request_id,
                                    key,
                                    body,
                                    url,
                                    info,
                                })
                            });
                            crate::ui::close_dialog(window, cx);
                        }))
                        .into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .w_full()
                    .gap_1()
                    .when(!name.is_empty(), |v| v.child(ui::section(name, cx)))
                    .children(rows)
                    .into_any_element(),
            );
        }
        let empty = if sections.is_empty() {
            Some(
                ui::muted(
                    if loading {
                        SharedString::default()
                    } else if any_pack {
                        t("composer.stickerNoResults")
                    } else {
                        t("composer.stickerEmpty")
                    },
                    cx,
                )
                .text_color(muted),
            )
        } else {
            None
        };
        let _ = window;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(Input::new(&self.search))
            .child(
                v_flex()
                    .id("sticker-list")
                    .w_full()
                    .max_h(rems(22.))
                    .overflow_y_scrollbar()
                    .gap_2()
                    .children(sections)
                    .children(empty),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use koushi_state::{
        AppState, ImagePack, ImagePackImage, ImagePackInfo, ImagePackScope, ImagePackUsage,
    };

    use super::*;

    #[core::prelude::v1::test]
    fn sticker_search_matches_either_width() {
        let image = |url: &str, body: &str| ImagePackImage {
            url: url.into(),
            body: Some(body.into()),
            info: None,
            usage: Vec::new(),
        };
        let mut state = AppState::default();
        state.image_packs.account_pack = Some(ImagePack {
            scope: ImagePackScope::Account,
            pack: ImagePackInfo {
                display_name: Some("Pack".into()),
                usage: vec![ImagePackUsage::Sticker],
                ..Default::default()
            },
            images: BTreeMap::from([
                (
                    "full".into(),
                    image("mxc://example.invalid/full", "ＡＢＣ スタンプ"),
                ),
                (
                    "half".into(),
                    image("mxc://example.invalid/half", "ABC スタンプ"),
                ),
            ]),
        });
        let bodies = |query: &str| -> Vec<String> {
            stickers(&state, "!room:example.invalid", query)
                .into_iter()
                .flat_map(|(_, items)| items)
                .map(|sticker| sticker.body)
                .collect()
        };
        assert_eq!(bodies("abc"), ["ＡＢＣ スタンプ", "ABC スタンプ"]);
        assert_eq!(bodies("ａｂｃ"), ["ＡＢＣ スタンプ", "ABC スタンプ"]);
    }
}
