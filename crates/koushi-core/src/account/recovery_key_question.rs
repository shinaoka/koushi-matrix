//! Asks, now and then, whether the user still knows where the recovery key is.

use koushi_protocol::{CoreFailure, RequestId, command::RecoveryKeyQuestionStep};
use koushi_state::{AppAction, RecoveryKeyQuestions};

use super::actor::AccountActor;
use crate::executor;

impl AccountActor {
    pub(super) async fn handle_recovery_key_question(
        &mut self,
        request_id: RequestId,
        step: RecoveryKeyQuestionStep,
    ) {
        let (Some(key_id), true) = (self.session_key_id.clone(), self.session_promoted) else {
            self.emit_failure(request_id, CoreFailure::SessionRequired);
            return;
        };
        let user_id = key_id.user_id.clone();
        let store = self.store.clone();
        let now = self.session_check_now_ms();
        let questions = executor::spawn_blocking(move || {
            let known = store.load_recovery_key_questions(&key_id);
            let next = match (step, known) {
                (RecoveryKeyQuestionStep::Check, Some(known)) => return Ok(known),
                (RecoveryKeyQuestionStep::Answered, Some(known)) => known.answered(now),
                _ => RecoveryKeyQuestions::starting(now),
            };
            store
                .save_recovery_key_questions(&key_id, next)
                .map(|()| next)
        })
        .await;
        let Ok(Ok(questions)) = questions else {
            self.emit_failure(request_id, CoreFailure::StoreUnavailable);
            return;
        };
        self.send_actions(vec![AppAction::RecoveryKeyQuestionChanged {
            user_id,
            due: questions.due(now),
        }])
        .await;
    }
}
