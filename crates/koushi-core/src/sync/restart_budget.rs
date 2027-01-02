//! #2894: bound on SDK sync restarts that make no progress.
//!
//! In offline mode the SDK restarts both workers as soon as `/versions`
//! answers. That is right for a lost network, but a failure that belongs to
//! sync itself (a response the client cannot process, a request the server
//! refuses) comes back at once: the server is reachable, the position does not
//! move, and the workers cycle forever. This module counts such restarts and
//! decides who makes the next one; the observer in `sync.rs` executes it.
//!
//! The rules:
//!
//! - The first failure after progress is the SDK's: ordinary offline recovery
//!   is unchanged and has no added delay.
//! - From the second failure without progress the observer stops the SDK
//!   service and restarts it itself after a growing, capped pause, once the
//!   server answers `/versions`. Time spent unreachable is not a failure: only
//!   a restart that failed again is counted.
//! - After `MAX_STALLED_RESTARTS` such restarts the run fails with a
//!   restartable status. A failure known to be transient (transport, 5xx, rate
//!   limit, `M_UNKNOWN_POS`) is not ended: it keeps the capped pause, so a long
//!   server outage still heals without the user.
//! - Progress is a committed position advance of the connection that failed.
//!   An answer that repeats the position is not progress, and the other
//!   connection's answers say nothing about it, so neither resets its count.
//!   Only failures in close succession count as one stall.

use std::time::{Duration, Instant};

use koushi_protocol::failure::SyncFailureKind;
use matrix_sdk_ui::sync_service::PositionAdvances;

use crate::{
    SlidingSyncFailureDiagnostic, SlidingSyncFailureOrigin, SlidingSyncFailureRetryability,
};

use super::error_recovery::{SyncErrorClass, classify_sync_error};

/// Restarts Koushi makes between two position advances before it gives up.
pub(super) const MAX_STALLED_RESTARTS: u32 = 8;

#[cfg(not(test))]
const STALLED_RESTART_PAUSE_BASE: Duration = Duration::from_secs(2);
#[cfg(not(test))]
const STALLED_RESTART_PAUSE_CAP: Duration = Duration::from_secs(120);
#[cfg(test)]
const STALLED_RESTART_PAUSE_BASE: Duration = Duration::from_millis(10);
#[cfg(test)]
const STALLED_RESTART_PAUSE_CAP: Duration = Duration::from_millis(160);

/// Pause before stalled restart `attempt` (1-based).
pub(super) fn stalled_restart_pause(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(16);
    STALLED_RESTART_PAUSE_BASE
        .saturating_mul(2_u32.pow(exponent))
        .min(STALLED_RESTART_PAUSE_CAP)
}

/// A connection that failed less often than this is not in a restart loop, even
/// if its position never moved: on a quiet server every answer of a healthy
/// connection can repeat the position. Longer than the pause, the `/versions`
/// check and the long poll of one attempt together.
const STALL_MEMORY: Duration = Duration::from_secs(600);

/// Consecutive failures of one connection without progress.
#[derive(Debug, Default)]
struct ConnectionFailures {
    count: u32,
    /// The connection's position advances at the latest failure.
    advances: u64,
    last: Option<Instant>,
}

impl ConnectionFailures {
    fn failed(&mut self, advances: u64, now: Instant) -> u32 {
        let forgotten = self
            .last
            .is_some_and(|last| now.duration_since(last) > STALL_MEMORY);
        if advances > self.advances || forgotten {
            self.count = 0;
        }
        self.advances = advances;
        self.last = Some(now);
        self.count = self.count.saturating_add(1);
        self.count
    }
}

/// Consecutive failures without progress, counted per sync connection.
#[derive(Debug, Default)]
pub(super) struct RestartBudget {
    room_list: ConnectionFailures,
    encryption: ConnectionFailures,
    /// Losses that name no connection (`Terminated`, supervisor exits).
    owner: u32,
}

impl RestartBudget {
    /// Count one failure of `origin` and return its consecutive failures,
    /// including this one. `advances` is read at the failure, so an advance
    /// counts even when the observer never saw it as a signal, and an answer
    /// that left the position where it was does not count.
    pub(super) fn failed(
        &mut self,
        origin: SlidingSyncFailureOrigin,
        advances: PositionAdvances,
        now: Instant,
    ) -> u32 {
        match origin {
            SlidingSyncFailureOrigin::RoomList => self.room_list.failed(advances.room_list, now),
            SlidingSyncFailureOrigin::Encryption => {
                self.encryption.failed(advances.encryption, now)
            }
            SlidingSyncFailureOrigin::Supervisor | SlidingSyncFailureOrigin::None => {
                self.owner = self.owner.saturating_add(1);
                self.owner
            }
        }
    }

    /// Both connections answered after a replacement. Only the losses that name
    /// no connection end here: the connections' own counts need an advance.
    pub(super) fn replacement_proven(&mut self) {
        self.owner = 0;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StalledRestart {
    /// The SDK's offline mode restarts the workers.
    LeaveToSdk,
    /// The observer restarts them after `pause`.
    Pause(Duration),
    /// End the run with a restartable failure.
    GiveUp,
}

impl StalledRestart {
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::LeaveToSdk => "leave_to_sdk",
            Self::Pause(_) => "pause",
            Self::GiveUp => "give_up",
        }
    }

    pub(super) fn pause(self) -> Duration {
        match self {
            Self::Pause(pause) => pause,
            Self::LeaveToSdk | Self::GiveUp => Duration::ZERO,
        }
    }
}

/// Decide the restart after the `failures`-th consecutive failure (1-based).
pub(super) fn decide_stalled_restart(
    failures: u32,
    retryability: SlidingSyncFailureRetryability,
) -> StalledRestart {
    let attempt = failures.saturating_sub(1);
    if attempt == 0 {
        StalledRestart::LeaveToSdk
    } else if attempt > MAX_STALLED_RESTARTS
        && retryability != SlidingSyncFailureRetryability::Transient
    {
        StalledRestart::GiveUp
    } else {
        StalledRestart::Pause(stalled_restart_pause(attempt))
    }
}

/// The failure a run that gave up reports. Never `Auth`: this path has no
/// independent proof that the session was rejected (#2569), so the failure
/// stays restartable and locks nothing.
pub(super) fn stalled_failure_kind(diagnostic: &SlidingSyncFailureDiagnostic) -> SyncFailureKind {
    match classify_sync_error(diagnostic, false) {
        SyncErrorClass::Permanent(kind) => kind,
        SyncErrorClass::CredentialsRejected { .. }
        | SyncErrorClass::RefreshFailed
        | SyncErrorClass::Recoverable => SyncFailureKind::Http,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SlidingSyncFailureOrigin as Origin;
    use SlidingSyncFailureRetryability as Retryability;

    #[test]
    fn pauses_grow_to_the_cap_and_then_the_run_gives_up() {
        for retryability in [Retryability::Unknown, Retryability::Permanent] {
            assert_eq!(
                decide_stalled_restart(1, retryability),
                StalledRestart::LeaveToSdk
            );
            let pauses: Vec<_> = (2..=MAX_STALLED_RESTARTS + 1)
                .map(
                    |failures| match decide_stalled_restart(failures, retryability) {
                        StalledRestart::Pause(pause) => pause,
                        other => panic!("failure {failures}: {other:?}"),
                    },
                )
                .collect();
            assert_eq!(pauses[0], STALLED_RESTART_PAUSE_BASE);
            assert!(
                pauses
                    .windows(2)
                    .all(|pair| pair[1] == (pair[0] * 2).min(STALLED_RESTART_PAUSE_CAP))
            );
            assert_eq!(pauses.last(), Some(&STALLED_RESTART_PAUSE_CAP));
            assert_eq!(
                decide_stalled_restart(MAX_STALLED_RESTARTS + 2, retryability),
                StalledRestart::GiveUp
            );
        }
    }

    #[test]
    fn a_transient_failure_keeps_the_capped_pause() {
        for failures in [MAX_STALLED_RESTARTS + 2, 1_000, u32::MAX] {
            assert_eq!(
                decide_stalled_restart(failures, Retryability::Transient),
                StalledRestart::Pause(STALLED_RESTART_PAUSE_CAP)
            );
        }
    }

    fn advances(room_list: u64, encryption: u64) -> PositionAdvances {
        PositionAdvances {
            room_list,
            encryption,
        }
    }

    #[test]
    fn only_the_failing_connections_own_progress_resets_its_count() {
        let now = Instant::now();
        let mut budget = RestartBudget::default();
        assert_eq!(budget.failed(Origin::RoomList, advances(3, 1), now), 1);
        assert_eq!(budget.failed(Origin::RoomList, advances(3, 2), now), 2);
        assert_eq!(budget.failed(Origin::Encryption, advances(4, 2), now), 1);
        assert_eq!(budget.failed(Origin::Encryption, advances(5, 2), now), 2);
        budget.replacement_proven();
        assert_eq!(budget.failed(Origin::Encryption, advances(5, 2), now), 3);
        assert_eq!(budget.failed(Origin::Encryption, advances(5, 3), now), 1);
        assert_eq!(budget.failed(Origin::RoomList, advances(5, 3), now), 1);

        assert_eq!(budget.failed(Origin::None, advances(6, 4), now), 1);
        assert_eq!(budget.failed(Origin::Supervisor, advances(7, 5), now), 2);
        budget.replacement_proven();
        assert_eq!(budget.failed(Origin::None, advances(7, 5), now), 1);
    }

    /// Ten unrelated failures in a week on a quiet server are not a stall.
    #[test]
    fn rare_failures_at_one_position_do_not_add_up() {
        let start = Instant::now();
        let mut budget = RestartBudget::default();
        let at = advances(1, 1);
        assert_eq!(budget.failed(Origin::Encryption, at, start), 1);
        let soon = start + STALL_MEMORY;
        assert_eq!(budget.failed(Origin::Encryption, at, soon), 2);
        let later = soon + STALL_MEMORY + Duration::from_secs(1);
        assert_eq!(budget.failed(Origin::Encryption, at, later), 1);
    }

    #[test]
    fn giving_up_never_reports_an_authentication_failure() {
        use crate::{SlidingSyncFailureKind as Kind, SlidingSyncMatrixErrorKind as Matrix};

        for (kind, matrix_error_kind, expected) in [
            (Kind::Auth, Matrix::UnknownToken, SyncFailureKind::Http),
            (Kind::Auth, Matrix::Forbidden, SyncFailureKind::Http),
            (Kind::Http, Matrix::BadJson, SyncFailureKind::Http),
            (Kind::Store, Matrix::None, SyncFailureKind::Store),
            (Kind::Internal, Matrix::None, SyncFailureKind::Internal),
        ] {
            let diagnostic = SlidingSyncFailureDiagnostic {
                origin: Origin::RoomList,
                kind,
                matrix_error_kind,
                ..SlidingSyncFailureDiagnostic::default()
            };
            assert_eq!(stalled_failure_kind(&diagnostic), expected);
        }
    }
}
