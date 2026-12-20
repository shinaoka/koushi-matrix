//! AppActor runtime handlers for the opt-in GIF picker (#2202).
//!
//! All provider HTTP requests and credential-store operations run on spawned
//! tasks retained by `AppActor` (`AbortOnDrop`) so the command loop never
//! blocks. Shutdown aborts the async tasks; already-started blocking credential
//! operations run to completion.

use std::sync::Arc;

use koushi_protocol::ids::RequestId;
use koushi_state::{
    AppAction, AuthSecret, GifPickerFailureKind, GifProviderKind, GifQueryKind,
    GifRemoteMediaState, MAX_GIF_SEARCH_PAGE_LIMIT,
};

use crate::executor::{self, AbortOnDrop};
use crate::gif_provider::{GifQueryRequest, GifQueryResponse, shared_gif_provider};
use crate::renderable_thumbnail::{
    RenderableThumbnailContent, RenderableThumbnailKind, lookup_renderable_thumbnail,
    renderable_thumbnail_cache_key, store_renderable_thumbnail_variant_for_account,
};

use super::AppActor;

const GIF_REMOTE_CACHE_SCOPE: &str = "app";
const MAX_INFLIGHT_GIF_PICKER_TASKS: usize = 32;

pub(super) enum GifPickerAsyncOutcome {
    ApiKeyHydrated {
        configured: bool,
        epoch: u64,
    },
    ApiKeySaved {
        request_id: RequestId,
        result: Result<(), GifPickerFailureKind>,
    },
    ApiKeyCleared {
        request_id: RequestId,
        result: Result<(), GifPickerFailureKind>,
    },
    QueryCompleted {
        request_id: RequestId,
        query_kind: GifQueryKind,
        result: Result<GifQueryResponse, GifPickerFailureKind>,
    },
    RemoteMediaCompleted {
        url: String,
        result: Result<GifRemoteMediaState, GifPickerFailureKind>,
    },
}

impl AppActor {
    fn retain_gif_picker_task(&mut self, handle: AbortOnDrop<()>) {
        // Bound retained task handles so long sessions do not accumulate finished handles.
        self.gif_picker_tasks
            .retain(|task| !task.get().is_finished());
        if self.gif_picker_tasks.len() >= MAX_INFLIGHT_GIF_PICKER_TASKS {
            self.gif_picker_tasks.remove(0);
        }
        self.gif_picker_tasks.push(handle);
    }

    pub(super) fn spawn_gif_provider_key_hydration(&mut self) {
        let provider = self.state.settings.values.gif_picker.provider;
        let store = self.composer_draft_store_actor.clone();
        let tx = self.gif_picker_outcome_tx.clone();
        self.gif_picker_key_epoch = self.gif_picker_key_epoch.wrapping_add(1);
        let epoch = self.gif_picker_key_epoch;
        let handle = executor::spawn(async move {
            let configured = executor::spawn_blocking(move || {
                store
                    .gif_provider_api_key_configured(provider)
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            let _ = tx.send(GifPickerAsyncOutcome::ApiKeyHydrated { configured, epoch });
        });
        self.retain_gif_picker_task(AbortOnDrop::new(handle));
    }

    pub(super) async fn handle_set_gif_provider_api_key(
        &mut self,
        request_id: RequestId,
        provider: GifProviderKind,
        api_key: AuthSecret,
    ) -> bool {
        self.gif_picker_key_epoch = self.gif_picker_key_epoch.wrapping_add(1);
        let effects = self
            .reduce_app_action(AppAction::GifPickerApiKeyMutationRequested {
                request_id: request_id.sequence,
                saving: true,
            })
            .await;
        self.handle_ui_event_effects(&effects).await;

        let store = self.composer_draft_store_actor.clone();
        let tx = self.gif_picker_outcome_tx.clone();
        let handle = executor::spawn(async move {
            let result = executor::spawn_blocking(move || {
                store
                    .save_gif_provider_api_key(provider, api_key.expose_secret())
                    .map_err(|error| error.to_failure_kind())
            })
            .await
            .unwrap_or(Err(GifPickerFailureKind::StoreUnavailable));
            let _ = tx.send(GifPickerAsyncOutcome::ApiKeySaved { request_id, result });
        });
        self.retain_gif_picker_task(AbortOnDrop::new(handle));
        true
    }

    pub(super) async fn handle_clear_gif_provider_api_key(
        &mut self,
        request_id: RequestId,
        provider: GifProviderKind,
    ) -> bool {
        self.gif_picker_key_epoch = self.gif_picker_key_epoch.wrapping_add(1);
        let effects = self
            .reduce_app_action(AppAction::GifPickerApiKeyMutationRequested {
                request_id: request_id.sequence,
                saving: false,
            })
            .await;
        self.handle_ui_event_effects(&effects).await;

        let store = self.composer_draft_store_actor.clone();
        let tx = self.gif_picker_outcome_tx.clone();
        let handle = executor::spawn(async move {
            let result = executor::spawn_blocking(move || {
                store
                    .delete_gif_provider_api_key(provider)
                    .map_err(|error| error.to_failure_kind())
            })
            .await
            .unwrap_or(Err(GifPickerFailureKind::StoreUnavailable));
            let _ = tx.send(GifPickerAsyncOutcome::ApiKeyCleared { request_id, result });
        });
        self.retain_gif_picker_task(AbortOnDrop::new(handle));
        true
    }

    pub(super) async fn handle_query_gif_picker(
        &mut self,
        request_id: RequestId,
        kind: GifQueryKind,
        query: String,
        offset: u32,
        limit: u32,
    ) -> bool {
        let gif_settings = self.state.settings.values.gif_picker;
        let effects = self
            .reduce_app_action(AppAction::GifPickerQueryRequested {
                request_id: request_id.sequence,
                query_kind: kind,
                offset,
            })
            .await;
        self.handle_ui_event_effects(&effects).await;
        if !gif_settings.enabled {
            return true;
        }
        if effects.is_empty() {
            // The reducer fenced a mismatched query kind/offset continuation;
            // do not issue a provider request for the stale page.
            return false;
        }

        let provider = shared_gif_provider(gif_settings.provider);
        let store = self.composer_draft_store_actor.clone();
        let tx = self.gif_picker_outcome_tx.clone();
        let request = GifQueryRequest {
            kind,
            query,
            rating: gif_settings.rating,
            limit: limit.clamp(1, MAX_GIF_SEARCH_PAGE_LIMIT),
            offset,
        };
        let provider_kind = gif_settings.provider;
        let handle = executor::spawn(async move {
            let key_result = executor::spawn_blocking(move || {
                store
                    .load_gif_provider_api_key(provider_kind)
                    .map_err(|error| error.to_failure_kind())
            })
            .await
            .unwrap_or(Err(GifPickerFailureKind::StoreUnavailable));

            let result = match key_result {
                Ok(Some(api_key)) => provider.query(&api_key, &request).await,
                Ok(None) => Err(GifPickerFailureKind::MissingApiKey),
                Err(failure) => Err(failure),
            };
            let _ = tx.send(GifPickerAsyncOutcome::QueryCompleted {
                request_id,
                query_kind: kind,
                result,
            });
        });
        self.retain_gif_picker_task(AbortOnDrop::new(handle));
        true
    }

    pub(super) async fn handle_fetch_remote_gif_media(
        &mut self,
        _request_id: RequestId,
        url: String,
    ) -> bool {
        let gif_settings = self.state.settings.values.gif_picker;
        if !gif_settings.enabled {
            return false;
        }
        let provider = shared_gif_provider(gif_settings.provider);
        if !provider.is_allowed_media_url(&url) {
            let effects = self
                .reduce_app_action(AppAction::GifRemoteMediaUpdated {
                    url,
                    media_state: GifRemoteMediaState::Failed {
                        failure_kind: GifPickerFailureKind::DisallowedHost,
                    },
                })
                .await;
            self.handle_ui_event_effects(&effects).await;
            return !effects.is_empty();
        }
        match self.state.gif_picker.media_cache.get(&url) {
            Some(GifRemoteMediaState::Pending) => return false,
            Some(GifRemoteMediaState::Ready { source_ref, .. })
                if lookup_renderable_thumbnail(source_ref).is_some() =>
            {
                return false;
            }
            // Stale Ready whose backing bytes were evicted: fall through and refill (#2605).
            _ => {}
        }

        // Instant hit if already present in Rust's bounded thumbnail cache.
        let cache_key = renderable_thumbnail_cache_key(
            RenderableThumbnailKind::GifRemote,
            GIF_REMOTE_CACHE_SCOPE,
            &url,
        );
        if let Some(existing) = lookup_renderable_thumbnail(&cache_key) {
            let media_state = GifRemoteMediaState::Ready {
                source_ref: cache_key,
                width: existing.width.and_then(|value| u32::try_from(value).ok()),
                height: existing.height.and_then(|value| u32::try_from(value).ok()),
                byte_count: existing.bytes.len() as u64,
            };
            let effects = self
                .reduce_app_action(AppAction::GifRemoteMediaUpdated { url, media_state })
                .await;
            self.handle_ui_event_effects(&effects).await;
            return !effects.is_empty();
        }

        let effects = self
            .reduce_app_action(AppAction::GifRemoteMediaRequested { url: url.clone() })
            .await;
        self.handle_ui_event_effects(&effects).await;

        let tx = self.gif_picker_outcome_tx.clone();
        let provider_ref: Arc<dyn crate::gif_provider::GifProvider> = provider;
        let handle = executor::spawn(async move {
            let result = match provider_ref.fetch_media(&url).await {
                Ok(fetched) => {
                    let byte_count = fetched.bytes.len() as u64;
                    let width = fetched.width;
                    let height = fetched.height;
                    let content = RenderableThumbnailContent {
                        bytes: fetched.bytes,
                        mime_type: Some("image/gif".to_owned()),
                        width: Some(u64::from(width)),
                        height: Some(u64::from(height)),
                    };
                    match store_renderable_thumbnail_variant_for_account(
                        RenderableThumbnailKind::GifRemote,
                        GIF_REMOTE_CACHE_SCOPE,
                        &url,
                        "gif-remote",
                        content,
                    ) {
                        Ok(koushi_state::AvatarThumbnailState::Ready { source_ref, .. }) => {
                            Ok(GifRemoteMediaState::Ready {
                                source_ref,
                                width: Some(width),
                                height: Some(height),
                                byte_count,
                            })
                        }
                        Ok(_) => Err(GifPickerFailureKind::InvalidMedia),
                        Err(_) => Err(GifPickerFailureKind::TooLarge),
                    }
                }
                Err(kind) => Err(kind),
            };
            let _ = tx.send(GifPickerAsyncOutcome::RemoteMediaCompleted { url, result });
        });
        self.retain_gif_picker_task(AbortOnDrop::new(handle));
        true
    }

    pub(super) async fn handle_reset_gif_picker_search(&mut self) -> bool {
        let effects = self
            .reduce_app_action(AppAction::GifPickerSearchReset)
            .await;
        self.handle_ui_event_effects(&effects).await;
        !effects.is_empty()
    }

    pub(super) async fn handle_gif_picker_async_outcome(
        &mut self,
        outcome: GifPickerAsyncOutcome,
    ) -> bool {
        let action = match outcome {
            // A hydration that started before a later mutation or hydration
            // request may have read the credential store before the write, so
            // its result is stale and must not overwrite the newer state.
            GifPickerAsyncOutcome::ApiKeyHydrated { configured, epoch } => {
                if epoch != self.gif_picker_key_epoch {
                    return false;
                }
                AppAction::GifPickerApiKeyHydrated { configured }
            }
            GifPickerAsyncOutcome::ApiKeySaved { request_id, result } => {
                self.gif_picker_key_epoch = self.gif_picker_key_epoch.wrapping_add(1);
                match result {
                    Ok(()) => AppAction::GifPickerApiKeyMutationSucceeded {
                        request_id: request_id.sequence,
                        configured: true,
                    },
                    Err(failure_kind) => AppAction::GifPickerApiKeyMutationFailed {
                        request_id: request_id.sequence,
                        failure_kind,
                    },
                }
            }
            GifPickerAsyncOutcome::ApiKeyCleared { request_id, result } => {
                self.gif_picker_key_epoch = self.gif_picker_key_epoch.wrapping_add(1);
                match result {
                    Ok(()) => AppAction::GifPickerApiKeyMutationSucceeded {
                        request_id: request_id.sequence,
                        configured: false,
                    },
                    Err(failure_kind) => AppAction::GifPickerApiKeyMutationFailed {
                        request_id: request_id.sequence,
                        failure_kind,
                    },
                }
            }
            GifPickerAsyncOutcome::QueryCompleted {
                request_id,
                query_kind,
                result,
            } => match result {
                Ok(response) => AppAction::GifPickerQuerySucceeded {
                    request_id: request_id.sequence,
                    query_kind,
                    results: response.items,
                    has_more: response.has_more,
                    next_offset: response.next_offset,
                },
                Err(failure_kind) => AppAction::GifPickerQueryFailed {
                    request_id: request_id.sequence,
                    query_kind,
                    failure_kind,
                },
            },
            GifPickerAsyncOutcome::RemoteMediaCompleted { url, result } => {
                let media_state = match result {
                    Ok(state) => state,
                    Err(failure_kind) => GifRemoteMediaState::Failed { failure_kind },
                };
                AppAction::GifRemoteMediaUpdated { url, media_state }
            }
        };
        let effects = self.reduce_app_action(action).await;
        self.handle_ui_event_effects(&effects).await;
        !effects.is_empty()
    }
}
