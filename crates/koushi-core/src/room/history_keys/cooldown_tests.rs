use super::*;
use matrix_sdk::{
    SessionMeta, SessionTokens,
    authentication::matrix::MatrixSession,
    ruma::{owned_device_id, owned_user_id},
    store::RoomLoadSettings,
};

fn pin(user: &str, device: &str) -> Pin {
    Pin {
        user: user.to_owned(),
        device: device.to_owned(),
        curve: format!("synthetic-curve-{device}"),
        ed: format!("synthetic-ed-{device}"),
        master: format!("synthetic-master-{device}"),
    }
}

fn attempt(pin: Pin, nonce_fill: char, expires: u64, receipt: Receipt) -> Attempt {
    Attempt {
        pin,
        nonce: std::iter::repeat_n(nonce_fill, 48).collect(),
        expires,
        confirmed: true,
        terminal: false,
        receipt,
    }
}

async fn test_recovery() -> (Recovery, mpsc::Receiver<Vec<AppAction>>) {
    let client = Client::builder()
        .homeserver_url("https://matrix.example.invalid")
        .build()
        .await
        .unwrap();
    client
        .matrix_auth()
        .restore_session(
            MatrixSession {
                meta: SessionMeta {
                    user_id: owned_user_id!("@recipient:example.invalid"),
                    device_id: owned_device_id!("RECIPIENTDEV"),
                },
                tokens: SessionTokens {
                    access_token: "synthetic".to_owned(), // secret-scan: allow (synthetic test credential)
                    refresh_token: None,
                },
            },
            RoomLoadSettings::default(),
        )
        .await
        .unwrap();
    let (actions, actions_rx) = mpsc::channel(16);
    let (events, _) = broadcast::channel(16);
    let recovery = Recovery {
        client,
        actions,
        events,
        ledger: Ledger::default(),
        diagnostics: HistoryKeyRecoveryDiagnostics::default(),
        room_rejections: BTreeMap::new(),
        import_pause: None,
        disclosure_pause: None,
        poisoned: AtomicBool::new(false),
        queries: BTreeMap::new(),
        startup_deadline: executor::Instant::now() + Duration::from_secs(120),
        automatic_attempted: BTreeSet::new(),
    };
    (recovery, actions_rx)
}

fn seeded_manual_episode(sent_at: u64, auto_at: u64, admin_receipt: Receipt) -> Pending {
    let admin = pin("@admin:example.invalid", "ADMINDEV");
    let regular = pin("@regular:example.invalid", "REGULARDEV");
    let expires = episode_expiry(now());
    let attempts = BTreeMap::from([
        (
            admin.key(),
            attempt(admin.clone(), 'a', expires, admin_receipt),
        ),
        (
            regular.key(),
            attempt(regular.clone(), 'b', expires, Receipt::default()),
        ),
    ]);
    Pending {
        expires,
        pins: vec![admin.clone(), regular.clone()],
        dispatch: vec![admin, regular],
        attempts,
        force_all: false,
        automatic: false,
        generation: 1,
        auto_at,
        sent_at,
        sent: true,
        received: 0,
        partial_reason: None,
        bytes_by_user: BTreeMap::new(),
        bytes: 0,
        unresolved: true,
    }
}

/// Regression for #1637 (tuwunel run 48749848724) and #1516 (synapse run 48674985421):
/// `history_key_request_stall previous_generation=0 expected_recipients=2 status=requested(recipients=1)
/// generation=2 ledger_generation=2 dispatch_pins=1 attempts=2 sent_at=<T> auto_at=<T>`.
///
/// After a manual request dispatches to both joined peers (generation 1, `sent_at=T`, `auto_at=0`),
/// a same-second automatic `recovery_window` trigger must respect `sent_at` cooldown and must NOT
/// advance generation to 2 or overwrite the manual dispatch with an admin-only request.
#[tokio::test(start_paused = true)]
async fn manual_request_cooldown_blocks_same_second_recovery_window_clobber() {
    let room = "!history:example.invalid";
    let (mut recovery, mut actions_rx) = test_recovery().await;
    let timestamp = now();
    recovery.ledger.generation = 1;
    recovery.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(timestamp, 0, Receipt::default()),
    );

    recovery
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;

    let pending = &recovery.ledger.rooms[room];
    assert_eq!(
        recovery.ledger.generation, 1,
        "automatic recovery_window must not clobber a just-sent manual request"
    );
    assert_eq!(pending.generation, 1);
    assert_eq!(pending.recipients(), 2);
    assert_eq!(pending.dispatch.len(), 2);
    assert_eq!(pending.attempts.len(), 2);
    assert_eq!(pending.auto_at, 0);
    assert!(pending.sent);
    assert!(
        actions_rx.try_recv().is_err(),
        "automatic recovery_window must not publish a superseding HistoryKeyRecoveryChanged action"
    );
}

/// A recent manual request (`sent_at` within `AUTO_COOLDOWN`, `auto_at=0`, no interrupted
/// chunk reservation) must also keep startup automatic retry within cooldown across a restart.
#[tokio::test(start_paused = true)]
async fn recent_manual_request_blocks_startup_automatic_retry_without_interrupted_receipt() {
    let room = "!history:example.invalid";
    let (mut recovery, mut actions_rx) = test_recovery().await;
    let recent = now().saturating_sub(60);
    recovery.ledger.generation = 1;
    recovery.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(recent, 0, Receipt::default()),
    );

    recovery
        .request(room.to_owned(), false, true, None, RequestTrigger::Startup)
        .await;

    let pending = &recovery.ledger.rooms[room];
    assert_eq!(recovery.ledger.generation, 1);
    assert_eq!(pending.generation, 1);
    assert_eq!(pending.recipients(), 2);
    assert_eq!(pending.auto_at, 0);
    assert!(actions_rx.try_recv().is_err());
}

/// Preserves `history_recovery_crash_replay` (`history_key_recovery_security.rs`):
/// if the requester crashed after durably reserving a chunk (before import completed),
/// startup retry must still admit once even though `sent_at` is recent, while a second
/// restart after `auto_at` is recorded must remain blocked by restart cooldown.
#[tokio::test(start_paused = true)]
async fn startup_automatic_retry_admits_interrupted_chunk_receipt_once() {
    let room = "!crash:example.invalid";
    let interrupted = Receipt {
        id: "c".repeat(48),
        count: 1,
        chunks: BTreeMap::from([(0, "synthetic-digest".to_owned())]),
        completed: BTreeSet::new(),
    };

    // Same-session recovery_window must still respect sent_at even with an incomplete receipt.
    let (mut same_session, mut same_session_actions) = test_recovery().await;
    same_session.ledger.generation = 1;
    same_session.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(now().saturating_sub(1), 0, interrupted.clone()),
    );
    same_session
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;
    assert_eq!(same_session.ledger.generation, 1);
    assert_eq!(same_session.ledger.rooms[room].auto_at, 0);
    assert!(same_session_actions.try_recv().is_err());

    // After restart, startup retry admits the interrupted durable reservation once.
    let (mut restarted, _restarted_actions) = test_recovery().await;
    restarted.ledger.generation = 1;
    restarted.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(now().saturating_sub(1), 0, interrupted.clone()),
    );
    restarted
        .request(room.to_owned(), false, true, None, RequestTrigger::Startup)
        .await;
    assert_eq!(restarted.ledger.generation, 2);
    let recorded_auto_at = restarted.ledger.rooms[room].auto_at;
    assert!(recorded_auto_at > 0);

    // A second restart after `auto_at` was recorded must obey restart cooldown.
    let (mut restarted_again, mut restarted_again_actions) = test_recovery().await;
    restarted_again.ledger.generation = 2;
    restarted_again.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(now().saturating_sub(1), recorded_auto_at, interrupted),
    );
    restarted_again
        .request(room.to_owned(), false, true, None, RequestTrigger::Startup)
        .await;
    assert_eq!(restarted_again.ledger.generation, 2);
    assert_eq!(restarted_again.ledger.rooms[room].auto_at, recorded_auto_at);
    assert!(restarted_again_actions.try_recv().is_err());
}

/// Preserves `history_recovery_startup_admin_retry` (`history_key_recovery_core.rs`):
/// once `AUTO_COOLDOWN` has elapsed since both `sent_at` and `auto_at`, startup retry admits.
#[tokio::test(start_paused = true)]
async fn startup_automatic_retry_admits_after_manual_cooldown_elapsed() {
    let room = "!history:example.invalid";
    let (mut recovery, _actions_rx) = test_recovery().await;
    let expired_cooldown = now().saturating_sub(AUTO_COOLDOWN);
    recovery.ledger.generation = 1;
    recovery.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(expired_cooldown, 0, Receipt::default()),
    );

    recovery
        .request(room.to_owned(), false, true, None, RequestTrigger::Startup)
        .await;

    assert_eq!(recovery.ledger.generation, 2);
    assert!(recovery.ledger.rooms[room].auto_at > 0);
}

/// A first-ever manual request that fails with `Failure::Network` never completes
/// dispatch (`sent == false`, `sent_at == 0`), so it must NOT block automatic
/// retry once online or on startup.
#[tokio::test]
async fn failed_manual_request_does_not_block_automatic_retry() {
    use matrix_sdk::{config::RequestConfig, ruma::room_id, test_utils::mocks::MatrixMockServer};

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| builder.request_config(RequestConfig::new().disable_retry()))
        .build()
        .await;
    let room_id = room_id!("!offline-manual:example.invalid");
    server.sync_joined_room(&client, room_id).await;
    let room = room_id.as_str();

    let (actions, _actions_rx) = mpsc::channel(16);
    let (events, _) = broadcast::channel(16);
    let mut same_session = Recovery {
        client,
        actions,
        events,
        ledger: Ledger::default(),
        diagnostics: HistoryKeyRecoveryDiagnostics::default(),
        room_rejections: BTreeMap::new(),
        import_pause: None,
        disclosure_pause: None,
        poisoned: AtomicBool::new(false),
        queries: BTreeMap::new(),
        startup_deadline: executor::Instant::now() + Duration::from_secs(120),
        automatic_attempted: BTreeSet::new(),
    };

    // First manual dispatch fails with `Failure::Network` on unmocked `/state`.
    same_session
        .request(room.to_owned(), false, false, None, RequestTrigger::Manual)
        .await;
    let failed_manual = same_session.ledger.rooms[room].clone();
    assert_eq!(same_session.ledger.generation, 1);
    assert!(!failed_manual.sent);
    assert_eq!(failed_manual.sent_at, 0);
    assert_eq!(failed_manual.partial_reason, Some(Failure::Network));

    // Same-session recovery_window retries when prior manual dispatch failed to send.
    same_session
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;
    assert_eq!(
        same_session.ledger.generation, 2,
        "failed first manual request (sent_at=0) must not suppress same-session recovery_window retry"
    );
    assert!(same_session.ledger.rooms[room].auto_at > 0);

    // Startup retry also admits after restart when prior manual dispatch failed to send.
    let (mut restarted, _actions_rx) = test_recovery().await;
    restarted.ledger.generation = 1;
    restarted
        .ledger
        .rooms
        .insert(room.to_owned(), failed_manual);
    restarted
        .request(room.to_owned(), false, true, None, RequestTrigger::Startup)
        .await;
    assert_eq!(
        restarted.ledger.generation, 2,
        "failed first manual request (sent_at=0) must not suppress startup automatic retry"
    );
    assert!(restarted.ledger.rooms[room].auto_at > 0);
}

/// A not-due automatic request must not consume the per-session `automatic_attempted` slot,
/// so once cooldown elapses a later automatic trigger in the same session still admits once.
#[tokio::test(start_paused = true)]
async fn not_due_automatic_request_does_not_consume_automatic_attempted_slot() {
    let room = "!not-due-slot:example.invalid";
    let (mut recovery, mut actions_rx) = test_recovery().await;
    let timestamp = now();
    recovery.ledger.generation = 1;
    recovery.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(timestamp, 0, Receipt::default()),
    );

    // First automatic call is within manual cooldown -> blocked without consuming the slot.
    recovery
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;
    assert_eq!(recovery.ledger.generation, 1);
    assert!(
        !recovery.automatic_attempted.contains(room),
        "not-due automatic request must not consume automatic_attempted"
    );
    assert!(actions_rx.try_recv().is_err());

    // Once sent_at ages past AUTO_COOLDOWN, a later trigger in the same session admits once.
    recovery.ledger.rooms.get_mut(room).unwrap().sent_at = timestamp.saturating_sub(AUTO_COOLDOWN);
    recovery
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;
    assert_eq!(recovery.ledger.generation, 2);
    assert!(recovery.automatic_attempted.contains(room));
    assert!(recovery.ledger.rooms[room].auto_at > 0);
}

/// Regression for PR #2402 review finding (a):
/// After a successful manual dispatch (2 recipients), a failed manual retry
/// (`Failure::Network`) sets `pending.sent = false`, which must NOT clear or
/// bypass the completed dispatch's `sent_at` cooldown: a subsequent automatic
/// `recovery_window` trigger must NOT replace the 2-recipient dispatch and must
/// not bump the generation.
#[tokio::test]
async fn failed_manual_retry_after_successful_dispatch_blocks_recovery_window_clobber() {
    use matrix_sdk::{config::RequestConfig, ruma::room_id, test_utils::mocks::MatrixMockServer};

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| builder.request_config(RequestConfig::new().disable_retry()))
        .build()
        .await;
    let room_id = room_id!("!failed-manual-retry:example.invalid");
    server.sync_joined_room(&client, room_id).await;
    let room = room_id.as_str();

    let (actions, mut actions_rx) = mpsc::channel(16);
    let (events, _) = broadcast::channel(16);
    let mut recovery = Recovery {
        client,
        actions,
        events,
        ledger: Ledger::default(),
        diagnostics: HistoryKeyRecoveryDiagnostics::default(),
        room_rejections: BTreeMap::new(),
        import_pause: None,
        disclosure_pause: None,
        poisoned: AtomicBool::new(false),
        queries: BTreeMap::new(),
        startup_deadline: executor::Instant::now() + Duration::from_secs(120),
        automatic_attempted: BTreeSet::new(),
    };

    // Seed an earlier completed 2-recipient manual dispatch (generation 1).
    let initial_sent_at = now();
    recovery.ledger.generation = 1;
    recovery.ledger.rooms.insert(
        room.to_owned(),
        seeded_manual_episode(initial_sent_at, 0, Receipt::default()),
    );

    // Trigger a manual retry (`force_all = true` bypasses the 60s coalescing window);
    // the unmocked `/state` endpoint fails with `Failure::Network`.
    recovery
        .request(room.to_owned(), true, false, None, RequestTrigger::Manual)
        .await;

    let failed_generation = recovery.ledger.generation;
    assert_eq!(failed_generation, 2);
    {
        let pending = &recovery.ledger.rooms[room];
        assert_eq!(pending.generation, failed_generation);
        assert!(!pending.sent);
        assert_eq!(pending.partial_reason, Some(Failure::Network));
        assert_eq!(pending.sent_at, initial_sent_at);
        assert_eq!(pending.recipients(), 2);
        assert_eq!(pending.dispatch.len(), 2);
        assert_eq!(pending.attempts.len(), 2);
        assert_eq!(pending.auto_at, 0);
    }
    while actions_rx.try_recv().is_ok() {}

    // A subsequent automatic `recovery_window` trigger must NOT clobber the
    // 2-recipient dispatch or bump the generation.
    recovery
        .request(
            room.to_owned(),
            false,
            true,
            None,
            RequestTrigger::RecoveryWindow,
        )
        .await;

    let pending = &recovery.ledger.rooms[room];
    assert_eq!(
        recovery.ledger.generation, failed_generation,
        "automatic recovery_window must not bump generation after a failed manual retry"
    );
    assert_eq!(pending.generation, failed_generation);
    assert_eq!(
        pending.recipients(),
        2,
        "automatic recovery_window must not replace the 2-recipient dispatch"
    );
    assert_eq!(pending.dispatch.len(), 2);
    assert_eq!(pending.attempts.len(), 2);
    assert_eq!(pending.auto_at, 0);
    assert!(
        actions_rx.try_recv().is_err(),
        "automatic recovery_window must not publish a superseding action"
    );
}
