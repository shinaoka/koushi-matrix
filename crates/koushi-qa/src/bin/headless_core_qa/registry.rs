use super::Duration;

pub(super) const ENV_HOMESERVER: &str = "KOUSHI_LOCAL_QA_HOMESERVER";

const ENV_SERVER_NAME: &str = "KOUSHI_LOCAL_QA_SERVER_NAME";

const ENV_SERVER_KIND: &str = "KOUSHI_LOCAL_QA_SERVER_KIND";

pub(super) const ENV_USER_A: &str = "KOUSHI_LOCAL_QA_USER_A";

pub(super) const ENV_PASSWORD_A: &str = "KOUSHI_LOCAL_QA_PASSWORD_A";

const ENV_USER_B: &str = "KOUSHI_LOCAL_QA_USER_B";

const ENV_PASSWORD_B: &str = "KOUSHI_LOCAL_QA_PASSWORD_B";

const ENV_USER_C: &str = "KOUSHI_LOCAL_QA_USER_C";

const ENV_QA_SCENARIO: &str = "KOUSHI_QA_SCENARIO";

const ENV_ALLOW_IDENTITY_RESET: &str = "KOUSHI_QA_ALLOW_IDENTITY_RESET";

pub(super) const ENV_E2EE_RECIPIENT_SECOND_DEVICE: &str = "KOUSHI_QA_E2EE_RECIPIENT_SECOND_DEVICE";

#[cfg(any(debug_assertions, feature = "qa-bin"))]
pub(super) const ENV_FILE_CREDENTIAL_STORE_DIR: &str = "KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR";

pub(super) const DEVICE_A: &str = "Koushi Core QA A";

pub(super) const DEVICE_B: &str = "Koushi Core QA B";

/// Maximum time to wait for a single event.
pub(super) const EVENT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) const GATE_RESTORE_READY_BUDGET: Duration = Duration::from_secs(10);

pub(super) const LOGIN_EVENT_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) const ROOM_LIST_EVENT_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) const TIMELINE_INITIAL_EVENT_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) const E2EE_EVENT_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) const SEND_QUEUE_EVENT_TIMEOUT: Duration = Duration::from_secs(300);

/// Deterministic per-stage ceiling inside the multi-stage orchestrator (`all`)
/// so a single hanging stage fails loudly with its own name instead of burning
/// through the outer runner budget.
pub(super) const AGGREGATE_STAGE_TIMEOUT: Duration = Duration::from_secs(180);

/// Per-stage ceiling for stages whose internal single-operation timeout is 180 s
/// (`LOGIN_EVENT_TIMEOUT` / `EXPORT_TIMEOUT`).
pub(super) const EXTENDED_STAGE_TIMEOUT: Duration = Duration::from_secs(240);

/// Per-stage ceiling for `TimelineStress` (focused-only; outside `all`).
pub(super) const TIMELINE_STRESS_STAGE_TIMEOUT: Duration = Duration::from_secs(540);

pub(super) const TIMELINE_UNSUBSCRIBE_SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) const TIMELINE_RECONNECT_EXPECTED_BODY_COUNT: usize = 21;

pub(super) const TIMELINE_RECONNECT_MIN_INITIAL_BODIES: usize = 20;

pub(super) const TIMELINE_RECONNECT_PAGINATE_EVENT_COUNT: u16 = 64;

pub(super) const THREAD_ROOT_BODY: &str = "Phase 11 QA thread root from A";

pub(super) const THREAD_REPLY_BODY: &str = "Phase 11 QA thread reply from B";

pub(super) const E2EE_KEY_BACKUP_SEED_BODY: &str = "Koushi E2EE key backup seed";

pub(super) const E2EE_SECOND_DEVICE_BODY: &str = "Koushi E2EE second-device delivery";

pub(super) const E2EE_MULTI_USER_MULTI_DEVICE_BODY: &str =
    "Koushi E2EE multi-user multi-device delivery";

const DEFAULT_STRESS_SPACE_COUNT: usize = 2;

const DEFAULT_STRESS_ROOMS_PER_SPACE: usize = 2;

const DEFAULT_STRESS_MESSAGES_PER_ROOM: usize = 8;

// The hard ceiling admits the required 100-room / 10,000-message stress
// characterization while keeping all caller-controlled fixture dimensions
// bounded (the empty-formatted probe adds one additional event).
const MAX_STRESS_SPACE_COUNT: usize = 10;

const MAX_STRESS_ROOMS_PER_SPACE: usize = 10;

const MAX_STRESS_MESSAGES_PER_ROOM: usize = 100;

const ENV_STRESS_SPACE_COUNT: &str = "KOUSHI_QA_STRESS_SPACES";

const ENV_STRESS_ROOMS_PER_SPACE: &str = "KOUSHI_QA_STRESS_ROOMS_PER_SPACE";

const ENV_STRESS_MESSAGES_PER_ROOM: &str = "KOUSHI_QA_STRESS_MESSAGES_PER_ROOM";

const ENV_STRESS_REPLAY_EXISTING: &str = "KOUSHI_QA_STRESS_REPLAY_EXISTING";

pub(super) const QA_WRONG_RECOVERY_SECRET: &str =
    "koushi-desktop-headless-qa-wrong-recovery-secret";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QaScenario {
    AvatarDemand,
    AccountNotifications,
    UserVerification,
    All,
    Safety,
    LoginSync,
    SessionStatus,
    CredentialHealth,
    NativeAttention,
    E2eeTrust,
    E2eeLoginStore,
    DeviceCleanup,
    GateRestore,
    GateNegative,
    GateNoProof,
    InvitesDm,
    RoomSpace,
    Directory,
    RoomManagement,
    RoomPeopleProjection,
    Timeline,
    TimelineReconnect,
    TimelineStress,
    Activity,
    Composer,
    Reply,
    Media,
    LiveSignals,
    Thread,
    ThreadRoomRead,
    EditRedactSearch,
    RedactEditConvergence,
    SearchCrawler,
    SearchCrawlerCatchup,
    SearchIndexingPolicy,
    RoomHistoryExport,
    ScheduledSend,
    SendQueue,
    RestoreCleanup,
    LinkPreview,
    ReadStateConvergence,
    HiddenStateAcl,
    ThreadLateJoiner,
    ThreadReceiptFreshSession,
    HistoryKeyRecoveryWindow,
    IdleSyncGapInspection,
    ScrollBackCachedHistory,
    InactiveRoomHistory,
    NotificationDelivery,
    McpMessageActions,
    CachedReadBeforeFirstSync,
    SavedMessages,
    ImagePacks,
    Polls,
    GifPicker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QaStage {
    AvatarDemand,
    AccountNotifications,
    UserVerification,
    Safety,
    LoginSync,
    SessionStatus,
    CredentialHealth,
    NativeAttention,
    E2eeTrust,
    E2eeLoginStore,
    DeviceCleanup,
    GateRestore,
    GateNegative,
    GateNoProof,
    InvitesDm,
    RoomSpace,
    Directory,
    RoomManagement,
    RoomPeopleProjection,
    Timeline,
    TimelineReconnect,
    TimelineStress,
    Activity,
    Composer,
    Reply,
    Media,
    LiveSignals,
    Thread,
    EditRedactSearch,
    RedactEditConvergence,
    SearchCrawler,
    SearchCrawlerCatchup,
    SearchIndexingPolicy,
    RoomHistoryExport,
    ScheduledSend,
    SendQueue,
    RestoreCleanup,
    LinkPreview,
    ReadStateConvergence,
    HiddenStateAcl,
    ThreadLateJoiner,
    ThreadReceiptFreshSession,
    HistoryKeyRecoveryWindow,
    IdleSyncGapInspection,
    ScrollBackCachedHistory,
    InactiveRoomHistory,
    NotificationDelivery,
    McpMessageActions,
    CachedReadBeforeFirstSync,
    SavedMessages,
    ImagePacks,
    Polls,
    GifPicker,
}

impl QaStage {
    /// Canonical lowercase snake_case stage name emitted in timeout errors so
    /// the runner and nightly issue reporter can attribute a stall to a named
    /// scenario even before that stage prints its first progress token.
    pub(super) fn slug(self) -> &'static str {
        match self {
            Self::AvatarDemand => "avatar_demand",
            Self::AccountNotifications => "account_notifications",
            Self::UserVerification => "user_verification",
            Self::Safety => "safety",
            Self::LoginSync => "login_sync",
            Self::SessionStatus => "session_status",
            Self::CredentialHealth => "credential_health",
            Self::NativeAttention => "native_attention",
            Self::E2eeTrust => "e2ee_trust",
            Self::E2eeLoginStore => "e2ee_login_store",
            Self::DeviceCleanup => "device_cleanup",
            Self::GateRestore => "gate_restore",
            Self::GateNegative => "gate_negative",
            Self::GateNoProof => "gate_no_proof",
            Self::InvitesDm => "invites_dm",
            Self::RoomSpace => "room_space",
            Self::Directory => "directory",
            Self::RoomManagement => "room_management",
            Self::RoomPeopleProjection => "room_people_projection",
            Self::Timeline => "timeline",
            Self::TimelineReconnect => "timeline_reconnect",
            Self::TimelineStress => "timeline_stress",
            Self::Activity => "activity",
            Self::Composer => "composer",
            Self::Reply => "reply",
            Self::Media => "media",
            Self::LiveSignals => "live_signals",
            Self::Thread => "thread",
            Self::EditRedactSearch => "edit_redact_search",
            Self::RedactEditConvergence => "redact_edit_convergence",
            Self::SearchCrawler => "search_crawler",
            Self::SearchCrawlerCatchup => "search_crawler_catchup",
            Self::SearchIndexingPolicy => "search_indexing_policy",
            Self::RoomHistoryExport => "room_history_export",
            Self::ScheduledSend => "scheduled_send",
            Self::SendQueue => "send_queue",
            Self::RestoreCleanup => "restore_cleanup",
            Self::LinkPreview => "link_preview",
            Self::ReadStateConvergence => "read_state_convergence",
            Self::HiddenStateAcl => "hidden_state_acl",
            Self::ThreadLateJoiner => "thread_late_joiner",
            Self::ThreadReceiptFreshSession => "thread_receipt_fresh_session",
            Self::HistoryKeyRecoveryWindow => "history_key_recovery_window",
            Self::IdleSyncGapInspection => "idle_sync_gap_inspection",
            Self::ScrollBackCachedHistory => "scroll_back_cached_history",
            Self::InactiveRoomHistory => "inactive_room_history",
            Self::NotificationDelivery => "notification_delivery",
            Self::McpMessageActions => "mcp_message_actions",
            Self::CachedReadBeforeFirstSync => "cached_read_before_first_sync",
            Self::SavedMessages => "saved_messages",
            Self::ImagePacks => "image_packs",
            Self::Polls => "polls",
            Self::GifPicker => "gif_picker",
        }
    }

    /// Deterministic per-stage timeout inside the multi-stage orchestrator.
    /// Every stage stays strictly below the 600 s single-scenario ceiling while
    /// leaving room for each stage's documented internal operation timeouts, so
    /// a hung stage exits with its own stage name instead of an anonymous
    /// `timeout all`.
    pub(super) const fn stage_timeout(self) -> Duration {
        match self {
            Self::LoginSync | Self::RoomHistoryExport => EXTENDED_STAGE_TIMEOUT,
            Self::SendQueue => SEND_QUEUE_EVENT_TIMEOUT,
            Self::TimelineStress => TIMELINE_STRESS_STAGE_TIMEOUT,
            _ => AGGREGATE_STAGE_TIMEOUT,
        }
    }
}

/// Which headless local QA stages cover a registered scenario (#2245).
///
/// The local QA runner starts two stage sets against one disposable homeserver:
/// the fixed `headless-local-qa` Matrix SDK suite, which runs the same login,
/// create/join and send/receive operations for every name, and the Core
/// scenario itself, which only runs with `--core`. Which of them says anything
/// about a name used to be two hand-written lists in
/// `scripts/desktop-headless-local-qa.mjs`, so a scenario added here could
/// leave both stale: a core-only name missing from the skip list ran the generic
/// SDK suite and exited 0 without `--core`.
///
/// This is lane contract data, not binary behaviour. `scenarioCoverage` in
/// `scripts/lib/headless-qa-lanes.mjs` parses `QaScenario::coverage`, and the
/// runner derives its `--list`, its usage text, its fixed-SDK-stage skip and
/// its `--core` admission guards from it. Keep one
/// `Self::Variant => QaCoverage::Role,` line per scenario and keep the match
/// exhaustive: a scenario added to this enum must be classified before it
/// compiles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QaCoverage {
    /// The fixed SDK suite still runs and the name is admitted without `--core`.
    SdkSuite,
    /// The fixed SDK suite still runs, but only the Core stage proves this name,
    /// so admission requires `--core` (#2079).
    SdkSuiteRequiringCore,
    /// The fixed SDK suite exercises nothing this name is about, so the runner
    /// skips it; only the Core stage covers the name, so admission requires
    /// `--core`.
    CoreOnly,
}

impl QaCoverage {
    /// The runner skips its fixed SDK stage for this scenario.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn skips_fixed_sdk_suite(self) -> bool {
        matches!(self, Self::CoreOnly)
    }

    /// Admission requires `--core` for this scenario.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn requires_core(self) -> bool {
        !matches!(self, Self::SdkSuite)
    }
}

/// Refuse to run against the OS keychain. Debug and qa-bin release builds both
/// check the env var and the structurally resolved backend before any login.
pub(super) fn assert_file_credential_store_active() -> Result<(), String> {
    #[cfg(any(debug_assertions, feature = "qa-bin"))]
    {
        if std::env::var_os(ENV_FILE_CREDENTIAL_STORE_DIR).is_none() {
            return Err(format!(
                "core QA refuses to run against the OS keychain: {ENV_FILE_CREDENTIAL_STORE_DIR} is not set"
            ));
        }
        if !koushi_store::resolved_credential_backend_is_file_dir() {
            return Err(
                "core QA refuses to run against the OS keychain: resolved credential \
                 store backend is not the file-dir backend"
                    .to_owned(),
            );
        }
        Ok(())
    }

    #[cfg(not(any(debug_assertions, feature = "qa-bin")))]
    {
        Err(
            "core QA refuses to run against the OS keychain: release builds have no \
             file credential store backend"
                .to_owned(),
        )
    }
}

impl QaScenario {
    pub(super) fn from_env() -> Result<Self, String> {
        match std::env::var(ENV_QA_SCENARIO) {
            Ok(value) => Self::from_env_value(&value),
            Err(_) => Ok(Self::All),
        }
    }

    pub(super) fn from_env_value(value: &str) -> Result<Self, String> {
        match value {
            "all" => Ok(Self::All),
            "safety" => Ok(Self::Safety),
            "login_sync" => Ok(Self::LoginSync),
            "session_status" => Ok(Self::SessionStatus),
            "credential_health" => Ok(Self::CredentialHealth),
            "native_attention" => Ok(Self::NativeAttention),
            "e2ee_trust" => Ok(Self::E2eeTrust),
            "e2ee_login_store" => Ok(Self::E2eeLoginStore),
            "device_cleanup" => Ok(Self::DeviceCleanup),
            "gate_restore" => Ok(Self::GateRestore),
            "gate_negative" => Ok(Self::GateNegative),
            "gate_no_proof" => Ok(Self::GateNoProof),
            "invites_dm" => Ok(Self::InvitesDm),
            "room_space" => Ok(Self::RoomSpace),
            "directory" => Ok(Self::Directory),
            "room_management" => Ok(Self::RoomManagement),
            "room_people_projection" => Ok(Self::RoomPeopleProjection),
            "timeline" => Ok(Self::Timeline),
            "timeline_reconnect" => Ok(Self::TimelineReconnect),
            "timeline_stress" => Ok(Self::TimelineStress),
            "activity" => Ok(Self::Activity),
            "composer" => Ok(Self::Composer),
            "reply" => Ok(Self::Reply),
            "media" => Ok(Self::Media),
            "live_signals" => Ok(Self::LiveSignals),
            "thread" => Ok(Self::Thread),
            "thread_room_read" => Ok(Self::ThreadRoomRead),
            "edit_redact_search" => Ok(Self::EditRedactSearch),
            "redact_edit_convergence" => Ok(Self::RedactEditConvergence),
            "search_crawler" => Ok(Self::SearchCrawler),
            "search_crawler_catchup" => Ok(Self::SearchCrawlerCatchup),
            "search_indexing_policy" => Ok(Self::SearchIndexingPolicy),
            "room_history_export" => Ok(Self::RoomHistoryExport),
            "scheduled_send" => Ok(Self::ScheduledSend),
            "send_queue" => Ok(Self::SendQueue),
            "restore_cleanup" => Ok(Self::RestoreCleanup),
            "link_preview" => Ok(Self::LinkPreview),
            "read_state_convergence" => Ok(Self::ReadStateConvergence),
            "hidden_state_acl" => Ok(Self::HiddenStateAcl),
            "thread_late_joiner" => Ok(Self::ThreadLateJoiner),
            "thread_receipt_fresh_session" => Ok(Self::ThreadReceiptFreshSession),
            "history_key_recovery_window" => Ok(Self::HistoryKeyRecoveryWindow),
            "idle_sync_gap_inspection" => Ok(Self::IdleSyncGapInspection),
            "scroll_back_cached_history" => Ok(Self::ScrollBackCachedHistory),
            "inactive_room_history" => Ok(Self::InactiveRoomHistory),
            "notification_delivery" => Ok(Self::NotificationDelivery),
            "mcp_message_actions" => Ok(Self::McpMessageActions),
            "cached_read_before_first_sync" => Ok(Self::CachedReadBeforeFirstSync),
            "avatar_demand" => Ok(Self::AvatarDemand),
            "account_notifications" => Ok(Self::AccountNotifications),
            "user_verification" => Ok(Self::UserVerification),
            "saved_messages" => Ok(Self::SavedMessages),
            "image_packs" => Ok(Self::ImagePacks),
            "polls" => Ok(Self::Polls),
            "gif_picker" => Ok(Self::GifPicker),
            other => Err(format!(
                "{ENV_QA_SCENARIO} must be one of all, safety, login_sync, session_status, credential_health, native_attention, e2ee_trust, e2ee_login_store, device_cleanup, invites_dm, room_space, directory, room_management, room_people_projection, timeline, timeline_reconnect, timeline_stress, activity, composer, reply, media, live_signals, thread, edit_redact_search, redact_edit_convergence, search_crawler, search_crawler_catchup, search_indexing_policy, room_history_export, scheduled_send, restore_cleanup, link_preview, read_state_convergence, hidden_state_acl, thread_late_joiner, thread_receipt_fresh_session, history_key_recovery_window, idle_sync_gap_inspection, scroll_back_cached_history, inactive_room_history, avatar_demand, account_notifications, user_verification, notification_delivery, mcp_message_actions, saved_messages, image_packs, polls, gif_picker; got {other}"
            )),
        }
    }

    /// The headless local QA lane contract for this scenario: which stages
    /// cover it and whether `--core` is required (#2245). See [`QaCoverage`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn coverage(self) -> QaCoverage {
        match self {
            Self::AvatarDemand => QaCoverage::CoreOnly,
            Self::AccountNotifications => QaCoverage::CoreOnly,
            Self::UserVerification => QaCoverage::CoreOnly,
            Self::All => QaCoverage::SdkSuite,
            Self::Safety => QaCoverage::SdkSuite,
            Self::LoginSync => QaCoverage::SdkSuite,
            Self::SessionStatus => QaCoverage::SdkSuite,
            Self::CredentialHealth => QaCoverage::SdkSuite,
            Self::NativeAttention => QaCoverage::SdkSuite,
            Self::E2eeTrust => QaCoverage::SdkSuite,
            Self::E2eeLoginStore => QaCoverage::SdkSuite,
            Self::DeviceCleanup => QaCoverage::SdkSuite,
            Self::GateRestore => QaCoverage::SdkSuite,
            Self::GateNegative => QaCoverage::SdkSuite,
            Self::GateNoProof => QaCoverage::SdkSuite,
            Self::InvitesDm => QaCoverage::SdkSuite,
            Self::RoomSpace => QaCoverage::SdkSuite,
            Self::Directory => QaCoverage::SdkSuite,
            Self::RoomManagement => QaCoverage::SdkSuite,
            Self::RoomPeopleProjection => QaCoverage::SdkSuite,
            Self::Timeline => QaCoverage::SdkSuite,
            Self::TimelineReconnect => QaCoverage::SdkSuite,
            Self::TimelineStress => QaCoverage::CoreOnly,
            Self::Activity => QaCoverage::SdkSuite,
            Self::Composer => QaCoverage::SdkSuite,
            Self::Reply => QaCoverage::SdkSuite,
            Self::Media => QaCoverage::SdkSuite,
            Self::LiveSignals => QaCoverage::SdkSuite,
            Self::Thread => QaCoverage::SdkSuite,
            Self::ThreadRoomRead => QaCoverage::CoreOnly,
            Self::EditRedactSearch => QaCoverage::SdkSuite,
            Self::RedactEditConvergence => QaCoverage::SdkSuiteRequiringCore,
            Self::SearchCrawler => QaCoverage::SdkSuite,
            Self::SearchCrawlerCatchup => QaCoverage::SdkSuiteRequiringCore,
            Self::SearchIndexingPolicy => QaCoverage::CoreOnly,
            Self::RoomHistoryExport => QaCoverage::SdkSuite,
            Self::ScheduledSend => QaCoverage::SdkSuite,
            Self::SendQueue => QaCoverage::SdkSuite,
            Self::RestoreCleanup => QaCoverage::SdkSuite,
            Self::LinkPreview => QaCoverage::SdkSuite,
            Self::ReadStateConvergence => QaCoverage::SdkSuiteRequiringCore,
            Self::HiddenStateAcl => QaCoverage::SdkSuiteRequiringCore,
            Self::ThreadLateJoiner => QaCoverage::SdkSuiteRequiringCore,
            Self::ThreadReceiptFreshSession => QaCoverage::SdkSuiteRequiringCore,
            Self::HistoryKeyRecoveryWindow => QaCoverage::CoreOnly,
            Self::IdleSyncGapInspection => QaCoverage::SdkSuite,
            Self::ScrollBackCachedHistory => QaCoverage::CoreOnly,
            Self::InactiveRoomHistory => QaCoverage::CoreOnly,
            Self::NotificationDelivery => QaCoverage::CoreOnly,
            Self::McpMessageActions => QaCoverage::SdkSuiteRequiringCore,
            Self::CachedReadBeforeFirstSync => QaCoverage::SdkSuiteRequiringCore,
            Self::SavedMessages => QaCoverage::CoreOnly,
            Self::ImagePacks => QaCoverage::CoreOnly,
            Self::Polls => QaCoverage::CoreOnly,
            Self::GifPicker => QaCoverage::CoreOnly,
        }
    }

    pub(super) fn should_run_stage(self, stage: QaStage) -> bool {
        match self {
            Self::All => !matches!(
                stage,
                QaStage::TimelineReconnect
                    | QaStage::TimelineStress
                    | QaStage::DeviceCleanup
                    | QaStage::ReadStateConvergence
                    | QaStage::HiddenStateAcl
                    | QaStage::SearchCrawlerCatchup
                    | QaStage::SearchIndexingPolicy
                    | QaStage::ThreadLateJoiner
                    | QaStage::ThreadReceiptFreshSession
                    | QaStage::HistoryKeyRecoveryWindow
                    | QaStage::AvatarDemand
                    | QaStage::AccountNotifications
                    | QaStage::UserVerification
                    | QaStage::IdleSyncGapInspection
                    | QaStage::ScrollBackCachedHistory
                    | QaStage::InactiveRoomHistory
                    | QaStage::NotificationDelivery
                    | QaStage::McpMessageActions
                    | QaStage::CachedReadBeforeFirstSync
                    | QaStage::SavedMessages
                    | QaStage::ImagePacks
                    | QaStage::Polls
                    | QaStage::GifPicker
            ),
            Self::Safety => matches!(stage, QaStage::Safety),
            Self::UserVerification => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::UserVerification
            ),
            Self::AccountNotifications => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::AccountNotifications
            ),
            Self::LoginSync => matches!(stage, QaStage::Safety | QaStage::LoginSync),
            Self::SessionStatus => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::SessionStatus
            ),
            Self::CredentialHealth => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::CredentialHealth
            ),
            Self::NativeAttention => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::NativeAttention
            ),
            Self::E2eeTrust => {
                matches!(
                    stage,
                    QaStage::Safety | QaStage::LoginSync | QaStage::E2eeTrust
                )
            }
            Self::E2eeLoginStore => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::E2eeLoginStore
            ),
            Self::DeviceCleanup => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::DeviceCleanup
            ),
            Self::GateRestore => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::GateRestore
            ),
            Self::GateNegative => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::GateNegative
            ),
            Self::GateNoProof => matches!(stage, QaStage::Safety | QaStage::GateNoProof),
            Self::InvitesDm => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::InvitesDm
            ),
            Self::RoomSpace => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::RoomSpace
            ),
            Self::Directory => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::Directory
            ),
            Self::RoomManagement => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::RoomSpace | QaStage::RoomManagement
            ),
            Self::RoomPeopleProjection => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::RoomPeopleProjection
            ),
            Self::Timeline => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::RoomSpace | QaStage::Timeline
            ),
            Self::TimelineReconnect => {
                matches!(stage, QaStage::Safety | QaStage::TimelineReconnect)
            }
            Self::TimelineStress => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::TimelineStress
            ),
            Self::Activity => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Activity
            ),
            Self::Composer => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Composer
            ),
            Self::Reply => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Composer
                    | QaStage::Reply
            ),
            Self::Media => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Media
            ),
            Self::LiveSignals => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::LiveSignals
            ),
            Self::ThreadRoomRead => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Thread
            ),
            Self::Thread => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Reply
                    | QaStage::Thread
            ),
            Self::EditRedactSearch => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::EditRedactSearch
            ),
            Self::RedactEditConvergence => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Thread
                    | QaStage::EditRedactSearch
                    | QaStage::RedactEditConvergence
            ),
            Self::SearchCrawler => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::EditRedactSearch
                    | QaStage::SearchCrawler
            ),
            Self::RoomHistoryExport => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::RoomHistoryExport
            ),
            Self::ScheduledSend => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::ScheduledSend
            ),
            Self::SendQueue => matches!(
                stage,
                QaStage::Safety | QaStage::LoginSync | QaStage::SendQueue
            ),
            Self::RestoreCleanup => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::EditRedactSearch
                    | QaStage::RestoreCleanup
            ),
            Self::LinkPreview => matches!(
                stage,
                QaStage::Safety
                    | QaStage::LoginSync
                    | QaStage::RoomSpace
                    | QaStage::Timeline
                    | QaStage::Composer
                    | QaStage::LinkPreview
            ),
            Self::AvatarDemand => matches!(stage, QaStage::Safety | QaStage::AvatarDemand),
            Self::ReadStateConvergence => {
                matches!(stage, QaStage::Safety | QaStage::ReadStateConvergence)
            }
            Self::CachedReadBeforeFirstSync => {
                matches!(stage, QaStage::Safety | QaStage::CachedReadBeforeFirstSync)
            }
            Self::HiddenStateAcl => matches!(stage, QaStage::Safety | QaStage::HiddenStateAcl),
            Self::HistoryKeyRecoveryWindow => {
                matches!(stage, QaStage::Safety | QaStage::HistoryKeyRecoveryWindow)
            }
            Self::ThreadLateJoiner => matches!(stage, QaStage::Safety | QaStage::ThreadLateJoiner),
            Self::ThreadReceiptFreshSession => {
                matches!(stage, QaStage::Safety | QaStage::ThreadReceiptFreshSession)
            }
            Self::NotificationDelivery => {
                matches!(stage, QaStage::Safety | QaStage::NotificationDelivery)
            }
            Self::McpMessageActions => {
                matches!(stage, QaStage::Safety | QaStage::McpMessageActions)
            }
            Self::SavedMessages => {
                matches!(stage, QaStage::Safety | QaStage::SavedMessages)
            }
            Self::ImagePacks => {
                matches!(stage, QaStage::Safety | QaStage::ImagePacks)
            }
            Self::Polls => {
                matches!(stage, QaStage::Safety | QaStage::Polls)
            }
            Self::GifPicker => {
                matches!(stage, QaStage::Safety | QaStage::GifPicker)
            }
            Self::IdleSyncGapInspection => {
                matches!(stage, QaStage::Safety | QaStage::IdleSyncGapInspection)
            }
            Self::ScrollBackCachedHistory => {
                matches!(stage, QaStage::Safety | QaStage::ScrollBackCachedHistory)
            }
            Self::InactiveRoomHistory => {
                matches!(stage, QaStage::Safety | QaStage::InactiveRoomHistory)
            }
            Self::SearchCrawlerCatchup => {
                matches!(stage, QaStage::Safety | QaStage::SearchCrawlerCatchup)
            }
            Self::SearchIndexingPolicy => {
                matches!(stage, QaStage::Safety | QaStage::SearchIndexingPolicy)
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn suppress_matrix_identifiers(self) -> bool {
        let _ = self;
        true
    }
}

pub(super) fn scenario_preflight_error(scenario: QaScenario) -> Result<(), String> {
    let _ = scenario;
    Ok(())
}

pub(super) fn tokens_for_stage(stage: QaStage) -> &'static [&'static str] {
    match stage {
        QaStage::Safety => &["safety=ok"],
        QaStage::LoginSync => &["login_sync=ok"],
        QaStage::SessionStatus => &[
            "session_status_checking=ok",
            "session_status_ready=ok",
            "session_status_device=ok",
            "session_status=ok",
        ],
        QaStage::CredentialHealth => &["credential_health=ok", "fail_closed=ok"],
        QaStage::NativeAttention => &[
            "notification_candidate=ok",
            "badge_state=ok",
            "suppress_focus=ok",
            "clear_badge=ok",
        ],
        QaStage::E2eeTrust => &[
            "joined_room_restore=ok",
            "e2ee_second_device_decrypt=ok",
            "e2ee_multi_user_multi_device_decrypt=ok",
            "e2ee_unverified_peer_send_nonblocking=ok",
            "e2ee_blocked_device_withheld=ok",
            "e2ee_trust=ok",
        ],
        QaStage::E2eeLoginStore => &[
            "e2ee_login_store_forced_rotation_index0=ok",
            "e2ee_login_store_fresh_offline_index0=ok",
            "e2ee_login_store_restore_offline_index0=ok",
            "e2ee_login_store_restart_offline_index0=ok",
            "e2ee_login_store_reauth_offline_index0=ok",
            "e2ee_login_store_online_index0=ok",
            "e2ee_login_store_group_index0=ok",
            "e2ee_login_store_identity_stable=ok",
            "e2ee_login_store=ok",
        ],
        QaStage::DeviceCleanup => &[
            "device_cleanup_remote_first=ok",
            "device_cleanup_relogin_new_device=ok",
        ],
        QaStage::GateRestore => &[
            "gate_restore_bootstrapped=ok",
            "gate_restore_shutdown_complete=ok",
            "gate_restore_runtime_spawned=ok",
            "gate_restore_query_sent=ok",
            "gate_restore_query_result=ok",
            "gate_restore_restore_sent=ok",
            "gate_restore_restore_result=ok",
            "gate_restore_ready=ok",
            "gate_verified_restore=ok",
        ],
        QaStage::GateNegative => &[
            "gate_sas_mismatch_retryable=ok",
            "gate_sas_retry_ready=ok",
            "gate_sas_user_cancel_retryable=ok",
            "gate_sas_user_cancel_retry_ready=ok",
            "gate_sas_timeout_retryable=ok",
            "gate_sas_timeout_retry_ready=ok",
            "gate_recovery_invalid_retryable=ok",
            "gate_recovery_retry_ready=ok",
            "gate_recovery_cancel_retryable=ok",
            "gate_recovery_cancel_retry_ready=ok",
            "gate_trust_loss_regated=ok",
            "gate_trust_loss_commands_blocked=ok",
        ],
        QaStage::GateNoProof => &[
            "gate_no_proof_cleanup_offered=ok",
            "gate_no_proof_commands_blocked=ok",
            "gate_no_proof_restart_signed_out=ok",
        ],
        QaStage::UserVerification => &[
            "user_verification_offered=ok",
            "user_verification_a_observed_join=ok",
            "user_verification_request_sent=ok",
            "user_verification_incoming_request=ok",
            "user_verification_accepted=ok",
            "user_verification_sas_match=ok",
            "user_verification_done=ok",
            "user_verification_identity_verified=ok",
            "user_verification=ok",
        ],
        QaStage::InvitesDm => &[
            "invite_recv=ok",
            "invite_accept=ok",
            "invite_decline=ok",
            "member_list=ok",
            "dm_start=ok",
            "dm_space_scope=ok",
        ],
        QaStage::RoomSpace => &["room_space=ok"],
        QaStage::Directory => &["directory_query=ok", "directory_join=ok"],
        QaStage::RoomManagement => &[
            "room_settings=ok",
            "moderation=ok",
            "permission_guard=ok",
            "space_access_create_membership=ok",
            "space_access_target_without_permission=ok",
            "space_access_history=ok",
            "space_access_history_values=ok",
            "space_access_second_client=ok",
            "space_access_restricted_restore=ok",
            "space_access_two_parent=ok",
            "space_access=ok",
            "space_topic=ok",
            "space_add_existing=ok",
            "space_leave_children=ok",
        ],
        QaStage::RoomPeopleProjection => &[
            "room_people_joined_scope=ok",
            "room_people_invited_scope=ok",
            "room_people_alias_search=ok",
            "room_people_surface_isolation=ok",
            "room_people_membership_refresh=ok",
            "room_people_mentions_content=ok",
            "room_people_projection=ok",
        ],
        QaStage::Timeline => &["timeline=ok", "timeline_nav=ok", "hide_redacted=ok"],
        QaStage::TimelineReconnect => &[
            "timeline_reconnect_recv_after_reconnect=ok",
            "live_catchup_checkpoint=ok",
            "live_catchup_gap_repaired=ok",
            "timeline_reconnect=ok",
        ],
        QaStage::TimelineStress => &[
            "timeline_stress=ok",
            "stress_no_blank=ok",
            "stress_space_scope=ok",
        ],
        QaStage::Activity => &[
            "activity_recent=ok",
            "activity_unread=ok",
            "activity_resolution=ok",
            "activity_markread=ok",
        ],
        QaStage::Composer => &[
            "mention_send=ok",
            "markdown_send=ok",
            "slash_command=ok",
            "ime_guard=ok",
        ],
        QaStage::Reply => &[
            "reply=ok",
            "reply_quote=ok",
            "anchored_backward_history=ok",
            "anchored_forward_live_end=ok",
            "anchored_live_tail=ok",
            "pin_event=ok",
            "pinned_state=ok",
            "unpin_event=ok",
        ],
        QaStage::Media => &[
            "send_media=ok",
            "media_caption=ok",
            "image_compress=ok",
            "upload_staging=ok",
            "media_gallery=ok",
            "recv_media=ok",
            "media_caption_edit=ok",
            "media_gallery_history_window_excludes_media=ok",
            "media_gallery_history_reached_start=ok",
            "media_gallery_history_download=ok",
            "media_gallery_history=ok",
        ],
        QaStage::LiveSignals => &[
            "read_receipt=ok",
            "fully_read=ok",
            "typing=ok",
            "presence=ok",
            "live_signals=ok",
        ],
        QaStage::Thread => &[
            "thread_reply_quote_lifecycle=ok",
            "thread_projection_lifecycle=stable",
            "thread_summary=ok",
            "thread_recv=ok",
            "thread_delivery=recorded",
            "thread_chip_dot=ok",
            "thread_chip_dot_cleared=ok",
            "thread_room_badge=ok",
            "thread_room_badge_cleared=ok",
            "thread_room_badge_main_read_kept=ok",
            "thread_paginate=end_reached",
            "thread_search_select=ok",
        ],
        QaStage::EditRedactSearch => &["edit_redact_search=ok"],
        QaStage::RedactEditConvergence => &[
            "redact_edit_convergence=ok",
            "thread_summary_convergence=ok",
        ],
        QaStage::SearchCrawler => &[
            "crawl_backfill=ok",
            "crawl_no_media_bytes=ok",
            "crawl_throttle=ok",
            "crawl_failure=ok",
        ],
        QaStage::SearchCrawlerCatchup => &[
            "crawl_catchup_live=ok",
            "crawl_catchup_restart=ok",
            "search_crawler_catchup=ok",
        ],
        QaStage::SearchIndexingPolicy => &[
            "indexing_policy_crawl=ok",
            "indexing_policy_live=ok",
            "indexing_policy_timeline=ok",
            "indexing_policy_restart=ok",
            "indexing_policy_reenable=ok",
            "search_indexing_policy=ok",
        ],
        QaStage::RoomHistoryExport => &[
            "history_export_full=ok",
            "history_export_period=ok",
            "history_export_period_fallback=ok",
            "history_export_utd_counted=ok",
            "history_export_cancel=ok",
            "history_export_space=ok",
            "history_export_attachments=ok",
            "history_export_resume=ok",
            "room_history_export=ok",
        ],
        QaStage::ScheduledSend => &[
            "scheduled_capability=matches_server",
            "scheduled_create=ok",
            "scheduled_reschedule=ok",
            "scheduled_cancel=ok",
            "scheduled_fire=ok",
            "scheduled_thread_reply=ok",
        ],
        QaStage::SendQueue => &[
            "send_fail=ok",
            "resend=ok",
            "cancel_send=ok",
            "fifo=ok",
            "unsent_restart=ok",
            "display_projection_reset_fallbacks=0",
        ],
        QaStage::RestoreCleanup => &["restore_cleanup=ok"],
        QaStage::LinkPreview => &[
            "link_preview_global=ok",
            "link_preview_room=ok",
            "link_preview_e2ee_default=ok",
            "link_preview_hide=ok",
        ],
        QaStage::ReadStateConvergence => &["read_state_convergence=ok"],
        QaStage::CachedReadBeforeFirstSync => &[
            "cached_read_seed=ok",
            "cached_read_first_response_withheld=ok",
            "cached_read_list=ok",
            "cached_read_timeline=ok",
            "cached_read_send_blocked=ok",
            "cached_read_network_blocked=ok",
            "cached_read_promoted=ok",
            "cached_read_read_state_admitted=ok",
            "cached_read_post_admission_send=ok",
            "cached_read_before_first_sync=ok",
        ],
        QaStage::HiddenStateAcl => &["hidden_state_acl=ok"],
        QaStage::HistoryKeyRecoveryWindow => &[
            "history_window_deferred=ok",
            "history_window_29_days=ok",
            "history_window_30_days_expired=ok",
            "history_recovery_offline_pending=ok",
            "history_recovery_startup_admin_retry=ok",
            "history_recovery_restart_cooldown=ok",
            "history_recovery_join_without_invite=ok",
            "history_recovery_31_members_admin=ok",
            "history_recovery_force_all=ok",
            "history_recovery_after_window_expiry=ok",
            "history_recovery_visibility_guard=ok",
            "history_recovery_membership_guard=ok",
            "history_recovery_blocked_device_guard=ok",
            "history_recovery_crash_replay=ok",
            "history_recovery_policy_race_guard=ok",
            "history_window_cleanup=ok",
            "history_key_recovery_window=ok",
        ],
        QaStage::ThreadLateJoiner => &[
            "thread_late_joiner_room_reply=ok",
            "thread_late_joiner_thread_panel=ok",
            "thread_late_joiner_withheld_open_settled=ok",
            "thread_late_joiner_withheld_retry_close=ok",
            "thread_late_joiner=ok",
        ],
        QaStage::ThreadReceiptFreshSession => &[
            "thread_receipt_fresh_unthreaded=ok",
            "thread_receipt_fresh_clash=ok",
            "thread_receipt_fresh_read=ok",
            "thread_receipt_fresh_restart=ok",
            "thread_receipt_fresh_session=ok",
        ],
        QaStage::AvatarDemand => &["avatar_window_requests=ok"],
        QaStage::IdleSyncGapInspection => &["idle_sync_gap_inspection=ok"],
        QaStage::ScrollBackCachedHistory => &[
            "scroll_back_seeded=ok",
            "scroll_back_restored=ok",
            "scroll_back_reached_start=ok",
            "scroll_back_store_served=ok",
            "scroll_back_no_runaway=ok",
            "scroll_back_cached_history=ok",
        ],
        QaStage::InactiveRoomHistory => &[
            "inactive_room_history_never_opened=ok",
            "inactive_room_history_fresh_traffic=ok",
            "inactive_room_history_lru=ok",
            "inactive_room_history_bounded=ok",
            "inactive_room_history_local_restore=ok",
            "inactive_room_history_restart_offline=ok",
            "inactive_room_history=ok",
        ],
        QaStage::NotificationDelivery => &[
            "notification_delivery_file_credential_store=ok",
            "notification_delivery_unfocused=ok",
            "notification_delivery_channel_off=ok",
            "notification_delivery_dwell=ok",
            "notification_delivery_request=ok",
            "notification_delivery_body=ok",
            "notification_delivery_read_cancels=ok",
            "notification_delivery_rearm=ok",
            "notification_delivery_min_interval=ok",
            "notification_delivery_watched_room=ok",
            "notification_delivery_watched_space=ok",
            "notification_delivery_secret_hygiene=ok",
            "notification_delivery_secret_binding=ok",
            "notification_delivery_prefix=ok",
            "notification_delivery_prefix_no_consent=ok",
            "notification_delivery_prefix_option_off=ok",
            "notification_delivery_prefix_no_text=ok",
            "notification_delivery_prefix_consent_cleared=ok",
            "notification_delivery_prefix_endpoint_cleared=ok",
            "notification_delivery_prefix_hygiene=ok",
            "notification_delivery_serverchan_configured=ok",
            "notification_delivery_serverchan_sendkey_drops_consent=ok",
            "notification_delivery_serverchan_request=ok",
            "notification_delivery_serverchan_no_text=ok",
            "notification_delivery_serverchan_secret_hygiene=ok",
            "notification_delivery=ok",
        ],
        QaStage::McpMessageActions => &[
            "mcp_thread_pane_other_room=ok",
            "mcp_thread_pane_opened=ok",
            "mcp_message_actions=ok",
        ],
        QaStage::AccountNotifications => &[
            "account_notifications_load=ok",
            "account_notifications_no_write_on_open=ok",
            "account_notifications_category_write=ok",
            "account_notifications_overlap=ok",
            "account_notifications_category_restore=ok",
            "account_notifications_email_unsupported=ok",
            "account_notifications_email_requires_verified=ok",
            "account_notifications_keyword_actions=ok",
            "account_notifications_keyword_projection=ok",
            "account_notifications_keyword_duplicate=ok",
            "account_notifications_keyword_disabled=ok",
            "account_notifications_keyword_remove=ok",
            "account_notifications=ok",
        ],
        QaStage::SavedMessages => &[
            "saved_messages_initial_empty=ok",
            "saved_messages_save_order=ok",
            "saved_messages_duplicate_idempotent=ok",
            "saved_messages_payload_minimal=ok",
            "saved_messages_unsave=ok",
            "saved_messages_unsave_not_saved=ok",
            "saved_messages_reload_persisted=ok",
            "saved_messages_remote_sync=ok",
            "saved_messages=ok",
        ],
        QaStage::ImagePacks => &[
            "image_packs_initial_empty=ok",
            "image_packs_account_crud=ok",
            "image_packs_room_state=ok",
            "image_packs_import_export=ok",
            "image_packs_send_sticker=ok",
            "image_packs_composer_shortcode=ok",
            "image_packs_reaction_shortcode=ok",
            "image_packs_reload_persisted=ok",
            "image_packs=ok",
        ],
        QaStage::Polls => &[
            "poll_create=ok",
            "poll_vote=ok",
            "poll_end=ok",
            "poll_undisclosed=ok",
            "polls=ok",
        ],
        QaStage::GifPicker => &[
            "gif_default_off=ok",
            "gif_key_configured=ok",
            "gif_provider_query=ok",
            "gif_remote_media_fetch=ok",
            "gif_send_provider_url=ok",
            "gif_upload_animated=ok",
            "gif_picker=ok",
        ],
    }
}

fn implemented_final_tokens() -> Vec<&'static str> {
    vec![
        "safety=ok",
        "login_sync=ok",
        "session_status_checking=ok",
        "session_status_ready=ok",
        "session_status_device=ok",
        "session_status=ok",
        "credential_health=ok",
        "fail_closed=ok",
        "notification_candidate=ok",
        "badge_state=ok",
        "suppress_focus=ok",
        "clear_badge=ok",
        "invite_recv=ok",
        "invite_accept=ok",
        "invite_decline=ok",
        "member_list=ok",
        "dm_start=ok",
        "dm_space_scope=ok",
        "room_space=ok",
        "directory_query=ok",
        "directory_join=ok",
        "room_settings=ok",
        "moderation=ok",
        "permission_guard=ok",
        "space_access_create_membership=ok",
        "space_access_target_without_permission=ok",
        "space_access_history=ok",
        "space_access_history_values=ok",
        "space_access_second_client=ok",
        "space_access_restricted_restore=ok",
        "space_access_two_parent=ok",
        "space_access=ok",
        "space_topic=ok",
        "space_add_existing=ok",
        "space_leave_children=ok",
        "timeline=ok",
        "timeline_nav=ok",
        "hide_redacted=ok",
        "activity_recent=ok",
        "activity_unread=ok",
        "activity_resolution=ok",
        "activity_markread=ok",
        "mention_send=ok",
        "markdown_send=ok",
        "slash_command=ok",
        "ime_guard=ok",
        "reply=ok",
        "reply_quote=ok",
        "anchored_backward_history=ok",
        "anchored_forward_live_end=ok",
        "anchored_live_tail=ok",
        "pin_event=ok",
        "pinned_state=ok",
        "unpin_event=ok",
        "thread_reply_quote_lifecycle=ok",
        "thread_projection_lifecycle=stable",
        "thread_summary=ok",
        "thread_recv=ok",
        "thread_delivery=recorded",
        "thread_chip_dot=ok",
        "thread_chip_dot_cleared=ok",
        "thread_room_badge=ok",
        "thread_room_badge_cleared=ok",
        "thread_room_badge_main_read_kept=ok",
        "thread_paginate=end_reached",
        "thread_search_select=ok",
        "send_media=ok",
        "media_caption=ok",
        "image_compress=ok",
        "upload_staging=ok",
        "media_gallery=ok",
        "recv_media=ok",
        "media_caption_edit=ok",
        "media_gallery_history_window_excludes_media=ok",
        "media_gallery_history_reached_start=ok",
        "media_gallery_history_download=ok",
        "media_gallery_history=ok",
        "read_receipt=ok",
        "fully_read=ok",
        "typing=ok",
        "presence=ok",
        "live_signals=ok",
        "edit_redact_search=ok",
        "crawl_backfill=ok",
        "crawl_no_media_bytes=ok",
        "crawl_throttle=ok",
        "crawl_failure=ok",
        "history_export_full=ok",
        "history_export_period=ok",
        "history_export_period_fallback=ok",
        "history_export_utd_counted=ok",
        "history_export_cancel=ok",
        "history_export_space=ok",
        "history_export_attachments=ok",
        "history_export_resume=ok",
        "room_history_export=ok",
        "scheduled_capability=matches_server",
        "scheduled_create=ok",
        "scheduled_reschedule=ok",
        "scheduled_cancel=ok",
        "scheduled_fire=ok",
        "scheduled_thread_reply=ok",
        "send_fail=ok",
        "resend=ok",
        "cancel_send=ok",
        "fifo=ok",
        "unsent_restart=ok",
        "display_projection_reset_fallbacks=0",
        "joined_room_restore=ok",
        "e2ee_second_device_decrypt=ok",
        "e2ee_multi_user_multi_device_decrypt=ok",
        "e2ee_unverified_peer_send_nonblocking=ok",
        "e2ee_blocked_device_withheld=ok",
        "e2ee_trust=ok",
        "restore_cleanup=ok",
        "link_preview_global=ok",
        "link_preview_room=ok",
        "link_preview_e2ee_default=ok",
        "link_preview_hide=ok",
        "notification_delivery_file_credential_store=ok",
        "notification_delivery_unfocused=ok",
        "notification_delivery_channel_off=ok",
        "notification_delivery_dwell=ok",
        "notification_delivery_request=ok",
        "notification_delivery_body=ok",
        "notification_delivery_read_cancels=ok",
        "notification_delivery_rearm=ok",
        "notification_delivery_min_interval=ok",
        "notification_delivery_watched_room=ok",
        "notification_delivery_watched_space=ok",
        "notification_delivery_secret_hygiene=ok",
        "notification_delivery_secret_binding=ok",
        "notification_delivery_prefix=ok",
        "notification_delivery_prefix_no_consent=ok",
        "notification_delivery_prefix_option_off=ok",
        "notification_delivery_prefix_no_text=ok",
        "notification_delivery_prefix_consent_cleared=ok",
        "notification_delivery_prefix_endpoint_cleared=ok",
        "notification_delivery_prefix_hygiene=ok",
        "notification_delivery_serverchan_configured=ok",
        "notification_delivery_serverchan_sendkey_drops_consent=ok",
        "notification_delivery_serverchan_request=ok",
        "notification_delivery_serverchan_no_text=ok",
        "notification_delivery_serverchan_secret_hygiene=ok",
        "notification_delivery=ok",
    ]
}

pub(super) fn stages_for_scenario(scenario: QaScenario) -> Vec<QaStage> {
    match scenario {
        QaScenario::Safety => vec![QaStage::Safety],
        QaScenario::LoginSync => vec![QaStage::Safety, QaStage::LoginSync],
        QaScenario::SessionStatus => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::SessionStatus]
        }
        QaScenario::AccountNotifications => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::AccountNotifications,
        ],
        QaScenario::CredentialHealth => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::CredentialHealth,
        ],
        QaScenario::NativeAttention => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::NativeAttention,
        ],
        QaScenario::E2eeTrust => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::E2eeTrust]
        }
        QaScenario::E2eeLoginStore => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::E2eeLoginStore]
        }
        QaScenario::DeviceCleanup => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::DeviceCleanup]
        }
        QaScenario::GateRestore => vec![QaStage::Safety, QaStage::LoginSync, QaStage::GateRestore],
        QaScenario::GateNegative => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::GateNegative]
        }
        QaScenario::GateNoProof => vec![QaStage::Safety, QaStage::GateNoProof],
        QaScenario::UserVerification => {
            vec![
                QaStage::Safety,
                QaStage::LoginSync,
                QaStage::UserVerification,
            ]
        }
        QaScenario::InvitesDm => {
            vec![QaStage::Safety, QaStage::LoginSync, QaStage::InvitesDm]
        }
        QaScenario::RoomSpace => vec![QaStage::Safety, QaStage::LoginSync, QaStage::RoomSpace],
        QaScenario::Directory => vec![QaStage::Safety, QaStage::LoginSync, QaStage::Directory],
        QaScenario::RoomManagement => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::RoomManagement,
        ],
        QaScenario::RoomPeopleProjection => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::RoomPeopleProjection,
        ],
        QaScenario::Timeline => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
        ],
        QaScenario::TimelineReconnect => vec![QaStage::Safety, QaStage::TimelineReconnect],
        QaScenario::TimelineStress => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::TimelineStress,
        ],
        QaScenario::Activity => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Activity,
        ],
        QaScenario::Composer => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Composer,
        ],
        QaScenario::Reply => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Composer,
            QaStage::Reply,
        ],
        QaScenario::Media => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Media,
        ],
        QaScenario::LiveSignals => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::LiveSignals,
        ],
        QaScenario::ThreadRoomRead => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Thread,
        ],
        QaScenario::Thread => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Reply,
            QaStage::Thread,
        ],
        QaScenario::EditRedactSearch => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::EditRedactSearch,
        ],
        QaScenario::RedactEditConvergence => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Thread,
            QaStage::EditRedactSearch,
            QaStage::RedactEditConvergence,
        ],
        QaScenario::SearchCrawler => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::EditRedactSearch,
            QaStage::SearchCrawler,
        ],
        QaScenario::RoomHistoryExport => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::RoomHistoryExport,
        ],
        QaScenario::ScheduledSend => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::ScheduledSend,
        ],
        QaScenario::SendQueue => vec![QaStage::Safety, QaStage::LoginSync, QaStage::SendQueue],
        QaScenario::RestoreCleanup => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::EditRedactSearch,
            QaStage::RestoreCleanup,
        ],
        QaScenario::LinkPreview => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::RoomSpace,
            QaStage::Timeline,
            QaStage::Composer,
            QaStage::LinkPreview,
        ],
        QaScenario::AvatarDemand => vec![QaStage::Safety, QaStage::AvatarDemand],
        QaScenario::ReadStateConvergence => {
            vec![QaStage::Safety, QaStage::ReadStateConvergence]
        }
        QaScenario::CachedReadBeforeFirstSync => {
            vec![QaStage::Safety, QaStage::CachedReadBeforeFirstSync]
        }
        QaScenario::HiddenStateAcl => vec![QaStage::Safety, QaStage::HiddenStateAcl],
        QaScenario::IdleSyncGapInspection => vec![QaStage::Safety, QaStage::IdleSyncGapInspection],
        QaScenario::ScrollBackCachedHistory => {
            vec![QaStage::Safety, QaStage::ScrollBackCachedHistory]
        }
        QaScenario::InactiveRoomHistory => {
            vec![QaStage::Safety, QaStage::InactiveRoomHistory]
        }
        QaScenario::NotificationDelivery => {
            vec![QaStage::Safety, QaStage::NotificationDelivery]
        }
        QaScenario::HistoryKeyRecoveryWindow => {
            vec![QaStage::Safety, QaStage::HistoryKeyRecoveryWindow]
        }
        QaScenario::ThreadLateJoiner => vec![QaStage::Safety, QaStage::ThreadLateJoiner],
        QaScenario::ThreadReceiptFreshSession => {
            vec![QaStage::Safety, QaStage::ThreadReceiptFreshSession]
        }
        QaScenario::McpMessageActions => vec![QaStage::Safety, QaStage::McpMessageActions],
        QaScenario::SavedMessages => vec![QaStage::Safety, QaStage::SavedMessages],
        QaScenario::ImagePacks => vec![QaStage::Safety, QaStage::ImagePacks],
        QaScenario::Polls => vec![QaStage::Safety, QaStage::Polls],
        QaScenario::GifPicker => vec![QaStage::Safety, QaStage::GifPicker],
        QaScenario::SearchCrawlerCatchup => vec![QaStage::Safety, QaStage::SearchCrawlerCatchup],
        QaScenario::SearchIndexingPolicy => vec![QaStage::Safety, QaStage::SearchIndexingPolicy],
        QaScenario::All => vec![
            QaStage::Safety,
            QaStage::LoginSync,
            QaStage::SessionStatus,
            QaStage::CredentialHealth,
            QaStage::NativeAttention,
            QaStage::InvitesDm,
            QaStage::RoomSpace,
            QaStage::Directory,
            QaStage::RoomManagement,
            QaStage::RoomPeopleProjection,
            QaStage::Timeline,
            QaStage::Activity,
            QaStage::Composer,
            QaStage::Reply,
            QaStage::Media,
            QaStage::LiveSignals,
            QaStage::Thread,
            QaStage::EditRedactSearch,
            QaStage::SearchCrawler,
            QaStage::RoomHistoryExport,
            QaStage::ScheduledSend,
            QaStage::SendQueue,
            QaStage::E2eeTrust,
            QaStage::RestoreCleanup,
            QaStage::LinkPreview,
        ],
    }
}

pub(super) fn final_tokens_for_scenario(scenario: QaScenario) -> Vec<&'static str> {
    match scenario {
        QaScenario::Safety => vec!["safety=ok"],
        QaScenario::LoginSync => {
            let mut tokens = stages_for_scenario(scenario)
                .into_iter()
                .flat_map(|stage| tokens_for_stage(stage).iter().copied())
                .collect::<Vec<_>>();
            tokens.push("restore_cleanup=ok");
            tokens.dedup();
            tokens
        }
        QaScenario::E2eeLoginStore => {
            let mut tokens = vec!["safety=ok"];
            tokens.extend(tokens_for_stage(QaStage::E2eeLoginStore));
            tokens
        }
        QaScenario::RoomSpace
        | QaScenario::Directory
        | QaScenario::RoomManagement
        | QaScenario::RoomPeopleProjection
        | QaScenario::SessionStatus
        | QaScenario::AccountNotifications
        | QaScenario::UserVerification
        | QaScenario::CredentialHealth
        | QaScenario::NativeAttention
        | QaScenario::E2eeTrust
        | QaScenario::InvitesDm
        | QaScenario::Timeline
        | QaScenario::TimelineStress
        | QaScenario::Activity
        | QaScenario::Composer
        | QaScenario::Reply
        | QaScenario::Media
        | QaScenario::LiveSignals
        | QaScenario::Thread
        | QaScenario::EditRedactSearch
        | QaScenario::RedactEditConvergence
        | QaScenario::SearchCrawler
        | QaScenario::RoomHistoryExport
        | QaScenario::ScheduledSend
        | QaScenario::SendQueue
        | QaScenario::RestoreCleanup
        | QaScenario::LinkPreview => {
            let mut tokens = stages_for_scenario(scenario)
                .into_iter()
                .flat_map(|stage| tokens_for_stage(stage).iter().copied())
                .collect::<Vec<_>>();
            tokens.push("restore_cleanup=ok");
            tokens.dedup();
            tokens
        }
        QaScenario::ThreadRoomRead => {
            let mut tokens = stages_for_scenario(scenario)
                .into_iter()
                .flat_map(|stage| tokens_for_stage(stage).iter().copied())
                .collect::<Vec<_>>();
            tokens.push("thread_room_read=ok");
            tokens.push("restore_cleanup=ok");
            tokens.dedup();
            tokens
        }
        QaScenario::TimelineReconnect
        | QaScenario::DeviceCleanup
        | QaScenario::GateRestore
        | QaScenario::GateNegative
        | QaScenario::GateNoProof
        | QaScenario::AvatarDemand
        | QaScenario::ReadStateConvergence
        | QaScenario::HiddenStateAcl
        | QaScenario::SearchCrawlerCatchup
        | QaScenario::SearchIndexingPolicy
        | QaScenario::ThreadLateJoiner
        | QaScenario::ThreadReceiptFreshSession
        | QaScenario::HistoryKeyRecoveryWindow
        | QaScenario::IdleSyncGapInspection
        | QaScenario::ScrollBackCachedHistory
        | QaScenario::InactiveRoomHistory
        | QaScenario::NotificationDelivery
        | QaScenario::McpMessageActions
        | QaScenario::CachedReadBeforeFirstSync
        | QaScenario::SavedMessages
        | QaScenario::ImagePacks
        | QaScenario::Polls
        | QaScenario::GifPicker => stages_for_scenario(scenario)
            .into_iter()
            .flat_map(|stage| tokens_for_stage(stage).iter().copied())
            .collect(),
        QaScenario::All => implemented_final_tokens(),
    }
}

pub(super) fn scenario_report(server_kind: &str, scenario: QaScenario) -> String {
    format!(
        "server={server_kind}\n{}",
        final_tokens_for_scenario(scenario).join("\n")
    )
}

pub(super) fn should_run_normal_secondary_participant(scenario: QaScenario) -> bool {
    scenario.should_run_stage(QaStage::InvitesDm)
        || scenario.should_run_stage(QaStage::UserVerification)
        || scenario.should_run_stage(QaStage::Directory)
        || scenario.should_run_stage(QaStage::RoomSpace)
}

pub(super) fn should_run_focused_send_queue_route(scenario: QaScenario) -> bool {
    scenario == QaScenario::SendQueue
}

pub(super) struct QaConfig {
    pub(super) homeserver: String,
    pub(super) server_name: String,
    pub(super) server_kind: String,
    pub(super) user_a: String,
    pub(super) password_a: String,
    pub(super) user_b: String,
    pub(super) password_b: String,
    pub(super) user_c: Option<String>,
    pub(super) password_c: Option<String>,
    pub(super) history_large_room: Option<String>,
    /// Identity reset changes cross-signing identity for the account. Keep it
    /// opt-in so real-account QA cannot accidentally invalidate other devices.
    pub(super) allow_identity_reset: bool,
}

impl QaConfig {
    pub(super) fn from_env() -> Result<Self, String> {
        Ok(Self {
            homeserver: env_required(ENV_HOMESERVER)?,
            server_name: env_required(ENV_SERVER_NAME)?,
            server_kind: std::env::var(ENV_SERVER_KIND).unwrap_or_else(|_| "local".to_owned()),
            user_a: env_required(ENV_USER_A)?,
            password_a: env_required(ENV_PASSWORD_A)?,
            user_b: env_required(ENV_USER_B)?,
            password_b: env_required(ENV_PASSWORD_B)?,
            user_c: std::env::var(ENV_USER_C).ok(),
            password_c: std::env::var("KOUSHI_LOCAL_QA_PASSWORD_C").ok(),
            history_large_room: std::env::var("KOUSHI_QA_HISTORY_LARGE_ROOM").ok(),
            allow_identity_reset: env_flag_enabled(ENV_ALLOW_IDENTITY_RESET)?,
        })
    }

    pub(super) fn dm_scope_control_user_id(&self) -> Result<String, String> {
        let user_c = self.user_c.as_deref().ok_or_else(|| {
            format!("{ENV_USER_C} is required for the invites_dm dm_space_scope check")
        })?;
        Ok(format!("@{}:{}", user_c, self.server_name))
    }

    pub(super) fn with_homeserver(&self, homeserver: String) -> Self {
        Self {
            homeserver,
            server_name: self.server_name.clone(),
            server_kind: self.server_kind.clone(),
            user_a: self.user_a.clone(),
            password_a: self.password_a.clone(),
            user_b: self.user_b.clone(),
            password_b: self.password_b.clone(),
            user_c: self.user_c.clone(),
            password_c: self.password_c.clone(),
            history_large_room: self.history_large_room.clone(),
            allow_identity_reset: self.allow_identity_reset,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TimelineStressConfig {
    pub(super) space_count: usize,
    pub(super) rooms_per_space: usize,
    pub(super) messages_per_room: usize,
    pub(super) replay_existing: bool,
}

impl TimelineStressConfig {
    pub(super) fn from_env() -> Result<Self, String> {
        Ok(Self {
            space_count: bounded_usize_env(
                ENV_STRESS_SPACE_COUNT,
                DEFAULT_STRESS_SPACE_COUNT,
                MAX_STRESS_SPACE_COUNT,
            )?,
            rooms_per_space: bounded_usize_env(
                ENV_STRESS_ROOMS_PER_SPACE,
                DEFAULT_STRESS_ROOMS_PER_SPACE,
                MAX_STRESS_ROOMS_PER_SPACE,
            )?,
            messages_per_room: bounded_usize_env(
                ENV_STRESS_MESSAGES_PER_ROOM,
                DEFAULT_STRESS_MESSAGES_PER_ROOM,
                MAX_STRESS_MESSAGES_PER_ROOM,
            )?,
            replay_existing: env_flag_enabled(ENV_STRESS_REPLAY_EXISTING)?,
        })
    }

    pub(super) fn total_rooms(self) -> usize {
        self.space_count * self.rooms_per_space
    }

    pub(super) fn total_messages(self) -> usize {
        self.total_rooms() * self.messages_per_room + self.empty_formatted_probe_count()
    }

    fn empty_formatted_probe_count(self) -> usize {
        usize::from(self.total_rooms() > 0)
    }
}

fn bounded_usize_env(name: &str, default: usize, max: usize) -> Result<usize, String> {
    let Ok(value) = std::env::var(name) else {
        return Ok(default);
    };
    let parsed = value
        .parse::<usize>()
        .map_err(|_| format!("{name} must be a positive integer no greater than {max}"))?;
    if parsed == 0 || parsed > max {
        return Err(format!(
            "{name} must be a positive integer no greater than {max}"
        ));
    }
    Ok(parsed)
}

pub(super) fn env_flag_enabled(name: &str) -> Result<bool, String> {
    match std::env::var(name) {
        Ok(value) => parse_env_flag(name, &value),
        Err(_) => Ok(false),
    }
}

fn parse_env_flag(name: &str, value: &str) -> Result<bool, String> {
    if value == "1" || value.eq_ignore_ascii_case("true") {
        return Ok(true);
    }
    if value == "0" || value.eq_ignore_ascii_case("false") || value.is_empty() {
        return Ok(false);
    }
    Err(format!(
        "{name} must be 1, true, 0, false, or unset; got {value}"
    ))
}

fn env_required(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is required"))
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
