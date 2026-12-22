//! Choosing a picture for an avatar, and the avatar editor of a room or space.

use std::path::Path;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{Disableable as _, Sizable as _, button::Button, h_flex, v_flex},
    *,
};
use koushi_gpui_bridge::{
    protocol::{CoreCommand, RoomCommand},
    state::{RoomManagementOperationKind, RoomManagementOperationState, RoomSettingChange},
};

use crate::{avatar, i18n::t, sidebar::dispatch, store::Store, ui};

/// Bigger files are refused before they are read.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// A picture that can become an avatar.
pub struct Picture {
    /// The file's name, as the person has it.
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// The media type of a picture file by its extension.
fn mime_of(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

pub fn read(path: &Path) -> Option<Picture> {
    let mime = mime_of(path)?;
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    Some(Picture {
        name: path.file_name()?.to_string_lossy().into_owned(),
        mime_type: mime.to_owned(),
        bytes: std::fs::read(path).ok()?,
    })
}

/// Lets the person pick a file. `done` gets `None` for one that cannot be used
/// and is not called when the picker is dismissed.
pub fn choose<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    done: impl FnOnce(&mut V, Option<Picture>, &mut Context<V>) + 'static,
) {
    // For driving the window without the system's file picker.
    #[cfg(feature = "driver")]
    if let Some(paths) = std::env::var_os("KOUSHI_GPUI_PICK") {
        if let Some(path) = std::env::split_paths(&paths).next() {
            cx.defer_in(window, move |this, _, cx| done(this, read(&path), cx));
        }
        return;
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn_in(window, async move |this, cx| {
        let Ok(Ok(Some(paths))) = picked.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let picture = cx.background_spawn(async move { read(&path) }).await;
        this.update(cx, |this, cx| done(this, picture, cx)).ok();
    })
    .detach();
}

/// The avatar of a room or space with what changes it. Shown only to those who
/// may edit the room.
pub struct PictureEditor {
    store: Entity<Store>,
    room_id: String,
    unusable: bool,
    _observe: Subscription,
}

impl PictureEditor {
    pub fn new(store: Entity<Store>, room_id: String, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            room_id,
            unusable: false,
            _observe: observe,
        }
    }

    fn change(&self, change: RoomSettingChange, cx: &mut Context<Self>) {
        let room_id = self.room_id.clone();
        dispatch(&self.store, cx, "change the picture", |request_id| {
            CoreCommand::Room(RoomCommand::UpdateRoomSetting {
                request_id,
                room_id,
                change,
            })
        });
    }

    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unusable = false;
        choose(window, cx, |this, picture, cx| {
            this.unusable = picture.is_none();
            if let Some(Picture {
                mime_type, bytes, ..
            }) = picture
            {
                this.change(RoomSettingChange::AvatarImage { mime_type, bytes }, cx);
            }
            cx.notify();
        });
    }
}

impl Render for PictureEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.store.read(cx).state().clone();
        let settings = state
            .room_management
            .settings
            .as_ref()
            .filter(|settings| settings.room_id == self.room_id);
        let Some(settings) = settings.filter(|s| s.permissions.can_edit_settings) else {
            return div();
        };
        let has_picture = settings
            .avatar_url
            .as_deref()
            .is_some_and(|url| !url.is_empty());
        let busy = matches!(
            &state.room_management.operation,
            RoomManagementOperationState::Pending { room_id, operation, .. }
                if *room_id == self.room_id
                    && *operation == RoomManagementOperationKind::Settings
        );
        let (name, image) = match state.spaces.iter().find(|s| s.space_id == self.room_id) {
            Some(space) => (space.display_name.clone(), space.avatar.clone()),
            None => state
                .rooms
                .iter()
                .find(|room| room.room_id == self.room_id)
                .map(|room| (room.display_label.clone(), room.avatar.clone()))
                .unwrap_or_default(),
        };
        let is_space = state.spaces.iter().any(|s| s.space_id == self.room_id);
        let picture = if is_space {
            avatar::space_avatar(&self.store, image.as_ref(), &name, &self.room_id, 40., cx)
        } else {
            let seed = avatar::room_seed(&state, &self.room_id);
            avatar::avatar(&self.store, image.as_ref(), &name, &seed, 40., cx)
        };
        v_flex()
            .w_full()
            .gap_2()
            .child(ui::section(t("room.avatar"), cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(picture)
                    .child(
                        Button::new("upload-picture")
                            .outline()
                            .small()
                            .label(t("settings.profileUploadAvatar"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.upload(window, cx))),
                    )
                    .when(has_picture, |this| {
                        this.child(
                            Button::new("remove-picture")
                                .outline()
                                .small()
                                .label(t("imagePacks.removeImage"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.unusable = false;
                                    this.change(RoomSettingChange::AvatarUrl(None), cx);
                                })),
                        )
                    }),
            )
            .when(self.unusable, |this| {
                this.child(ui::problem(t("room.operationFailed"), cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn picture_types_are_told_by_extension() {
        assert_eq!(mime_of(Path::new("/a/b.PNG")), Some("image/png"));
        assert_eq!(mime_of(Path::new("x.jpeg")), Some("image/jpeg"));
        assert_eq!(mime_of(Path::new("x.txt")), None);
        assert_eq!(mime_of(Path::new("noext")), None);
    }
}
