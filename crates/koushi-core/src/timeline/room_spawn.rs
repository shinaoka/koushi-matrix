//! Cancellable await of a committed main-room actor spawn (#2328).
//!
//! While the selected room's build/spawn is awaited, the manager keeps reading
//! its mailbox, control channel and navigation watch. Everything it reads is
//! parked in [`DeferredManagerIngress`] and replayed by the manager loop before
//! any new ingress. A switch to another room of the same account, an
//! unsubscribe/leave of this room, a navigation change away from it, or a
//! shutdown drops the spawn future, which withdraws its queued scheduler
//! waiter (`WaitingSlot::drop`) and releases its foreground demand
//! (`ForegroundDemandGuard::drop`).

use std::collections::VecDeque;

use futures_util::StreamExt;
use koushi_protocol::command::TimelineCommand;
use koushi_protocol::ids::{TimelineKey, TimelineKind};

use super::manager::{
    BuildActorError, TimelineManagerActor, TimelineManagerControl, TimelineMessage,
};

/// Ingress items observed while awaiting a cancellable room-actor spawn (#2328).
///
/// Replay invariant: the manager loop drains `control` before reading
/// `control_rx` and drains `messages` before reading `msg_rx`, each in arrival
/// order, so no observed item is dropped or reordered against later ingress.
#[derive(Default)]
pub(super) struct DeferredManagerIngress {
    pub(super) control: VecDeque<TimelineManagerControl>,
    pub(super) messages: VecDeque<TimelineMessage>,
}

pub(super) fn message_supersedes_room_spawn(msg: &TimelineMessage, key: &TimelineKey) -> bool {
    match msg {
        TimelineMessage::Shutdown { .. } => true,
        TimelineMessage::RoomLeft { room_id, .. } => room_id.as_str() == key.room_id(),
        TimelineMessage::Command(cmd)
        | TimelineMessage::CommandWithComposerFormatting { command: cmd, .. }
        | TimelineMessage::LeasedCommand { command: cmd, .. }
        | TimelineMessage::LeasedCommandWithComposerFormatting { command: cmd, .. } => match cmd {
            TimelineCommand::EnsureSubscribed { key: next_key, .. } => {
                matches!(next_key.kind, TimelineKind::Room { .. }) && next_key != key
            }
            TimelineCommand::Unsubscribe { key: unsub_key, .. } => unsub_key == key,
            _ => false,
        },
        _ => false,
    }
}

impl TimelineManagerActor {
    /// Await a committed main-room build/spawn while driving manager workers
    /// and cancelling immediately if the same account switches away from `key`
    /// or shuts down (#2328). Dropping `future` immediately withdraws any
    /// queued scheduler waiter and releases its foreground demand.
    pub(super) async fn await_room_spawn_cancellable<F: std::future::Future>(
        &mut self,
        key: &TimelineKey,
        future: F,
    ) -> Result<F::Output, BuildActorError> {
        #[expect(
            clippy::large_enum_variant,
            reason = "short-lived value moved once; boxing would add an allocation per completion"
        )]
        enum Driven {
            SendEnqueue(super::outbound_send::SendEnqueueWorkerCompletion),
            FocusedBuild(super::focused_build::FocusedBuildCompletion),
            Read(super::read_state::ReadWorkerCompletion),
            Typing(super::typing::TypingCompletion),
        }
        if let Some(receiver) = self.navigation_projection_rx.as_ref()
            && receiver.has_changed().unwrap_or(false)
            && receiver.borrow().room.as_ref().map(|room| &room.key) != Some(key)
        {
            return Err(BuildActorError::Superseded);
        }
        let mut future = Box::pin(future);
        let mut nav_watch = self.navigation_projection_rx.clone();
        // A closed `control_rx` or `msg_rx` only disables its arm; it does not
        // end this wait. That is safe because the in-flight build/spawn holds
        // no manager sender (`msg_tx` is cloned into the actor only for its
        // later run loop), so it cannot be waiting on either channel: it ends
        // on its own, through the scheduler, or through navigation. The manager
        // loop observes either closure after this returns. If a build ever
        // needs a manager channel, a closure here must cancel the spawn.
        let mut msg_rx_closed = false;
        let mut control_rx_closed = false;
        let mut driven = Vec::new();
        let output = loop {
            tokio::select! {
                biased;
                output = &mut future => break Ok(output),
                control = async {
                    match self.control_rx.as_mut() {
                        Some(receiver) => receiver.recv().await,
                        None => futures_util::future::pending().await,
                    }
                }, if !control_rx_closed => {
                    match control {
                        Some(control) => {
                            let is_shutdown =
                                matches!(control, TimelineManagerControl::Shutdown { .. });
                            self.deferred_ingress.control.push_back(control);
                            if is_shutdown {
                                break Err(BuildActorError::Superseded);
                            }
                        }
                        None => {
                            // Leave `control_rx` in place so the manager loop
                            // observes the closure itself and stops.
                            control_rx_closed = true;
                        }
                    }
                }
                nav_changed = async {
                    match nav_watch.as_mut() {
                        Some(receiver) => receiver.changed().await.ok(),
                        None => futures_util::future::pending().await,
                    }
                } => {
                    if nav_changed.is_some() {
                        let demand = nav_watch
                            .as_mut()
                            .expect("nav_watch present")
                            .borrow_and_update()
                            .clone();
                        if demand.room.as_ref().map(|room| &room.key) != Some(key) {
                            break Err(BuildActorError::Superseded);
                        }
                    } else {
                        nav_watch = None;
                    }
                }
                msg = self.msg_rx.recv(), if !msg_rx_closed => {
                    match msg {
                        Some(msg) => {
                            let cancels = message_supersedes_room_spawn(&msg, key);
                            self.deferred_ingress.messages.push_back(msg);
                            if cancels {
                                break Err(BuildActorError::Superseded);
                            }
                        }
                        None => {
                            msg_rx_closed = true;
                        }
                    }
                }
                worker = self.send_enqueue_workers.tasks.next(),
                    if !self.send_enqueue_workers.tasks.is_empty() => {
                    driven.extend(worker.map(Driven::SendEnqueue));
                }
                completion = self.focused_builds.tasks.next(),
                    if !self.focused_builds.tasks.is_empty() => {
                    driven.extend(completion.map(Driven::FocusedBuild));
                }
                completion = self.read_workers.tasks.next(),
                    if !self.read_workers.tasks.is_empty() => {
                    driven.extend(completion.map(Driven::Read));
                }
                retry = self.read_workers.retry_tasks.next(),
                    if !self.read_workers.retry_tasks.is_empty() => {
                    driven.extend(retry.map(Driven::Read));
                }
                completion = self.typing_lane.tasks.next(),
                    if !self.typing_lane.tasks.is_empty() => {
                    driven.extend(completion.map(Driven::Typing));
                }
                _ = super::outbound_send::poll_global_send_completion_observer(
                    &mut self.global_send_completion_observer_future,
                ) => {
                    self.global_send_completion_observer_future = None;
                }
            }
        };
        drop(future);
        for completion in driven {
            match completion {
                Driven::SendEnqueue(completion) => {
                    self.handle_send_enqueue_worker_completion(completion).await;
                }
                Driven::FocusedBuild(completion) => {
                    Box::pin(self.handle_focused_build_completion(completion)).await;
                }
                Driven::Read(completion) => self.handle_read_worker_completion(completion).await,
                Driven::Typing(completion) => self.handle_typing_completion(completion),
            }
        }
        output
    }
}
