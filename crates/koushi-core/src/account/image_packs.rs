//! Custom emoji and sticker image packs (`im.ponies.user_emotes` + `m.image_pack`)
//! ownership for `AccountActor` (#52).

use std::collections::BTreeMap;

use koushi_protocol::command::{ImagePackImageSource, ImagePacksRequest};
use koushi_protocol::event::{AccountEvent, CoreEvent};
use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::{AccountKey, RequestId};
use koushi_state::{
    AppAction, AvatarThumbnailFailureKind, AvatarThumbnailState, ImagePack, ImagePackImage,
    ImagePackImageInfo, ImagePackScope, ImagePackUsage, ImagePacksFailureKind, ImagePacksOperation,
    normalize_usage,
};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri, events::room::MediaSource as SdkMediaSource};

use crate::renderable_thumbnail::{
    RenderableThumbnailContent, RenderableThumbnailKind,
    store_renderable_thumbnail_variant_for_account,
};

use super::actor::AccountActor;

const IMAGE_PACK_THUMBNAIL_IDENTITY: &str = "pack-image";

impl AccountActor {
    pub(super) async fn handle_image_packs(
        &self,
        request_id: RequestId,
        request: ImagePacksRequest,
    ) {
        match request {
            ImagePacksRequest::List { room_id } => {
                self.handle_image_packs_list(request_id, room_id).await;
            }
            ImagePacksRequest::LoadRoomPacks { room_id } => {
                self.handle_load_room_packs(request_id, room_id).await;
            }
            ImagePacksRequest::CreatePack {
                scope,
                display_name,
                attribution,
                usage,
            } => {
                self.handle_create_image_pack(request_id, scope, display_name, attribution, usage)
                    .await;
            }
            ImagePacksRequest::DeletePack { scope } => {
                self.handle_delete_image_pack(request_id, scope).await;
            }
            ImagePacksRequest::AddImage {
                scope,
                shortcode,
                body,
                usage,
                source,
            } => {
                self.handle_add_image_to_pack(request_id, scope, shortcode, body, usage, source)
                    .await;
            }
            ImagePacksRequest::RemoveImage { scope, shortcode } => {
                self.handle_remove_image_from_pack(request_id, scope, shortcode)
                    .await;
            }
            ImagePacksRequest::SetShortcode {
                scope,
                old_shortcode,
                new_shortcode,
            } => {
                self.handle_set_shortcode(request_id, scope, old_shortcode, new_shortcode)
                    .await;
            }
            ImagePacksRequest::ImportPack {
                scope,
                json,
                replace,
            } => {
                self.handle_import_image_pack(request_id, scope, json, replace)
                    .await;
            }
            ImagePacksRequest::ExportPack { scope } => {
                self.handle_export_image_pack(request_id, scope).await;
            }
            ImagePacksRequest::DownloadThumbnail { mxc_uri } => {
                self.handle_download_image_pack_thumbnail(request_id, mxc_uri)
                    .await;
            }
        }
    }

    async fn handle_image_packs_list(&self, request_id: RequestId, room_id: Option<String>) {
        let Some(session) = &self.session else {
            self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                request_id: request_id.sequence,
                failure_kind: ImagePacksFailureKind::SessionRequired,
            }])
            .await;
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let account_pack = match koushi_sdk::get_user_emotes_pack(session).await {
            Ok(pack) => pack,
            Err(failure_kind) => {
                self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                    request_id: request_id.sequence,
                    failure_kind,
                }])
                .await;
                self.emit_failure(
                    request_id,
                    CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
                );
                return;
            }
        };

        let mut room_packs: BTreeMap<String, Vec<ImagePack>> = BTreeMap::new();
        if let Some(target_room_id) = room_id {
            match koushi_sdk::get_room_image_packs(session, &target_room_id).await {
                Ok(packs) => {
                    if !packs.is_empty() {
                        room_packs.insert(target_room_id, packs);
                    }
                }
                Err(failure_kind) => {
                    self.send_actions(vec![AppAction::ImagePacksLoadFailed {
                        request_id: request_id.sequence,
                        failure_kind,
                    }])
                    .await;
                    self.emit_failure(
                        request_id,
                        CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
                    );
                    return;
                }
            }
        } else {
            for room in session.client().joined_rooms() {
                let rid = room.room_id().to_string();
                if let Ok(packs) = koushi_sdk::get_room_image_packs(session, &rid).await
                    && !packs.is_empty()
                {
                    room_packs.insert(rid, packs);
                }
            }
        }

        self.send_actions(vec![AppAction::ImagePacksLoaded {
            request_id: request_id.sequence,
            account_pack: account_pack.clone(),
            room_packs: room_packs.clone(),
        }])
        .await;
        self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
            request_id,
            account_key: AccountKey(session.info.user_id.clone()),
            account_pack,
            room_packs,
        }));
    }

    async fn handle_load_room_packs(&self, request_id: RequestId, room_id: String) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        match koushi_sdk::get_room_image_packs(session, &room_id).await {
            Ok(packs) => {
                let mut room_packs = BTreeMap::new();
                if !packs.is_empty() {
                    room_packs.insert(room_id.clone(), packs.clone());
                }
                self.send_actions(vec![AppAction::ImagePackRoomUpdated { room_id, packs }])
                    .await;
                self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
                    request_id,
                    account_key: AccountKey(session.info.user_id.clone()),
                    account_pack: None,
                    room_packs,
                }));
            }
            Err(failure_kind) => {
                self.emit_failure(
                    request_id,
                    CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
                );
            }
        }
    }

    async fn handle_create_image_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        display_name: String,
        attribution: Option<String>,
        usage: Vec<ImagePackUsage>,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::CreatePack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::create_image_pack(session, &scope, display_name, attribution, usage).await
        {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::CreatePack,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::CreatePack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_delete_image_pack(&self, request_id: RequestId, scope: ImagePackScope) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::DeletePack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::delete_image_pack(session, &scope).await {
            Ok(()) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::DeletePack,
                    scope,
                    None,
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::DeletePack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_add_image_to_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        shortcode: String,
        body: Option<String>,
        usage: Vec<ImagePackUsage>,
        source: ImagePackImageSource,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::AddImage,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        let (url, info, cached_thumb) = match source {
            ImagePackImageSource::Mxc { url, info } => (url, info, None),
            ImagePackImageSource::Upload {
                mime_type,
                bytes,
                width,
                height,
                ..
            } => {
                let byte_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                let uploaded_mxc =
                    match koushi_sdk::upload_image_pack_media(session, &mime_type, bytes.clone())
                        .await
                    {
                        Ok(mxc) => mxc,
                        Err(failure_kind) => {
                            self.fail_mutation(
                                request_id,
                                ImagePacksOperation::AddImage,
                                failure_kind,
                                None,
                            )
                            .await;
                            return;
                        }
                    };
                let thumb = store_renderable_thumbnail_variant_for_account(
                    RenderableThumbnailKind::ImagePack,
                    session.info.user_id.as_str(),
                    &uploaded_mxc,
                    IMAGE_PACK_THUMBNAIL_IDENTITY,
                    RenderableThumbnailContent {
                        bytes,
                        mime_type: Some(mime_type.clone()),
                        width,
                        height,
                    },
                )
                .ok();
                let info = Some(ImagePackImageInfo {
                    mimetype: Some(mime_type),
                    w: width,
                    h: height,
                    size: Some(byte_len),
                });
                (uploaded_mxc, info, thumb)
            }
        };

        let effective_usage = if usage.is_empty() {
            vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker]
        } else {
            normalize_usage(usage)
        };
        let image = ImagePackImage {
            url: url.clone(),
            body,
            info,
            usage: effective_usage,
        };

        match koushi_sdk::add_image_to_pack(session, &scope, &shortcode, image).await {
            Ok(pack) => {
                if let Some(thumbnail) = cached_thumb {
                    self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                        mxc_uri: url,
                        thumbnail,
                    }])
                    .await;
                }
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::AddImage,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::AddImage,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_remove_image_from_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        shortcode: String,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::RemoveImage,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::remove_image_from_pack(session, &scope, &shortcode).await {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::RemoveImage,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::RemoveImage,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_set_shortcode(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        old_shortcode: String,
        new_shortcode: String,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::SetShortcode,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::set_shortcode_in_pack(session, &scope, &old_shortcode, &new_shortcode)
            .await
        {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::SetShortcode,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::SetShortcode,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_import_image_pack(
        &self,
        request_id: RequestId,
        scope: ImagePackScope,
        json: String,
        replace: bool,
    ) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::ImportPack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        match koushi_sdk::import_image_pack(session, &scope, &json, replace).await {
            Ok(pack) => {
                self.succeed_mutation(
                    request_id,
                    &session.info.user_id,
                    ImagePacksOperation::ImportPack,
                    scope,
                    Some(pack),
                )
                .await;
            }
            Err((failure_kind, reconciled)) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ImportPack,
                    failure_kind,
                    reconciled.map(|p| (scope, p.map(|boxed| *boxed))),
                )
                .await;
            }
        }
    }

    async fn handle_export_image_pack(&self, request_id: RequestId, scope: ImagePackScope) {
        let Some(session) = &self.session else {
            self.fail_mutation(
                request_id,
                ImagePacksOperation::ExportPack,
                ImagePacksFailureKind::SessionRequired,
                None,
            )
            .await;
            return;
        };

        let pack = match koushi_sdk::get_image_pack(session, &scope).await {
            Ok(Some(pack)) => pack,
            Ok(None) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    ImagePacksFailureKind::PackNotFound,
                    None,
                )
                .await;
                return;
            }
            Err(failure_kind) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    failure_kind,
                    None,
                )
                .await;
                return;
            }
        };

        let json = match koushi_sdk::serialize_image_pack_json(&pack) {
            Ok(json) => json,
            Err(failure_kind) => {
                self.fail_mutation(
                    request_id,
                    ImagePacksOperation::ExportPack,
                    failure_kind,
                    None,
                )
                .await;
                return;
            }
        };

        self.send_actions(vec![AppAction::ImagePackMutationSucceeded {
            request_id: request_id.sequence,
            operation: ImagePacksOperation::ExportPack,
            scope: scope.clone(),
            pack: Some(pack),
        }])
        .await;
        self.emit(CoreEvent::Account(AccountEvent::ImagePackExported {
            request_id,
            account_key: AccountKey(session.info.user_id.clone()),
            scope,
            json,
        }));
    }

    async fn handle_download_image_pack_thumbnail(&self, request_id: RequestId, mxc_uri: String) {
        let Some(session) = &self.session else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };

        let mxc = <&MxcUri>::from(mxc_uri.as_str());
        if !mxc.is_valid() {
            self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                mxc_uri,
                thumbnail: AvatarThumbnailState::Failed {
                    request_id: request_id.sequence,
                    kind: AvatarThumbnailFailureKind::Unsupported,
                },
            }])
            .await;
            return;
        }
        let uri: OwnedMxcUri = mxc.to_owned();
        let bytes = match session
            .client()
            .media()
            .get_media_content(
                &MediaRequestParameters {
                    source: SdkMediaSource::Plain(uri),
                    format: MediaFormat::File,
                },
                true,
            )
            .await
        {
            Ok(bytes) => bytes,
            Err(_) => {
                self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
                    mxc_uri,
                    thumbnail: AvatarThumbnailState::Failed {
                        request_id: request_id.sequence,
                        kind: AvatarThumbnailFailureKind::Network,
                    },
                }])
                .await;
                return;
            }
        };

        let thumbnail = match store_renderable_thumbnail_variant_for_account(
            RenderableThumbnailKind::ImagePack,
            session.info.user_id.as_str(),
            &mxc_uri,
            IMAGE_PACK_THUMBNAIL_IDENTITY,
            RenderableThumbnailContent::from_bytes(bytes),
        ) {
            Ok(stored) => stored,
            Err(_) => AvatarThumbnailState::Failed {
                request_id: request_id.sequence,
                kind: AvatarThumbnailFailureKind::Unsupported,
            },
        };
        self.send_actions(vec![AppAction::ImagePackThumbnailUpdated {
            mxc_uri,
            thumbnail,
        }])
        .await;
    }

    async fn succeed_mutation(
        &self,
        request_id: RequestId,
        user_id: &str,
        operation: ImagePacksOperation,
        scope: ImagePackScope,
        pack: Option<ImagePack>,
    ) {
        let (account_pack, room_packs) = match (&scope, &pack) {
            (ImagePackScope::Account, pack) => (pack.clone(), BTreeMap::new()),
            (ImagePackScope::Room { room_id, .. }, Some(pack)) => {
                let mut map = BTreeMap::new();
                map.insert(room_id.clone(), vec![pack.clone()]);
                (None, map)
            }
            (ImagePackScope::Room { .. }, None) => (None, BTreeMap::new()),
        };
        self.send_actions(vec![AppAction::ImagePackMutationSucceeded {
            request_id: request_id.sequence,
            operation,
            scope,
            pack,
        }])
        .await;
        self.emit(CoreEvent::Account(AccountEvent::ImagePacksUpdated {
            request_id,
            account_key: AccountKey(user_id.to_owned()),
            account_pack,
            room_packs,
        }));
    }

    async fn fail_mutation(
        &self,
        request_id: RequestId,
        operation: ImagePacksOperation,
        failure_kind: ImagePacksFailureKind,
        reconciled: Option<(ImagePackScope, Option<ImagePack>)>,
    ) {
        self.send_actions(vec![AppAction::ImagePackMutationFailed {
            request_id: request_id.sequence,
            operation,
            failure_kind,
            reconciled,
        }])
        .await;
        self.emit_failure(
            request_id,
            CoreFailure::ImagePacksOperationFailed { kind: failure_kind },
        );
    }
}
