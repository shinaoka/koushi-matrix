use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;

use koushi_sdk::MatrixLiveTailRefreshOutcome as LiveTailRefreshOutcome;

use crate::causal_projection::next_causal_projection_serial;

pub(crate) const FOREGROUND_LIVE_TAIL_LIMIT: u16 = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LiveTailFreshnessState {
    Unproven {
        epoch: u64,
    },
    Refreshing {
        epoch: u64,
        operation_generation: u64,
    },
    Fresh {
        epoch: u64,
    },
    Deferred {
        epoch: u64,
    },
    Retryable {
        epoch: u64,
    },
}

impl LiveTailFreshnessState {
    fn epoch(self) -> u64 {
        match self {
            Self::Unproven { epoch }
            | Self::Refreshing { epoch, .. }
            | Self::Fresh { epoch }
            | Self::Deferred { epoch }
            | Self::Retryable { epoch } => epoch,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LiveTailSchedulerAction<K> {
    Start {
        key: K,
        epoch: u64,
        operation_generation: u64,
        limit: u16,
    },
    CancelNetwork {
        key: K,
        operation_generation: u64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RunningLiveTailRefresh<K> {
    key: K,
    epoch: u64,
    operation_generation: u64,
}

pub(crate) struct LiveTailRefreshCoordinator<K> {
    active: Option<K>,
    states: HashMap<K, LiveTailFreshnessState>,
    running: Option<RunningLiveTailRefresh<K>>,
    delayed: VecDeque<K>,
    delayed_members: HashSet<K>,
    cancelled_active: Option<K>,
    operation_generation: u64,
}

impl<K> LiveTailRefreshCoordinator<K>
where
    K: Clone + Eq + Hash,
{
    pub(crate) fn new() -> Self {
        Self {
            active: None,
            states: HashMap::new(),
            running: None,
            delayed: VecDeque::new(),
            delayed_members: HashSet::new(),
            cancelled_active: None,
            operation_generation: 0,
        }
    }

    pub(crate) fn freshness(&self, key: &K) -> Option<LiveTailFreshnessState> {
        self.states.get(key).copied()
    }

    pub(crate) fn active_key(&self) -> Option<&K> {
        self.active.as_ref()
    }

    pub(crate) fn forget_inactive(&mut self, key: &K) -> Vec<LiveTailSchedulerAction<K>> {
        if self.active.as_ref() == Some(key) {
            return Vec::new();
        }
        self.states.remove(key);
        self.remove_delayed(key);
        self.clear_cancelled_active(key);
        let mut actions = Vec::new();
        if self
            .running
            .as_ref()
            .is_some_and(|running| &running.key == key)
            && let Some(running) = self.running.take()
        {
            actions.push(LiveTailSchedulerAction::CancelNetwork {
                key: running.key,
                operation_generation: running.operation_generation,
            });
        }
        actions.extend(self.schedule_next(None));
        actions
    }

    pub(crate) fn activate(&mut self, key: K, epoch: u64) -> Vec<LiveTailSchedulerAction<K>> {
        if self.known_epoch_is_newer(&key, epoch) {
            return Vec::new();
        }

        let old_active = self.active.replace(key.clone());
        self.remove_delayed(&key);
        let preserve_exhausted_retryable = next_causal_projection_serial(self.operation_generation)
            .is_none()
            && matches!(
                self.states.get(&key),
                Some(LiveTailFreshnessState::Retryable { epoch: known_epoch })
                    if *known_epoch == epoch
            );
        if !preserve_exhausted_retryable
            && !matches!(
            self.states.get(&key),
            Some(LiveTailFreshnessState::Unproven { epoch: known_epoch }
                | LiveTailFreshnessState::Refreshing { epoch: known_epoch, .. }
                | LiveTailFreshnessState::Fresh { epoch: known_epoch })
                if *known_epoch == epoch
            )
        {
            self.states
                .insert(key.clone(), LiveTailFreshnessState::Unproven { epoch });
        }
        self.clear_cancelled_active(&key);

        let mut actions = Vec::new();
        if self.unproven_epoch(&key).is_some()
            && self
                .running
                .as_ref()
                .is_some_and(|running| running.key != key || running.epoch != epoch)
            && let Some(cancel) = self.preempt_running()
        {
            actions.push(cancel);
        }

        if let Some(old_active) = old_active
            && old_active != key
            && !self.is_running(&old_active)
        {
            self.defer_if_pending(old_active);
        }

        actions.extend(self.schedule_next(None));
        actions
    }

    #[cfg(test)]
    pub(crate) fn mark_unproven(&mut self, key: K, epoch: u64) -> Vec<LiveTailSchedulerAction<K>> {
        if self.known_epoch_is_newer(&key, epoch) {
            return Vec::new();
        }

        match self.states.get(&key).copied() {
            Some(LiveTailFreshnessState::Fresh { epoch: known_epoch })
            | Some(LiveTailFreshnessState::Refreshing {
                epoch: known_epoch, ..
            }) if known_epoch == epoch => return Vec::new(),
            Some(LiveTailFreshnessState::Retryable { epoch: known_epoch })
                if known_epoch == epoch
                    && next_causal_projection_serial(self.operation_generation).is_none() =>
            {
                return Vec::new();
            }
            _ => {}
        }

        let mut actions = Vec::new();
        let fenced_replacement = if let Some(cancel) = self.fence_replaced_running(&key, epoch) {
            actions.push(cancel);
            true
        } else {
            false
        };
        let is_active = self.active.as_ref() == Some(&key);
        self.clear_cancelled_active(&key);
        self.states.insert(
            key.clone(),
            if is_active {
                LiveTailFreshnessState::Unproven { epoch }
            } else {
                LiveTailFreshnessState::Deferred { epoch }
            },
        );

        if !is_active {
            self.queue_delayed(key.clone());
            actions.extend(self.schedule_next(fenced_replacement.then_some(&key)));
            return actions;
        }

        if self
            .running
            .as_ref()
            .is_some_and(|running| running.key != key || running.epoch != epoch)
            && let Some(cancel) = self.preempt_running()
        {
            actions.push(cancel);
        }
        actions.extend(self.schedule_next(None));
        actions
    }

    pub(crate) fn mark_fresh(&mut self, key: K, epoch: u64) -> Vec<LiveTailSchedulerAction<K>> {
        if self.known_epoch_is_newer(&key, epoch) {
            return Vec::new();
        }

        self.states
            .insert(key.clone(), LiveTailFreshnessState::Fresh { epoch });
        self.remove_delayed(&key);
        self.clear_cancelled_active(&key);

        let mut actions = Vec::new();
        if self
            .running
            .as_ref()
            .is_some_and(|running| running.key == key && running.epoch <= epoch)
        {
            let running = self
                .running
                .take()
                .expect("matching live-tail refresh must still be running");
            actions.push(LiveTailSchedulerAction::CancelNetwork {
                key: running.key,
                operation_generation: running.operation_generation,
            });
        }
        actions.extend(self.schedule_next(None));
        actions
    }

    pub(crate) fn finish(
        &mut self,
        key: K,
        epoch: u64,
        operation_generation: u64,
        outcome: LiveTailRefreshOutcome,
    ) -> Vec<LiveTailSchedulerAction<K>> {
        let matches_running = self.running.as_ref().is_some_and(|running| {
            running.key == key
                && running.epoch == epoch
                && running.operation_generation == operation_generation
        });
        if !matches_running {
            return Vec::new();
        }
        self.running = None;

        let is_active = self.active.as_ref() == Some(&key);
        let next_state = match outcome {
            LiveTailRefreshOutcome::Unchanged
            | LiveTailRefreshOutcome::Advanced { .. }
            | LiveTailRefreshOutcome::Detached { .. } => LiveTailFreshnessState::Fresh { epoch },
            LiveTailRefreshOutcome::Cancelled if is_active => {
                LiveTailFreshnessState::Unproven { epoch }
            }
            LiveTailRefreshOutcome::Cancelled => LiveTailFreshnessState::Deferred { epoch },
            LiveTailRefreshOutcome::Stale | LiveTailRefreshOutcome::Failed if is_active => {
                LiveTailFreshnessState::Retryable { epoch }
            }
            LiveTailRefreshOutcome::Stale | LiveTailRefreshOutcome::Failed => {
                LiveTailFreshnessState::Deferred { epoch }
            }
        };
        self.states.insert(key.clone(), next_state);
        self.remove_delayed(&key);
        self.clear_cancelled_active(&key);
        if outcome == LiveTailRefreshOutcome::Cancelled && is_active {
            self.cancelled_active = Some(key);
        }
        self.schedule_next(None)
    }

    pub(crate) fn invalidate_epoch(
        &mut self,
        key: K,
        epoch: u64,
    ) -> Vec<LiveTailSchedulerAction<K>> {
        if self.known_epoch_is_newer(&key, epoch)
            || self
                .states
                .get(&key)
                .is_some_and(|state| state.epoch() == epoch)
        {
            return Vec::new();
        }

        let is_active = self.active.as_ref() == Some(&key);
        let mut actions = Vec::new();
        self.clear_cancelled_active(&key);

        if let Some(cancel) = self.fence_replaced_running(&key, epoch) {
            actions.push(cancel);
        }

        self.states.insert(
            key.clone(),
            if is_active {
                LiveTailFreshnessState::Unproven { epoch }
            } else {
                LiveTailFreshnessState::Deferred { epoch }
            },
        );

        if is_active {
            if self.running.is_some()
                && let Some(cancel) = self.preempt_running()
            {
                actions.push(cancel);
            }
            self.remove_delayed(&key);
            actions.extend(self.schedule_next(None));
        } else {
            self.queue_delayed(key.clone());
            actions.extend(self.schedule_next(Some(&key)));
        }

        actions
    }

    fn known_epoch_is_newer(&self, key: &K, epoch: u64) -> bool {
        self.states
            .get(key)
            .is_some_and(|state| state.epoch() > epoch)
    }

    fn recoverable_epoch(&self, key: &K) -> Option<u64> {
        match self.states.get(key) {
            Some(
                LiveTailFreshnessState::Unproven { epoch }
                | LiveTailFreshnessState::Deferred { epoch }
                | LiveTailFreshnessState::Retryable { epoch },
            ) => Some(*epoch),
            _ => None,
        }
    }

    fn unproven_epoch(&self, key: &K) -> Option<u64> {
        match self.states.get(key) {
            Some(LiveTailFreshnessState::Unproven { epoch }) => Some(*epoch),
            _ => None,
        }
    }

    fn deferred_epoch(&self, key: &K) -> Option<u64> {
        match self.states.get(key) {
            Some(LiveTailFreshnessState::Deferred { epoch }) => Some(*epoch),
            _ => None,
        }
    }

    fn is_running(&self, key: &K) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| &running.key == key)
    }

    fn fence_replaced_running(
        &mut self,
        key: &K,
        epoch: u64,
    ) -> Option<LiveTailSchedulerAction<K>> {
        let is_replaced = self
            .running
            .as_ref()
            .is_some_and(|running| &running.key == key && running.epoch != epoch);
        if !is_replaced {
            return None;
        }
        let running = self
            .running
            .take()
            .expect("replaced live-tail refresh must still be running");
        Some(LiveTailSchedulerAction::CancelNetwork {
            key: running.key,
            operation_generation: running.operation_generation,
        })
    }

    fn defer_if_pending(&mut self, key: K) {
        let Some(epoch) = self.recoverable_epoch(&key) else {
            return;
        };
        self.states
            .insert(key.clone(), LiveTailFreshnessState::Deferred { epoch });
        self.clear_cancelled_active(&key);
        self.queue_delayed(key);
    }

    fn preempt_running(&mut self) -> Option<LiveTailSchedulerAction<K>> {
        let running = self.running.take()?;
        let epoch_is_current = self
            .states
            .get(&running.key)
            .is_some_and(|state| state.epoch() == running.epoch);
        if epoch_is_current {
            self.states.insert(
                running.key.clone(),
                LiveTailFreshnessState::Deferred {
                    epoch: running.epoch,
                },
            );
            self.clear_cancelled_active(&running.key);
            self.queue_delayed(running.key.clone());
        }
        Some(LiveTailSchedulerAction::CancelNetwork {
            key: running.key,
            operation_generation: running.operation_generation,
        })
    }

    fn schedule_next(&mut self, skip: Option<&K>) -> Vec<LiveTailSchedulerAction<K>> {
        if self.running.is_some() {
            return Vec::new();
        }

        if let Some(active) = self.active.clone()
            && skip != Some(&active)
            && self.cancelled_active.as_ref() != Some(&active)
            && let Some(epoch) = self.unproven_epoch(&active)
        {
            return self.start(active, epoch).into_iter().collect();
        }

        let delayed_count = self.delayed.len();
        for _ in 0..delayed_count {
            let key = self
                .delayed
                .pop_front()
                .expect("delayed count must match queue contents");
            self.delayed_members.remove(&key);

            if skip == Some(&key) {
                self.queue_delayed(key);
                continue;
            }
            if self.active.as_ref() == Some(&key) {
                continue;
            }
            let Some(epoch) = self.deferred_epoch(&key) else {
                continue;
            };
            return self.start(key, epoch).into_iter().collect();
        }

        Vec::new()
    }

    fn start(&mut self, key: K, epoch: u64) -> Option<LiveTailSchedulerAction<K>> {
        debug_assert!(self.running.is_none());
        self.remove_delayed(&key);
        self.clear_cancelled_active(&key);
        let Some(next_operation_generation) =
            next_causal_projection_serial(self.operation_generation)
        else {
            self.states
                .insert(key, LiveTailFreshnessState::Retryable { epoch });
            return None;
        };
        self.operation_generation = next_operation_generation;
        let operation_generation = self.operation_generation;
        self.states.insert(
            key.clone(),
            LiveTailFreshnessState::Refreshing {
                epoch,
                operation_generation,
            },
        );
        self.running = Some(RunningLiveTailRefresh {
            key: key.clone(),
            epoch,
            operation_generation,
        });
        Some(LiveTailSchedulerAction::Start {
            key,
            epoch,
            operation_generation,
            limit: FOREGROUND_LIVE_TAIL_LIMIT,
        })
    }

    fn queue_delayed(&mut self, key: K) {
        if self.delayed_members.insert(key.clone()) {
            self.delayed.push_back(key);
        }
    }

    fn clear_cancelled_active(&mut self, key: &K) {
        if self.cancelled_active.as_ref() == Some(key) {
            self.cancelled_active = None;
        }
    }

    fn remove_delayed(&mut self, key: &K) {
        if self.delayed_members.remove(key) {
            self.delayed.retain(|queued| queued != key);
        }
    }
}

#[cfg(test)]
mod tests;
