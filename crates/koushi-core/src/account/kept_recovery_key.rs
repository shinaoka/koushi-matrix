//! Keeps the account's recovery key in the system's credential store when the
//! user chose so, and signs in with it later. The key never leaves the actor:
//! state only says whether one is kept.

use koushi_protocol::{CoreFailure, RequestId, command::KeptRecoveryKeyOperation};
use koushi_state::{AppAction, AuthSecret, KeptRecoveryKeyState, RecoveryRequest};

use super::actor::AccountActor;
use crate::{executor, store::StoreActor};

/// Keeps `key` and says what the user's computer holds now.
pub(super) async fn keep(store: StoreActor, user_id: String, key: AuthSecret) -> AppAction {
    let owner = user_id.clone();
    let kept =
        executor::spawn_blocking(move || store.keep_recovery_key(&owner, key.expose_secret()))
            .await
            .is_ok_and(|saved| saved.is_ok());
    AppAction::KeptRecoveryKeyChanged {
        user_id,
        state: if kept {
            KeptRecoveryKeyState::Kept
        } else {
            KeptRecoveryKeyState::Failed
        },
    }
}

impl AccountActor {
    pub(super) async fn handle_kept_recovery_key(
        &mut self,
        request_id: RequestId,
        operation: KeptRecoveryKeyOperation,
    ) {
        let Some(user_id) = self
            .session
            .as_ref()
            .map(|session| session.info.user_id.clone())
        else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        let store = self.store.clone();
        match operation {
            KeptRecoveryKeyOperation::Inspect => {
                let owner = user_id.clone();
                let state =
                    match executor::spawn_blocking(move || store.kept_recovery_key(&owner)).await {
                        Ok(Ok(Some(_))) => KeptRecoveryKeyState::Kept,
                        Ok(Ok(None)) => KeptRecoveryKeyState::NotKept,
                        _ => KeptRecoveryKeyState::Failed,
                    };
                self.send_actions(vec![AppAction::KeptRecoveryKeyChanged { user_id, state }])
                    .await;
            }
            KeptRecoveryKeyOperation::KeepRevealed { reveal_request_id } => {
                let Some(key) = self
                    .revealed_recovery_key
                    .as_ref()
                    .filter(|revealed| revealed.reveal_request_id == reveal_request_id)
                    .map(|revealed| AuthSecret::new(revealed.key.expose_secret()))
                else {
                    self.emit_failure(request_id, CoreFailure::SecureBackupSetupFailedNoOp);
                    return;
                };
                let action = keep(store, user_id, key).await;
                let failed = matches!(
                    action,
                    AppAction::KeptRecoveryKeyChanged {
                        state: KeptRecoveryKeyState::Failed,
                        ..
                    }
                );
                self.send_actions(vec![action]).await;
                if failed {
                    self.emit_failure(request_id, CoreFailure::StoreUnavailable);
                }
            }
            KeptRecoveryKeyOperation::Forget => {
                let owner = user_id.clone();
                let forgotten =
                    executor::spawn_blocking(move || store.forget_recovery_key(&owner)).await;
                if !matches!(forgotten, Ok(Ok(()))) {
                    // Still there as far as anyone knows.
                    self.emit_failure(request_id, CoreFailure::StoreUnavailable);
                    return;
                }
                self.send_actions(vec![AppAction::KeptRecoveryKeyChanged {
                    user_id,
                    state: KeptRecoveryKeyState::NotKept,
                }])
                .await;
            }
            KeptRecoveryKeyOperation::RecoverAndKeep { request } => {
                self.recover_with(request_id, request, true).await;
            }
            KeptRecoveryKeyOperation::RecoverWithKept => {
                let owner = user_id.clone();
                let loaded =
                    executor::spawn_blocking(move || store.kept_recovery_key(&owner)).await;
                let state = match loaded {
                    Ok(Ok(Some(key))) => {
                        let request = RecoveryRequest {
                            secret: AuthSecret::new(key.as_str()),
                        };
                        self.recover_with(request_id, request, false).await;
                        return;
                    }
                    Ok(Ok(None)) => KeptRecoveryKeyState::NotKept,
                    _ => KeptRecoveryKeyState::Failed,
                };
                self.send_actions(vec![AppAction::KeptRecoveryKeyChanged { user_id, state }])
                    .await;
                self.emit_failure(request_id, CoreFailure::StoreUnavailable);
            }
        }
    }

    async fn recover_with(&mut self, request_id: RequestId, request: RecoveryRequest, keep: bool) {
        if self.session_promoted {
            self.handle_recover_secure_backup(request_id, request, keep)
                .await;
            return;
        }
        self.send_actions(vec![AppAction::E2eeRecoverySubmitted {
            flow_id: request_id.sequence,
            request: request.clone(),
        }])
        .await;
        self.handle_submit_recovery(request_id, request, keep).await;
    }
}
