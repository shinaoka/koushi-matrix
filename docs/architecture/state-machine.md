# Matrix Desktop State Machine

Status: maintained reference for the reducer state machines. The
`reduce(AppState, AppAction)` reducer described here is the live UI
state-transition mechanism — production wires `CoreEvent -> AppAction ->
reduce(AppState)` (see [overview.md](./overview.md)). `AppEffect` values that
matter in production are executed by the runtime or represented by an explicit
Core command/actor path; tests may interpret effects through local fixtures.
The state-transition diagrams in this document are normative and must track the
reducer; see [Maintenance Contract](#maintenance-contract).

Date: 2026-09-09

## Contract

The app state machine is a pure Rust reducer:

```rust
reduce(&mut AppState, AppAction) -> Vec<AppEffect>
```

`AppAction` is either user intent from React or a completed SDK/runtime
operation. `AppEffect` is a pure request interpreted by the owning runtime or by
local test fixtures. The reducer does not call Matrix SDK, Tauri, filesystem,
keyring, or network APIs. Current production runtime work uses `CoreCommand` /
`CoreEvent` in `docs/architecture/overview.md`.

Actions that touch room, timeline, thread, search, or composer state are accepted
only for a *Ready session* (defined below), except the invite-workflow Open action
which may project recovery disclosure in the four explicitly listed recovery
states. Late runtime signals after logout or lock are ignored.

Reducer state remains Rust-owned even when the desktop WebView caches it for
selector subscriptions. The frontend projection store may retain unchanged
snapshot slice references and memoize derived render inputs, but it must not
create product transitions, repair state-machine state, or decide Matrix
semantics locally. Runtime/background state updates arrive on one ordered
Rust-owned lane as contiguous `StateDelta` changed-slice envelopes. Full
versioned snapshots are initial attach or explicit gap, lag, and
command-watermark resync only; normal command returns carry typed Core
settlement/admission generations, not state. A delta generation gap forces one
full-snapshot reset plus timeline projection reset/replay before later deltas
apply. A command generation is a resync watermark and never renderer-delivery,
DOM-paint, or product-progress evidence. Room-local live signals and stable-order
room/Space/invite lists cross this lane as identity-keyed replacement maps with
explicit null removals; full ordered slices are reserved for order changes.
Profile users and room-local profile users use the same scoped replacement rule.
Open Activity stream rows use `activity_recent_rows_by_id` and
`activity_unread_rows_by_id` replacement maps only when row identity order,
tab/mark-read state, and stream pagination/resolution metadata remain stable;
row insertion/reordering or any state/metadata transition publishes the full
Activity slice.

### Core request outcomes (Phase A, issue #755)

The Core request-outcome service is runtime settlement infrastructure, not a
reducer state machine. `CoreConnection::wait_for_request_outcome` consumes
closed typed expectations, treats events as wake/payload signals, and accepts
only exact request, account, timeline/target, and (where applicable)
submission correlations against the authoritative versioned snapshot. It uses
one absolute deadline and one final snapshot check after timeout, disconnect,
or lag; expectation-specific lag policy distinguishes recoverable lag from
terminal `Lagged`. `select_room_and_wait` delegates to this service without
changing its behavior. The `Authenticated` expectation settles on the
non-held `LoginAdmitted` event (or held `LoggedIn` / `SessionRestored`) once
the snapshot is a login-transport terminal session; admission, not promotion,
completes sign-in. No `AppState`, `AppAction`, reducer transition, or
Tauri waiter migration is part of Phase A; later issue #755 phases consume the
service from adapters.

Reducer guard phrase: "Ready session" means exactly `SessionState::Ready(_)`:
the SDK has authoritatively reported that the current device is verified.
Authenticated provisional, awaiting-verification, verifying, and rejecting
states never authorize room, timeline, thread, search, composer, directory,
notification, attention, or normal sync actions.

Actor-delivered projections and request-correlated settles use a wider
"session projection context": exactly `Ready`, `Locked`, or
`SwitchingAccount` for normal session-scoped projections/terminals. Verification
gate rendering and recovery/SAS/trust settles use their separate gate predicate.
Neither predicate may be reused as normal command admission. Fresh room-list,
invite-list, and room-tag projections remain Ready-only. In particular, fresh
whole-state `RoomListUpdated` and provisional/authoritative room-list snapshot
signals reject every non-Ready session—including `SignedOut`, `Locked`, and
`SwitchingAccount`—before readiness, invites, rooms, spaces, navigation, or
other state can mutate. Logout, rejection, trust loss, and session-clear
transitions explicitly reset session-scoped state.

## Maintenance Contract

The state-transition diagrams in this document are normative, not illustrative.
Every reducer state machine — its states, the `AppAction` events that drive
transitions, and the guards that reject invalid or stale inputs — is documented
here as a Mermaid `stateDiagram-v2`. When the reducer changes (a new state,
transition, or guard), the matching diagram and its guard notes are updated in
the same change. A transition that exists in the reducer but not in the diagram,
or vice versa, is a defect; phase-exit docs-sync checks for it (see
[REPOSITORY_RULES.md](../../REPOSITORY_RULES.md) -> State-Machine Discipline).

Convention: each transition is labeled with the `AppAction` that causes it, and
guards are stated as prose under the diagram. Unless noted, every transition
also requires a `Ready` session, and late or stale signals are ignored rather
than applied.

## Session And Sync

```mermaid
stateDiagram-v2
    [*] --> SignedOut
    SignedOut --> Restoring: AppStarted
    Restoring --> CapabilityBlocked: Unsupported / retryable failure without positive evidence
    CapabilityBlocked --> Restoring: CapabilityRetryAccepted(matching epoch + request)
    CapabilityBlocked --> LoggingOut: LogoutRequested
    Restoring --> Provisional: AuthenticatedSessionInstalled
    Restoring --> SignedOut: RestoreSessionFailed
    SignedOut --> Authenticating: LoginSubmitted / CompleteOidcLogin
    Authenticating --> Provisional: AuthenticatedSessionInstalled
    Authenticating --> SignedOut: LoginFailed
    Provisional --> AwaitingVerification: TrustUnverified / method discovery settled
    Provisional --> Provisional: TrustUnknown / remain retryable without method discovery or cleanup
    Provisional --> Ready: AuthoritativeDeviceTrustChanged(Verified)
    AwaitingVerification --> Verifying: VerificationMethodSubmitted / clear prior failure
    AwaitingVerification --> Rejecting: RejectSession
    Verifying --> AwaitingVerification: Cancelled / failed / timeout
    Verifying --> Ready: AuthoritativeDeviceTrustChanged(Verified)
    Verifying --> Rejecting: RejectSession
    Verifying --> AwaitingBootstrapConfirmation: BootstrapRecoveryKeyReady(flow_id) / reveal key in reveal slot
    Verifying --> AwaitingVerification: BootstrapRecoveryKeyDeliveryFailed(flow_id) / gate failure kind
    AwaitingBootstrapConfirmation --> AwaitingBootstrapConfirmation: copy, save to file, or BootstrapRecoverySavedConfirmFailed(flow_id) / reveal stays
    AwaitingBootstrapConfirmation --> Provisional: BootstrapRecoverySavedConfirmed(flow_id) [RecheckingTrust] / drop key
    AwaitingBootstrapConfirmation --> Rejecting: RejectSession / drop key
    Rejecting --> SignedOut: ProvisionalSessionDiscarded
    Ready --> Provisional: CurrentDeviceTrustChanged(Unverified) / SessionLocked [DiscoveringMethods]
    Ready --> Provisional: CurrentDeviceTrustChanged(Unknown) [RecheckingTrust]
    Ready --> Locked: SessionAuthenticationInvalidated [UnknownToken + soft_logout]
    Ready --> CapabilityBlocked: Revalidation Unsupported(matching epoch + request)
    Ready --> LoggingOut: LogoutRequested
    Locked --> Locked: SoftLogoutReauth retry / cancel / retryable failure
    Locked --> Provisional: store-backed reauth + identity continuity matched
    Locked --> LoggingOut: LogoutRequested
    Locked --> CapabilityBlocked: in-flight revalidation Unsupported(matching epoch + request)
    LoggingOut --> SignedOut: LogoutFinished
```

Every reset to `SignedOut` that rebuilds `AppState` (`LogoutFinished`,
`ProvisionalSessionDiscarded`, and the local-reset `DeviceCleanupCompleted`) keeps the
process-local account epoch, the retired session-status schedule, and the
app-owned fields of `AppState.settings` (#1057, #119). App preferences come
from `settings/settings.json`, load once at runtime start, and merge only
app-owned patch fields, so signed-out screens retain the saved locale.
Account preferences load from the owning account's encrypted settings file;
a successful load applies its values once, while a failed load applies
privacy-safe values without marking the read successful or persisting defaults.
Account-affecting updates require a successful load for that exact session and
are rejected before mutating settings otherwise. Explicit app-only updates
remain available when account settings are unreadable. Account-scoped state,
including room link-preview overrides and room notification settings, resets.

`session_lock_reason` is an optional, separate Rust-owned authentication-lock
projection. Current-device trust loss never enters `Locked`: authoritative
`Unverified` re-enters the actionable verification gate, while `Unknown`
re-enters retryable trust checking without method discovery or destructive
cleanup. The Matrix SDK session-change observer records
`UnknownToken { soft_logout }`; it renders authentication-expired/sign-out copy
and is never inferred from a trust-query failure. The representation permits
`Locked + None` for restored legacy/manual authentication state, while
`CapabilityBlocked` is a distinct session variant; therefore
`session_lock_reason` is not an iff indicator for `SessionState::Locked` and the
reducer must not synthesize a reason. Restore, logout, account switch/reset, and
either `Locked → CapabilityBlocked` path clear a recorded reason. Structured
diagnostics keep SDK recheck failure classification (`authentication`,
`network`, `server`, or `sdk`) separate from `core.account` UnknownToken
receipt/admission, correlated by trust generation where available and without
IDs, tokens, or response text.

`SessionState::Locked` has an AccountActor-owned client-presence submachine. It
is not a second reducer session variant:

```mermaid
stateDiagram-v2
    [*] --> LockedWithClient: UnknownToken
    LockedWithClient --> ReauthPreparing: password / OAuth / SSO retry accepted
    ReauthPreparing --> LockedWithClient: cancelled before client retirement
    ReauthPreparing --> LockedWithoutClient: stop+join owners / drop invalid client
    LockedWithoutClient --> Reauthenticating: saved DB/account preflight matched
    Reauthenticating --> [*]: auth + device identity + admission succeeded
    Reauthenticating --> LockedWithoutClient: bad credentials / cancelled / network / identity mismatch
    LockedWithClient --> ResetRequired: local crypto missing / corrupt / mismatch
    LockedWithoutClient --> ResetRequired: local crypto missing / corrupt / mismatch
```

While `LockedWithoutClient`, password/OAuth/SSO reauth, explicit logout, and
local reset remain admitted. Every command requiring a live SDK session rejects
with one correlated typed failure. No invalidated token is restored merely to
recreate a Locked client handle. Reauth builds a replacement client with the
matching persistent store before authorization and promotes it directly.

Saved-device admission also owns a pre-provisional identity-continuity machine:

```mermaid
stateDiagram-v2
    [*] --> LocalChecking
    LocalChecking --> LocalMatched: existing DB readable + expected Olm account
    LocalChecking --> Refused: missing / open failed / wrong key or account
    LocalMatched --> ServerChecking: store-backed authentication succeeded
    LocalMatched --> Refused: authentication failed / returned user-device mismatch
    ServerChecking --> Matched: advertised device keys match local Olm keys
    ServerChecking --> RetryableUnknown: network / incomplete response
    ServerChecking --> Refused: key mismatch
    Matched --> Admitted: install provisional session
    RetryableUnknown --> ServerChecking: explicit retry
    RetryableUnknown --> Refused: explicit cancel / replacement
    Refused --> [*]: typed failure after client drop + local account revalidation
```

`Unknown` is never a match. Online saved login/reauth uses a fresh keys query.
Offline restore may use the persisted device view; the required first encryption
sync generation refreshes device keys before encrypted send admission, and any
mismatch re-enters quarantine. Fresh authentication journals its persistent store
and generated Matrix device ID before network authorization, retains resumable
`PreAuth` then `BoundTokenless` state until verified token persistence, and
promotes the exact authenticated client without restore/transplant. Journal
callbacks are allocation/generation-fenced; explicit abandon is exact-root and
crash-recoverable, while an ambiguous root can only be forgotten without
filesystem deletion after separate confirmation.

Fresh authentication allocations use this actor/store-owned journal machine:

```mermaid
stateDiagram-v2
    [*] --> PreAuth: durable allocation + generated device ID before network
    PreAuth --> PreAuth: callback generation replaced / cancelled / ambiguous failure
    PreAuth --> BoundTokenless: authentication identity returned / atomic bind
    PreAuth --> Abandoning: explicit abandon
    BoundTokenless --> PersistedSession: authoritative Verified / atomic token persistence
    BoundTokenless --> BoundTokenless: restart / capability or verification retry
    BoundTokenless --> Abandoning: explicit abandon
    Abandoning --> [*]: exact validated root deleted + parent synced
    Abandoning --> Abandoning: invalid or ambiguous root / fail closed for explicit local reset
```

At most one unbound `PreAuth` allocation exists per normalized homeserver/auth
method, and eight allocations total. A fresh attempt resumes that unbound
allocation, or a `BoundTokenless` allocation only when its bound user matches
the requested user (full Matrix ID, or localpart on the same homeserver); OIDC,
whose user is unknown before authorization, resumes only `PreAuth`. Another
identity's bound allocation is never resumed, reset, or rebound, so a second
account on the same homeserver allocates its own store while the first awaits
verification. A fresh device whose crypto DB exists but holds no Olm account is
authenticated as a fresh identity, so a retry after a rejected attempt reaches
the server. There is no TTL. Immediate non-journal cleanup requires closed
`NoRequestSent` or `ServerRejectedBeforeSession` evidence; transport failure,
timeout, browser cancellation, callback loss, and token-exchange ambiguity stay
resumable. `Abandoning` is persisted before root deletion and resumes after process
interruption. An invalid or ambiguous root remains fail closed until the
existing explicitly confirmed local-data reset; the journal never speculatively
deletes it. Startup validates exact root ownership, rejects duplicates/collisions,
and never silently chooses or expires state.

Simplified Sliding Sync capability admission is a Rust-owned state slice that
fences every completion by both account epoch and request ID. It runs before
new authentication is committed and before a stored session enters the trust
gate.

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Checking: CapabilityCheckStarted(valid admission)
    Checking --> Supported: Supported(matching epoch + request) / continue from network
    Checking --> Supported: Unreachable or InvalidResponse + cached positive evidence / continue cache-only + schedule revalidation
    Checking --> Blocked: Unsupported(matching epoch + request)
    Checking --> Blocked: Unreachable or InvalidResponse without cached positive evidence
    Blocked --> Checking: CapabilityRetryAccepted(matching epoch + blocked request)
    Checking --> Checking: stale epoch or request completion ignored
    Blocked --> Blocked: stale retry ignored
    Supported --> Revalidating: RevalidationStarted(matching epoch, active session)
    Revalidating --> Supported: Supported / refresh positive evidence
    Revalidating --> Supported: Unreachable or InvalidResponse / remain pending without leaving Ready
    Revalidating --> Blocked: Unsupported / stop sync and preserve local session
    Revalidating --> Revalidating: stale epoch or request completion ignored
```

- `Supported` requires current network evidence. A stored-session restore may
  temporarily reuse persisted positive evidence only for `Unreachable` or
  `InvalidResponse`; it remains marked for revalidation. An explicit
  `Unsupported` result always blocks and is never presented as offline.
- `CapabilityBlocked` is authenticated local state but not a Ready session. It
  preserves `SessionInfo`, cached positive evidence, credentials, stores, and
  unrelated errors. It admits retry, sign out, account/homeserver change, and
  local-data management only; it starts no Sync, Room, Timeline, or Search
  actor.
- The process-local accepted account epoch is monotonic and is not serialized.
  A check may start only from `Unknown` with a newer epoch and a session-matching
  admission, so a delayed start cannot overwrite a retry, revalidation, or
  replacement account. The epoch survives local session reset for the life of
  the process. The correlated capability slice is process-local as well and is
  omitted from `AppState` serialization; deserialization always restores
  `Unknown` with a zero epoch rather than reviving an in-flight attempt.
- Retry replaces only the matching capability attempt. Stale account epochs,
  request IDs, and blocked-request IDs are ignored without changing any state.
- Logout, restore/login failure, account replacement, and a newer login attempt
  retire the active capability attempt. Completion and retry also revalidate
  that the admission still matches the current session; a late result cannot
  revive a replaced session. Retry request IDs must advance beyond the blocked
  request ID.
- Cache-admitted restores retain their account epoch, stored-session identity,
  and one authoritative positive-evidence value through a correlated
  revalidation. Revalidation starts only from Ready; an in-flight completion
  may also settle after the same session becomes Locked. A retryable failure
  leaves the current Ready/Reconnecting or Locked state unchanged and marks
  revalidation pending. Only an explicit `Unsupported` result enters
  `CapabilityBlocked` and emits the sync-stop effect; actor-level ordered child
  shutdown is executed by `settle_sliding_sync_revalidation` through the shared
  session-runtime shutdown path.
- A successful check emits an engine-neutral continuation effect; the later
  authenticated-session installation remains responsible for entering the
  provisional trust gate. The reducer never performs network discovery.

Provisional-device cleanup is a Rust-owned AppState state machine alongside the
session gate, so it can represent method-discovery failures before a
`VerificationGateState` exists. Confirmation
dialog visibility is presentation-only; all Matrix ordering, retry, and
terminal meaning below belongs to the reducer and `AccountActor`.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Offered: Verification failure / no proof method
    Offered --> ResolvingRemote: StartDeviceCleanup
    ResolvingRemote --> RemovingRemote: auth mode resolved
    RemovingRemote --> AwaitingUia: Legacy UIAA challenge
    AwaitingUia --> RemovingRemote: matching SubmitDeviceCleanupUia
    RemovingRemote --> RemoteFailed: remote failure
    RemoteFailed --> ResolvingRemote: StartDeviceCleanup retry
    RemovingRemote --> ResettingLocal: success / already absent
    ResettingLocal --> LocalResetFailed: local clear failure
    LocalResetFailed --> ResettingLocal: StartDeviceCleanup local-only retry
    ResettingLocal --> SignedOut: local clear success
    RemoteFailed --> ErasingLocalAnyway: EraseLocalDataAnyway
    ErasingLocalAnyway --> LocalResetFailed: local clear failure
    ErasingLocalAnyway --> SignedOut: local clear success
    Offered --> Idle: promotion / rejection / logout / account replacement
    RemoteFailed --> Idle: promotion / rejection / logout / account replacement
    LocalResetFailed --> Idle: rejection / logout / account replacement
```

- `StartDeviceCleanup` is accepted only from `Offered`, `RemoteFailed`, or
  `LocalResetFailed`. The last state retries only the local clearing stage
  because remote removal has already settled.
- Legacy cleanup resolves the current Device ID inside `AccountActor`, attempts
  deletion without auth to receive a server UIAA challenge, and holds the
  opaque UIAA session only inside the actor. Only a matching `flow_id` may
  resume it. OAuth/MAS cleanup uses SDK OAuth logout/revocation and never enters
  password UIAA.
- Remote `success` and authoritative `already_absent` both permit
  `ResettingLocal`. Any other remote outcome settles `RemoteFailed` without
  stopping the runtime, dropping the SDK session, or clearing credentials.
- `EraseLocalDataAnyway` is accepted only from `RemoteFailed` after a separate
  GUI confirmation. It skips remote work and its completion explicitly means
  that the remote device may remain.
- Request IDs fence every pending/settled transition. Stale and duplicate
  completions, stale UIAA flow IDs, and completions for a replaced provisional
  session are ignored. An actor-side failure always sends the matching reducer
  failure action; `OperationFailed` alone is not settlement.
- Promotion, rejection, logout, account switch, and a new login attempt clear
  cleanup state and actor-private continuations.
- Starting any recovery or verification attempt also clears an `Offered`
  cleanup state. `Verifying` never owns cleanup commands or cleanup UI, so
  recovery and destructive cleanup cannot overlap.

- A state-changing account command is admitted only if its projected action is
  accepted by the current reducer state. Rejection is never a silent return:
  Core emits exactly one correlated `OperationFailed` with the stable failure
  kind (for example `SessionRequired` for `RestoreSession` while logout has not
  reached `SignedOut`) and does not route the rejected command to
  `AccountActor`.
- `LoggedOut` is an operation terminal, while `SessionState::SignedOut` is the
  authoritative state barrier. They travel on independent runtime lanes and
  may be observed in either order. A consumer that will immediately issue a
  session-sensitive follow-up must observe both before proceeding; seeing only
  `LoggedOut` does not prove reducer commit visibility. The same rule applies
  when a restore attempt emits `OperationFailed(SessionNotFound)` while its
  `RestoreSessionFailed` action is still advancing the reducer back to
  `SignedOut`.
- `Provisional`, `AwaitingVerification`, `Verifying`, and `Rejecting` are
  authenticated but not Ready. Their DTOs contain only coarse method/account
  capability and failure kinds plus app-owned opaque correlation IDs. SDK
  handles, raw target device IDs, recovery secrets, and raw errors stay in
  `AccountActor`/`koushi-sdk`.
- Recovery completion, SAS `Done`, cross-signing bootstrap, or save confirmation
  requests a fresh current-device trust probe; none directly transitions to
  `Ready`.
- The new-identity bootstrap (#1049) needs no file destination.
  `StartSessionBootstrap { passphrase }` bootstraps cross-signing, sets the
  persisted recovery-key delivery-pending marker, and creates the Secure
  Backup; if creation fails no key was revealed, so the marker is cleared
  (best effort). `BootstrapRecoveryKeyReady { flow_id }` enters the coarse
  `AwaitingBootstrapConfirmation { flow_id }` and puts the key only in the
  #927 reveal slot `SecureBackupSetupState::RecoveryKeyReady { request_id:
  flow_id }`; the session state never carries it. Copy and the optional
  `SaveSecureBackupRecoveryKey { reveal_request_id: flow_id }` (admitted only
  in this gate state) never leave the gate. `ConfirmSessionBootstrapSaved` is
  not projected ahead of AccountActor: the actor clears the marker first, then
  drops its copy and sends `BootstrapRecoverySavedConfirmed`, which drops the
  key (`Enabled { request_id: flow_id }`) and enters
  `Provisional { RecheckingTrust }`. If the marker cannot be cleared the actor
  keeps its copy and `BootstrapRecoverySavedConfirmFailed` keeps the reveal
  with `confirmation_failed: true`. A stale confirmation is a typed failed
  no-op. Rejection, logout, and account switch drop the key. After an
  interrupted reveal (restart) the device is already cross-signed, so it
  promotes to `Ready` and the persisted marker re-enters the Secure Backup
  gate's `RecoveryKeyDeliveryRequired` reset path below.
- A verification failure is scoped to the completed attempt. It remains on
  `AwaitingVerification` for user feedback, and an accepted
  `VerificationMethodSubmitted` clears it while preserving the gate's methods
  and account kind before entering the new `Verifying` flow.
- Gate terminal events are fenced by the active `flow_id`. A stale SAS
  `cancelled`, `failed`, or `timeout` completion from an older flow is ignored
  and must not move a newer recovery-key or device-verification attempt back to
  `AwaitingVerification`.
- Restricted crypto sync is AccountActor-internal and cannot publish normal
  projections or active saved-session state. Initial authoritative Verified
  skips that lane; later Verified cancels and joins it before the Ready
  projection. Normal SyncActor ownership begins only after the Ready projection
  acknowledgement, so restricted and normal classic-sync token owners never
  overlap. A live Ready-session transition to Unverified or Unknown first
  projects the matching non-Ready gate, then stops and joins normal children
  before starting restricted sync. Unverified discovers verification methods;
  Unknown remains retryable and starts neither method discovery nor cleanup.
  Initial provisional credentials remain unpersisted, while a Ready session
  re-entering the gate retains its already-persisted session. Both states remain
  fail closed.
- Ready is a trust/admission state, not a successful-sync state. Starting,
  reconnecting, failed, and offline normal sync remain in the Ready shell and
  use its normal status/restart affordances; they do not reopen or flash the
  verification gate.
- `SessionState::Ready` is necessary but not sufficient for encrypted sending.
  The independent `SecureBackupGateState` starts at `Checking` after verified
  promotion and opens normal use only after inspection establishes that
  Recovery is complete and the existing trusted backup is enabled locally.
  `Ready`, `UploadingExistingKeys`, and `DegradedRetrying` are operational
  states once that authority exists; upload progress or later degradation is
  visible but does not close ordinary encrypted sending. Recovery/setup,
  mismatch, incomplete storage, and an inconclusive initial inspection remain
  blocking.
- **Canon amendment (#1737).** Reading and sending are separate admissions. A
  restored session that is currently `Ready` may read the SDK store's cached
  rooms and messages before this sync run's first committed response, and while
  initial Secure Backup inspection is `Checking` or has ended inconclusively
  with a retryable connectivity failure. That read exception never opens
  outside `Ready`: unknown or unverified trust, a rejected or locked session,
  auth invalidation, and sign-out keep their existing gates and expose no
  cached content. The exception also never admits a write. Every user-content
  send stays closed until the existing Secure Backup admission above opens it —
  including plaintext rooms that the previous all-or-nothing startup screen made
  unreachable — together with replies, threads, attachments, reactions, edits,
  redactions, retries, room pin and unpin (#2087), and scheduled-send creation
  and release. A fully-read
  marker is refused for a separate reason: it is a read-state write derived from
  the visible timeline, so it needs a server-confirmed list rather than backup
  admission, and a provisional cache projection may omit or misorder the newest
  events. Automatic read-state writes follow the same list-authority fence: a
  boundary observed on a provisional projection is held (not discarded) by the
  read-state worker and settles only when this sync run owns a committed
  response; an explicit user mark-read never waits for it. Nothing in the
  exception writes to the server: the SDK send queue stays paused while send
  admission is closed — including room-level retry/cancel re-enabling — so a
  persisted unsent request is not released by opening a cached timeline; direct
  message mutations (reactions, edits, redactions, thread replies from the CLI
  or MCP surface) refuse with the same admission; and a provisional projection
  never relays the `m.space.child` repair that a partial cache could wrongly
  trigger. Affirmative recovery/setup requirements, key or backup
  mismatch, incomplete storage, and non-retryable or authentication failures
  open no exception at all: they keep the existing blocking gate. The read
  exception is open for `Checking`, an operational gate, and a
  `BlockedFailed` inspection whose detail is retryable, and closed for
  `ExistingBackupNeedsRecovery`, `SecureStorageIncomplete`, `SetupRequired`,
  `ExplicitlyDisabledRequiresSetup`, `CreatingBackup`, and
  `RecoveryKeyDeliveryRequired`. Opening read access
  does not restart inspection, erase a `BlockedFailed`, or change its bounded
  deadline and retry semantics, and the read surface must present the
  provisional-cache warning and the separate send-blocked reason without
  calling a delayed response "offline". Rust owns the admission: `AppState`
  projects `ConversationAccess { readable, list_authoritative, send_admitted }`
  from the session state, room-list readiness, and backup gate, and command
  admission refuses send-family commands while `send_admitted` is false.
  Renderers display this projection and do not infer admission from timers,
  refs, shell history, or backup text.
- `SecureBackupGateState` distinguishes an existing backup needing recovery,
  incomplete secure storage, setup required, explicitly disabled setup,
  creation, on-screen Recovery Key reveal, upload settlement, retrying,
  terminal blocking failure, and ready. Server existence, local enablement,
  recovery completeness, and upload health remain distinct SDK inspection
  facts and are not collapsed into a boolean.
- **Canon amendment (#1265).** `DegradedRetrying` and `BlockedFailed` carry an
  optional structured, privacy-safe failure detail alongside the coarse
  `SecureBackupGateFailureKind`: `stage` (which operation
  produced the failure), `transport` (`noResponse`, `httpResponse`, `timeout`,
  `local`), `httpStatus` when a response arrived, an allowlisted
  `matrixErrorKind` (`errcode`), and `retryable`. The coarse vocabulary gains
  `ServerResponse` and `Unauthorized` so a received server response is never
  published as `Network`; `Network`/`Timeout` now mean specifically "no
  response" and "the deadline expired". The detail is a closed vocabulary
  owned by Rust: it never carries an SDK error string, URL, response body,
  token, or account/room identifier, and the same bounded facts (never the raw
  error) are recorded in the `inspection_settled` diagnostic.
  Retryability is authoritative from `detail.retryable` with the coarse kind
  as fallback: an already-admitted gate degrades and schedules bounded backoff
  for a retryable failure (including 429/5xx responses and timeouts) and
  blocks otherwise, so a 401/403/404 response closes admission. Diagnostics
  for the Secure Backup gate must remain reachable while the gate is active,
  including when the diagnostic-snapshot fetch fails.
- A transition from an operational backup state to recovery/setup, mismatch,
  or incomplete storage closes encrypted admission immediately but does not
  clear composer drafts or stop sync. Upload progress and transient runtime
  degradation retain normal use; an inconclusive initial inspection does not.
  The #1737 read exception above covers reading only; it never keeps or reopens
  sending.
  A periodic server probe failure and an `Unknown` local backup observation
  preserve an already operational gate and schedule retry. A positive local
  disablement or incomplete recovery still closes admission immediately.
  Repeated healthy SDK state notifications do not start another server probe.
  Account/session generation fencing occurs in `AccountActor` before reducer
  projection.
- Nonessential secure-backup server inspection runs only while the accepted
  sync projection is `Running`. An unproven connectivity edge aborts and
  coalesces inspection/monitor work; the first proven edge in one recovery
  epoch admits one inspection. A deferred inspection always owns a bounded
  connectivity-wait deadline (30 seconds from the first defer; repeated
  defers coalesce onto the armed deadline instead of extending it): expiry
  projects `BlockedFailed` with the structured deadline failure
  (`stage: firstSync` before any accepted sync response in this session,
  otherwise `inspectionDeadline`; `transport: timeout`, `retryable: true`) and
  no automatic monitor, even when no
  proven edge ever arrives, so `Checking` cannot wait forever. Proven
  connectivity before the expiry disarms the deadline and admits the
  inspection. A request that cannot spawn while the session is unpromoted
  stays pending, and promotion replays it: with connectivity proven the
  pending inspection starts once and its deadline is retired; with
  connectivity still unproven the bounded wait is re-armed, and an expiry that
  fired while unpromoted releases its handle without projecting a terminal, so
  neither a stale defer nor an early expiry strands `Checking` (#1361).
  Connectivity that stays unproven keeps the deadline and its retryable
  failure. The explicit typed
  retry requires a live promoted session and re-enters inspection admission.
  While connectivity is unproven it asks the sync owner to recover: `Starting`
  replaces the stalled run through the existing cancel-and-await Stop/Start
  barrier; `Running` only re-projects its status, preserving the missed-edge
  recovery from #860. `Reconnecting` deliberately keeps the SDK's existing
  offline/replacement recovery loop: this report did not establish a stalled
  reconnect, so explicit first-sync recovery does not broaden that policy.
  Repeated Retry while `Starting` serially replaces the run, never adding a
  second live owner. The old observer is joined before the new `Starting`
  projection, so its status messages precede the replacement; monotonic
  `sync_generation` rejects old projections and `run_generation` rejects queued
  controls from replaced runs. A late old HTTP response cannot prove new-run
  connectivity. Sign-out/account replacement retires these owners; Retry with
  no promoted session fails `SessionRequired` and arms no work.
  Rust records `firstSync` only while no sync response has ever been accepted
  in the session (hence no Secure Backup inspection has been attempted). React
  renders catalog copy explaining that distinction; it does not infer it from
  sync flags. An actual in-flight inspection timeout stays `inspectionDeadline`.
  Post-authority recoverable failures — as decided by
  the structured `detail.retryable` (or the coarse retryable kinds when no
  detail exists) — use bounded
  exponential backoff with jitter (5 seconds through 5 minutes), preserving the
  attempt across connectivity flaps until a successful backup inspection resets
  the epoch. A pre-authority inconclusive inspection is `BlockedFailed`: sending
  stays closed, and a retryable one keeps the same bounded backoff retry rather
  than waiting for the explicit typed retry (#2086). A non-retryable one arms
  no monitor, and a deferred inspection that expired because connectivity was
  never proven arms no monitor either (#860). No retry opens admission: only a
  completed inspection that reports a ready backup raises it, so a retry that
  concludes "no server backup" or any other non-ready state leaves sending
  closed. Successful authoritative inspection resumes periodic monitoring every
  30 minutes.
- Secure-backup setup admission is Rust-owned and uses the closed
  `SecureBackupSetupIntent`. `InitialSetup` is admitted only by `SetupRequired`;
  `Reenable { confirmed: true }` is admitted only by
  `ExplicitlyDisabledRequiresSetup`; `ResetRecoveryKey { confirmed: true }` is
  admitted by `RecoveryKeyDeliveryRequired` without a revealed key, and by
  `Ready` (#1997: Settings offers the same reset for a healthy backup). Every
  other gate refuses it, so a restricted account can only reset through the
  recovery prompt. Both origins use the same intent, the same reveal, and the
  same saved confirmation; a Settings reset lands the gate in
  `RecoveryKeyDeliveryRequired` until that confirmation, which closes encrypted
  sending and surfaces the degraded banner meanwhile.
  Inspection projects `RecoveryKeyDeliveryRequired` from the persisted marker
  only once `reset_key()` can succeed without losing a secret: server backup
  present, local backup `Enabled`, trust `Trusted`, and either secret storage
  `Enabled` or secret storage never created (`Unknown`/`Disabled`, for example
  `enable()` interrupted before `create_secret_store`) with all three
  cross-signing private keys held locally. An `Incomplete` secret store is
  refused (`SecureStorageIncomplete`). Otherwise, until local state settles
  (for example right after a restart), it stays `Checking`, and the SDK reset
  re-checks the same precondition.
  Initial setup, unconfirmed re-enable or reset, duplicate setup, and stale/forged confirmation produce a typed
  confirmation-required or failed-no-op result before `AccountActor` routing.
  The SDK's fresh server/local/trust inspection remains authoritative and may
  still require confirmation. React renders catalog text, cancel sends no
  command, confirm sends the explicit typed intent, and Tauri only maps it.
- Setup no longer requires a file destination (#927). A successful setup,
  re-enable, or recovery-key reset keeps the persisted delivery-pending marker set,
  projects `SecureBackupSetupState::RecoveryKeyReady { recovery_key }`, and
  holds the gate in `RecoveryKeyDeliveryRequired` (encrypted admission
  closed). Copy and the optional `SaveSecureBackupRecoveryKey` only update the
  reveal's coarse delivery status; they never change the gate. A new setup
  request is rejected while a key is revealed. Only
  `ConfirmSecureBackupRecoveryKeySaved` for the matching reveal id leaves the
  reveal: the reducer drops the key and moves the gate to `Checking`, and
  AccountActor clears the persisted marker first, then drops its copy and
  re-inspects. If the marker cannot be cleared, AccountActor keeps its copy
  and `SecureBackupRecoveryKeyConfirmFailed` restores the reveal (with its
  save status and `confirmation_failed: true`, which React renders as a
  catalog status line) and `RecoveryKeyDeliveryRequired`, so the saved key is
  never invalidated by a forced reset; the user may confirm again.
  A stale confirmation is a typed failed no-op. While AccountActor holds a
  setup key, inspection results keep the gate in `RecoveryKeyDeliveryRequired`,
  and React renders the reveal whenever `secure_backup_setup` is
  `recoveryKeyReady`, even if the gate is transiently `Checking`.
  A failed setup, re-enable, or reset leaves `CreatingBackup` for `Checking`
  and re-inspects, so the gate re-projects a recoverable state (for example
  `SetupRequired`, or `RecoveryKeyDeliveryRequired` again after a failed
  reset). Upload steady-state after `enable()` is observational: a failure
  there never drops the created key; inspection and monitoring settle it. Logout, account switch, and
  session teardown drop the key. After an interrupted reveal (restart), the
  persisted marker re-enters `RecoveryKeyDeliveryRequired` without a key.
  The unconfirmed key is never re-shown or re-exported (the fork's
  `backups().local_recovery_key()` yields the backup decryption key, which
  `recovery().recover()` rejects). The user must explicitly confirm creating a
  NEW recovery key; `ResetRecoveryKey { confirmed: true }` calls upstream
  `recovery().reset_key()`, the previous key stops working, and the new key
  enters the same reveal. Settings sends that same intent (#1997) and offers it
  only while the gate is `Ready`; the resulting
  `RecoveryKeyDeliveryRequired` closes cached reading, so the prompt — not
  Settings — owns that reveal. Settings never reads, stores, or re-derives an
  older key: without a kept copy (see **Kept recovery key** below), an account's
  current key is unrecoverable once its reveal is gone. Only one key flow runs at a time: setup (including
  re-enable and reset) and passphrase change are each rejected while either is
  in flight (`SettingUp`/`Changing`) or awaits confirmation
  (`RecoveryKeyReady`/`Changed`), because AccountActor holds a single copy.
  Passphrase change reveals its new key in
  `SecureBackupPassphraseChangeState::Changed` with the same copy/save/confirm
  rules, without touching the gate.

```mermaid
stateDiagram-v2
    ExplicitlyDisabledRequiresSetup --> ExplicitlyDisabledRequiresSetup: InitialSetup or Reenable(unconfirmed) / typed reject, no actor effect
    ExplicitlyDisabledRequiresSetup --> CreatingBackup: Reenable(confirmed) / project admission then route
    SetupRequired --> CreatingBackup: InitialSetup / project admission then route
    SetupRequired --> SetupRequired: Reenable(any) / failed-no-op, no actor effect
    CreatingBackup --> CreatingBackup: duplicate intent / failed-no-op, no actor effect
    CreatingBackup --> RecoveryKeyDeliveryRequired: setup succeeded / reveal key on screen
    CreatingBackup --> Checking: setup, re-enable, or reset failed / SecureBackupSetupFailed, re-inspect
    RecoveryKeyDeliveryRequired --> RecoveryKeyDeliveryRequired: copy or save to file / reveal stays
    RecoveryKeyDeliveryRequired --> Checking: ConfirmSecureBackupRecoveryKeySaved(reveal id) / drop key, clear marker, inspect
    Checking --> RecoveryKeyDeliveryRequired: SecureBackupRecoveryKeyConfirmFailed(reveal id) / marker clear failed, restore reveal
    Checking --> RecoveryKeyDeliveryRequired: inspection with marker [reset_key() can succeed]
    RecoveryKeyDeliveryRequired --> RecoveryKeyDeliveryRequired: InitialSetup or ResetRecoveryKey(unconfirmed) / typed reject, no actor effect
    RecoveryKeyDeliveryRequired --> CreatingBackup: ResetRecoveryKey(confirmed) without a revealed key / reset_key, reveal NEW key
    Ready --> CreatingBackup: ResetRecoveryKey(confirmed) from Settings (#1997) / reset_key, reveal NEW key, gate waits for the saved confirmation
    Ready --> Ready: ResetRecoveryKey(unconfirmed) or any other intent / typed reject, no actor effect
```
- A genuine missing cross-signing identity may enter mandatory bootstrap. An
  existing identity without a verified other device or usable recovery method
  stays in `AwaitingVerification` with a `NoProofMethod` failure and the
  provisional-device cleanup offered; skip and verify-later are not gate
  exits.
- An identity reset leads out of `AwaitingVerification` for an existing
  identity, and only when the user asks for it after being told what is lost.
  The gate never starts one by itself and never offers one as the answer to a
  failed device verification. The user is first asked what they still have:
  a recovery key, another app that is signed in (which can make a new key), or
  neither. "No past messages to keep" is an answer of its own and leads
  straight to the reset, without a detour through another app.
  The gate carries how many message keys the server's backup holds
  (`backed_up_keys`, absent when the server did not say). Unless it is zero,
  the client names the loss before the user confirms.
  Room keys staged from another app on the same computer are admitted at this
  gate as well (`ImportMigratedRoomKeys`), so they are in the local store
  before the reset and enter the new backup. They do not verify the device: the
  session stays in `AwaitingVerification`.
  Nothing is deleted before the server has approved the reset; a refused,
  cancelled, or timed-out approval returns to `AwaitingVerification` unchanged.
  Waiting for the approval does not occupy the `AccountActor`, so it can be
  cancelled at any time. Under OAuth the user approves on the page in
  `approval_url`, which is `https` or a loopback address.
  An approved reset makes this device the first verified one of the new
  identity. The session is promoted as after any proof, and the secure-backup
  gate then requires a new recovery key to be created and confirmed as kept.
  That gate is derived from the server and the persisted delivery marker, so a
  session stopped in between owes the same steps at its next start.
- **Recovery key question** (`RecoveryKeyQuestion`, `recovery_key_question`):
  a client that sends `Check` is told when to ask the user where the recovery
  key is: four times, each a week after the last answer (at first, after the
  first check of this session). `StartOver` follows a new key. The count is an
  account-scoped encrypted record. A client that never checks never asks.
- **Kept recovery key** (`KeptRecoveryKey`, `KeptRecoveryKeyState`): `Unknown`
  until a client sends `Inspect`, then `NotKept`, `Kept` or `Failed` (the store
  did not answer). `KeepRevealed` is admitted while the key is revealed, before
  its confirmation drops it. `RecoverAndKeep` and `RecoverWithKept` are
  `SubmitRecovery` (`RecoverSecureBackup` once signed in) with a key that is
  kept, or was; an entered key is kept only after it worked. A sign-out does not
  remove the entry, only `Forget` does.
- Current-device strictness does not create a peer-device send gate. Eligible
  unverified peer devices remain non-blocking; blocked devices and cryptographic
  integrity/key-mismatch failures remain failures.

### Current-session status

`CurrentSessionStatusState` is an observational Ready-session slice. It does
not promote, demote, unlock, or otherwise alter `SessionState`.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking: RefreshRequested(open/manual) / CheckDue(due, sync Running)
    Ready --> Checking: RefreshRequested(manual, or open when due) / CheckDue(due, sync Running) / retain details
    Failed --> Checking: RefreshRequested(manual, or open when backoff elapsed) / CheckDue(due, sync Running) / retain last-known details
    Ready --> Ready: RefreshRequested(open, not due) / serve last status
    Ready --> Ready: CheckDue(not due) / re-arm
    Failed --> Failed: RefreshRequested(open, backoff pending) / serve last status
    Failed --> Failed: CheckDue(not due) / re-arm
    Checking --> Ready: Refreshed(matching request) / arm next due if sync Running
    Checking --> Failed: RefreshFailed(matching request) / failures+1, arm backoff due if sync Running
    Checking --> Checking: any request, CheckDue, or connectivity edge / join in-flight
    Checking --> Checking: stale request ignored
    Ready --> Ready: stale completion or stale CheckDue token ignored
    Failed --> Failed: stale completion or stale CheckDue token ignored
    Checking --> Idle: LogoutRequested/session clear
    Ready --> Idle: LogoutRequested/session clear
    Failed --> Idle: LogoutRequested/session clear
```

- The reducer is the single owner of check admission, due time, failure
  backoff, and in-flight deduplication (#1009). Every trigger (`Open`,
  `Manual`, `Scheduled`, `Recovery`) passes through one admission function.
  Only a Ready session admits a refresh, and only one network refresh may be
  active: while `Checking`, every request, due notification, and connectivity
  edge joins the in-flight request and never replaces its request id. A manual
  request joined behind an automatic request receives a full-request-id
  `IntentLifecycle::BenignNoOp(AlreadyActive)`; it never waits opaquely.
- Due time is derived from the settled state: `Idle` (no check yet on this
  session, including right after admission or account switch) is due
  immediately; `Ready` is due `SESSION_STATUS_FRESHNESS_MS` (6 h) after its
  `checked_at_ms`; `Failed` is due after the failure backoff (1 min doubling per
  consecutive failure, capped at 30 min). There is no retry ceiling: after any
  number of failures an automatic retry still happens at the capped backoff, and
  a success returns to the 6 h period. `Manual` bypasses due time but still
  joins an in-flight request. When `now_ms` is earlier than the recorded
  `checked_at_ms` (wall clock moved backwards), the recorded time is treated as
  unreliable and the state is due, so a clock regression can neither suppress
  checks indefinitely nor cause a burst (the check re-stamps `checked_at_ms`).
- Automatic triggers are time-driven. After a settlement, and on an
  unproven→Running sync edge, the reducer emits
  `ArmCurrentSessionStatusCheck { token, due_at_ms }` with a fresh token only
  when the session is Ready, sync is `Running`, and no check is in flight
  (a check in flight re-arms at its settlement; a non-Ready session arms
  nothing). The
  AccountActor owns a single timer for it, replaced on every arm and aborted on
  session teardown; it compares the wall clock in bounded chunks so a suspended
  machine re-evaluates promptly on wake. When the timer fires it projects
  `CurrentSessionStatusCheckDue { token, now_ms }`. A stale token, a non-Ready
  session, or an in-flight check is inert. A due notification while sync is not
  `Running` is dropped without starting work; the next Running edge re-arms.
  A not-yet-due notification re-arms for the remaining time. A due
  notification admits one check with trigger `Recovery` when it was armed by a
  Running edge for an already-checked slice, otherwise `Scheduled` (including
  the first check of an `Idle` slice), using a reducer-minted request id in a
  namespace disjoint from command sequences. Periodic rechecks therefore run
  during a stable connection with no panel interaction. The legacy
  `SyncStarted` action is not produced by the runtime and arms nothing.
- A reconnect is a connectivity change, not a reason to check. The Running edge
  never shortens or resets the due time and never overrides `Checking`; it only
  re-arms the timer. Offline past one or more due times yields exactly one check
  on return, not one per missed period. An in-flight check that loses
  connectivity is cancelled by Core and settles through `RefreshFailed(
  ConnectivityUnavailable)`; that settlement counts toward the backoff whether
  it arrives before or after the next Running edge, so a flapping connection
  cannot keep re-issuing inspections.
- `Open` keeps its request-time behavior: when due, it is admitted even while
  sync connectivity is unproven and settles as coarse `ConnectivityUnavailable`
  without starting an SDK probe. `Scheduled` and `Recovery` are Core-owned and
  rejected from the frontend command surface, like `Recovery` before.
- `Ready.details.verification` is the app-owned three-state mapping of the same
  SDK current-device `VerificationState` used by admission. It is never derived
  from cross-signing, own-identity, backup, or sync facts. Those facts remain
  explicit supplemental diagnostics and do not form a second verification
  verdict. A refresh that observes non-Verified trust routes through the
  session gate and cannot publish Ready-session diagnostics.
- A matching failure replaces the current inspection verdict with coarse
  `Failed`, but `Checking.last_known_details` and `Failed.last_known_details`
  retain the preceding successful observational facts. UI may label those facts
  stale; it must not visually downgrade them into an authentication/trust loss.
  Identifiers and raw SDK errors are excluded from generic diagnostics and
  redacted from custom `Debug`.
- `TimedOut`, `Network`, and `ConnectivityUnavailable` are
  transport/reachability outcomes, not session invalidation. SDK request errors
  are classified into coarse `Authentication`, `Network`, `Server`, or `Sdk`
  before crossing into app state. `Unavailable` remains reserved for a missing
  active session/current device required by the inspection.
- Authoritative trust loss, authentication invalidation, logout, and account
  switch never wait for a due time: they reset the slice to `Idle` in the same
  reducer action and bump the schedule token, so late completions and timer
  notifications of the previous session are inert. A reset that leaves a Ready
  session with sync `Running` (a cached status invalidated by a disagreeing
  trust observation) arms an immediate due time in the same action, so the
  `Idle` slice does not wait for the next connectivity edge.
- Because `Idle` is due, every newly admitted Ready session runs one automatic
  `Scheduled` inspection once sync first reaches `Running`. A manual request
  issued while it is in flight joins it (`BenignNoOp(AlreadyActive)`); a caller
  that needs a check correlated to its own request id waits for the slice to
  leave `Checking` first.
- Own-identity queries are coordinated in the AccountActor. The full inspection
  and the authoritative trust recheck both query the own identity. On a
  promoted session a trust-recheck request joins an in-flight inspection only
  while that inspection's own-identity query has not yet returned (the SDK
  inspection reports the moment it returns); the inspection then reads the
  current-device verification subscriber after a query that completed after
  the demand arrived, which is the same observation a standalone recheck makes.
  A successful joined inspection settles the demand with the verification it
  observed; an unsuccessful or stale one releases it to run standalone, and a
  connectivity loss leaves it pending for the next proven edge. A demand that
  arrives after the inspection's query returned (including an `Unknown`
  observation racing an already-read `Verified`) never joins and runs its own
  recheck. An inspection that succeeds while observing non-Verified trust
  settles through the authoritative gate with its own reading, since it ran the
  same own-user `/keys/query` and then read the same subscriber as a recheck;
  it does not issue a second query.
  An inspection requested while a trust recheck is in flight waits for it and
  then reads the identity the recheck just fetched from the local crypto store
  instead of querying again (after a failed recheck it queries normally); its
  timeout starts when the SDK inspection starts, not while waiting. A trust-only
  result never refreshes the full inspection's `checked_at_ms`.
- On a promoted session a failed trust recheck arms a Core-owned retry at the
  same failure backoff; requests arriving during that backoff, including the
  one issued on a Running edge while SDK trust is `Unknown`, join the pending
  retry instead of querying immediately. The retry follows the inspection
  timer's connectivity rule: firing while sync connectivity is unproven starts
  nothing and leaves the recheck pending, and the next proven edge runs it once
  if its backoff has elapsed. A successful recheck clears the backoff. Initial
  admission and interactive verification/recovery rechecks (session not yet
  promoted) are never delayed.
- A private-safe diagnostic summary records, per check, the trigger and the
  decision (started, joined, deferred, dropped), cumulative started/succeeded/
  failed counts, the age bucket since the last success, and the bucket until the
  next due time; trust rechecks are counted separately (started, joined,
  deferred, succeeded, failed). It contains no identifiers, keys, or tokens.

```mermaid
stateDiagram-v2
    [*] --> Stopped
    Stopped --> Starting: accepted SyncStatusChanged(Starting)
    Starting --> Running: accepted SyncStatusChanged(Running) / connectivity proven
    Starting --> Reconnecting: accepted SyncStatusChanged(Reconnecting)
    Starting --> Stopped: startup-gate Retry / cancel and await stalled run
    Running --> Reconnecting: accepted SyncStatusChanged(Reconnecting) / connectivity unproven
    Running --> Failed: accepted SyncStatusChanged(Failed) / connectivity unproven
    Reconnecting --> Reconnecting: accepted SyncStatusChanged(Reconnecting(sync_stalled)) / offer retry
    Reconnecting --> Failed: accepted SyncStatusChanged(Failed) / offer retry unless authentication
    Failed --> Stopped: SyncCommand Restart (then Starting)
    Failed --> Reconnecting: accepted SyncStatusChanged(Reconnecting)
    Reconnecting --> Running: accepted SyncStatusChanged(Running) / re-arm session-status due timer
    Running --> Stopped: accepted SyncStatusChanged(Stopped) / connectivity unproven
    Failed --> Stopped: LogoutRequested
    Reconnecting --> Stopped: LogoutRequested
```

A run's first committed response closes that run's own lifecycle: the observer
projects `Running` from it and does not wait for the room-list reconciliation,
which owns room-list authority instead (see "Room-list bootstrap readiness").
A pending reconciliation therefore never withholds or delays the sync lifecycle;
it only keeps the room list provisional.

An unexpectedly terminated steady Simplified Sliding Sync child is recoverable
owner loss, not an authoritative account failure. The retained SyncActor projects
`Reconnecting`, starts one replacement SDK generation after bounded backoff
(repeated terminations without a completed proof use the #2894 bound below), and
returns to `Running` only after both a committed room-list response and
`Received` for that exact replacement encryption-sync generation. The SDK's
immediate `Running` publication is not connection proof. A second termination,
replacement generation, or actor cancellation clears any partial proof pair.
Explicit stop reaches `Stopped` and never auto-restarts. Stale generation
success/failure/drop observations are inert.

SDK offline mode (`Offline`) stays under SDK supervision for the first failure
after progress: the observer projects `Reconnecting` and returns to `Running`
from fresh committed evidence; Koushi neither probes nor restarts.

Offline mode restarts both workers as soon as `/versions` answers, so a failure
of sync itself would cycle forever while the server is reachable. Restarts
without progress are therefore bounded (#2894):

- Progress is a committed position advance of the connection that failed
  (`SyncService::position_advances` in the SDK fork). An answer that repeats the
  position is not progress, although it does prove connectivity. Failures are
  counted per connection, and the other connection's answers do not reset the
  count. Failures more than ten minutes apart are not one stall: on a quiet
  server a healthy connection can stay at one position. Unexpected termination
  names no connection; its count resets when a replacement proof completes.
- From the second failure without progress the observer stops the SDK service,
  waits a pause that doubles from 2 s to a 120 s cap, waits until `/versions`
  answers, and starts the service again. An unreachable server is waited for,
  not counted. `Running` then needs the same proof pair as owner loss.
- The first such pause projects `Reconnecting(sync_stalled)` once. Later
  attempts of the same stall change no state; they are counted in diagnostics.
  If both connections answer in between, `Running` is projected, and a failure
  after that is a new loss to the user but still counts toward the same bound.
- After eight paused restarts the run ends as restartable `Failed`, with the
  failure's kind and never as an authentication failure. A failure known to be
  transient (transport, 5xx, rate limit, `M_UNKNOWN_POS`) is not ended: it
  continues at the capped pause, so a long outage of the sync endpoint heals by
  itself.
- `SyncState::offers_retry` says when the user is offered an immediate attempt:
  `Reconnecting(sync_stalled)` and non-authentication `Failed`. The action is
  `SyncCommand::Restart`. It cancels a pause, replaces the run and starts with a
  full budget. `SyncCommand::Start` does not shorten a pause.
- Explicit stop, sign-out and session lock cancel the pause and the
  reachability check. An `Error` reached meanwhile keeps its own handling.

Each counted failure records one private-safe `core.sync stalled_restart` record
with the sync owner, backend generation, connection, count, decision and pause.

A terminal SDK `Error` (#2569) is different from `Offline`: the
SDK has stopped both workers and will not retry. It is handled in every
lifecycle, including during an offline-mode reconnect, and its outcome is decided
from typed classification only:

- Store, protocol, `M_FORBIDDEN`/403 and other non-repairable errors project
  `Failed` immediately (restartable for non-auth reasons; no auto-restart).
- Otherwise the observer projects `Reconnecting` (an active recovery attempt)
  and probes the current session once with an authenticated request outside
  both sync connections. Only a usable probe allows a restart: one at a time,
  after bounded exponential backoff, at most three between two proven recoveries.
  The restart uses the same proof pair as owner loss: a room-list response beyond
  the latest pre-loss commit and `Received` for a newer encryption generation.
- A probe the server rejects ends the run as `Failed(sync_failed_auth)` and hands
  the exact session (`Weak` identity) to the account actor, which runs the
  existing lock/reauthentication flow with the soft-logout flag from either the
  sync error or the probe. The report is inert if that session is no longer
  current, so it cannot lock a replacement session or another account and is
  deduplicated against the SDK's `SessionChange::UnknownToken` in either order.
  Rejected credentials are never retried and local data is never cleared here.
- An unanswered probe or exhausted restarts end the run as restartable
  `Failed(sync_failed_http)`; neither locks the session.
- Explicit stop cancels the probe and the backoff; a late probe answer is inert.
- Completing the proof pair after any loss that projected `Reconnecting`
  (`Offline`, `Error`, `Terminated`) restores `Running`, even when the loss came
  before the run's first room-list reconciliation was acknowledged: the
  first-response `Running` it replaced is not evidence of recovery.
- While a replacement proof is installed (after `Error` or `Terminated`),
  `Running` comes only from completing that proof pair. The first committed
  response of the restarted service does not project `Running` on its own, even
  when the loss came before the run's first committed response.

Each decision records one private-safe `core.sync error_recovery` record with
the sync owner, backend generation, error class, probe outcome and decision.

Room-list reconciliation can remain pending across slow local projection after
offline/sleep recovery. Its ten-second threshold emits a delay diagnostic once;
it does not move sync to `Failed` or discard the outstanding acknowledgement.
There is at most one reconciliation in flight. While it is pending, the sync
observer still handles SDK lifecycle/encryption observations and explicit stop;
later committed responses remain in the retained SDK observable. A closed or
invalid acknowledgement remains an infrastructure failure. Offline/error,
owner termination, or a newer replacement encryption generation retires the
old wait and partial room proof; recovery requires a room response beyond the
latest pre-loss commit. Explicit stop cancels both blocked request submission
and acknowledgement waiting.

Logout, authentication lock, trust-gate re-entry, account switch, rejection,
and recovery-required transitions atomically clear navigation, room lists, the
main timeline, thread pane, focused context, search state, search crawler status,
invite workflow, and basic operation pendings. Additional UI events are emitted
only for projections that were visible/non-default, including
`InviteWorkflowChanged` and `FocusedContextChanged`; the pre-existing
unconditional `RoomListChanged` and selected-room `TimelineChanged` remain in
the fixed cleanup order. Every admitted Ready exit caused by `SessionLocked`,
current trust loss, authoritative trust loss, or authentication invalidation
also resets `current_session_status` to Idle in that same reducer action. A
duplicate trust observation outside Ready is inert unless it advances a current
Unknown gate to Unverified discovery or a current gate to Verified promotion;
stale status work cannot revive the cleared projection.

`SessionLocked` and `LogoutRequested` emit `AppEffect::StopSync`; the core
runtime must execute it through the canonical sync actor command path.
Credential/store cleanup and target-account restore are not reducer effects:
logout and account switch run through the explicit AccountActor command path,
which owns local persistence deletion, current-session teardown, and
store-backed account restore.

Password login and OIDC/MAS callback completion both enter `Authenticating`
through Rust-owned account commands and settle through the same
`LoginSucceeded` / `LoginFailed` reducer actions. Settlement is correlated by
`attempt_id` alone. `Authenticating.homeserver` is the user's requested input
(a bare server name, an MXID domain, or a URL) and Core may resolve it through
`.well-known` delegation or URL normalization before contacting the server, so
the SDK-reported `SessionInfo.homeserver` of a same-attempt success is
authoritative and is never compared with the requested text. Stale, cancelled,
or superseded attempts are fenced by their attempt id. OIDC authorization URLs and
CSRF state are command/event artifacts only: they may be returned to the WebView
so it can open the provider and correlate the callback, but they never enter
`AppState`, normal `Debug`, QA title tokens, or persisted settings.

A started interactive sign-in attempt is held by the account-tab manager as
pending callback-correlation state, at most one attempt per tab. An OAuth/MAS
attempt is correlated only by the exact nonempty CSRF state the SDK minted: a
callback with a missing, blank, duplicated, or different state, an unsolicited
callback, and an already-consumed attempt are all rejected. The legacy
`m.login.sso` fallback has no CSRF state — the SDK authorization carries an empty
state and the homeserver callback carries only `loginToken` — so such a callback
is correlated by the stricter-of-one rule: it completes a tab only while exactly
one legacy attempt is pending. A legacy callback never completes an OAuth
attempt, two pending legacy tabs make the callback ambiguous and it is rejected
rather than misrouted, and consuming the correlation makes a replay inert.
Registering a new attempt for a tab retires that tab's previous attempt, and
removing the tab drops its pending attempts. Classifying the callback URL shape
belongs to the Tauri platform adapter; the account-tab manager, not the adapter,
owns which tab a callback may complete. The login token and the callback URL
never enter diagnostics, snapshots, QA artifacts, or persisted settings.

## Account Tabs And Concurrent Sessions

The outer Rust-owned account-tab machine is independent from each account's
existing session/verification machine above. Each signed-in account owns one
independent `CoreRuntime`; its state, actor work, drafts, navigation, search,
and commands remain account-scoped. Selecting a tab changes only the selected
runtime. It does not stop, restore, or mark a background account's room read.

```mermaid
stateDiagram-v2
    [*] --> Shell
    Shell --> AddAccountSelected: first launch / no saved account
    Shell --> RestoringTabs: startup / saved account tabs
    RestoringTabs --> Shell: each restore settles / persisted selection unchanged
    Shell --> SelectedTab: SelectAccountTab(account key)
    SelectedTab --> SelectedTab: selected account runtime update
    Shell --> AddAccountSelected: AddAccountTab / no unfinished add
    AddAccountSelected --> AddAccountSelected: AddAccountTab / focus existing unfinished add
    AddAccountSelected --> AccountTab: authenticated identity / same tab becomes account tab
    AddAccountSelected --> Shell: cancel / preserve existing account tabs
    AccountTab --> SignedOutTab: LogoutAccount / selected account only
    SignedOutTab --> Shell: RemoveAccountTab
    SelectedTab --> SelectedTab: another account runtime update / selection unchanged
    Shell --> ShuttingDown: ShutdownAll / serialize after lifecycle operations
    ShuttingDown --> Closed: child cleanup joins / retain outcome
    Closed --> Closed: add/restore rejected / repeated shutdown returns retained outcome
```

- Manager shutdown holds the same lifecycle barrier as restore/add/remove,
  including an extracted child whose removal is still joining cleanup. It marks
  the manager terminal before draining children; future add/restore cannot
  recreate runtimes, and repeated shutdown retains an incomplete-cleanup result.
- Cancel and signed-out removal extract the child runtime under the lifecycle
  gate, update selection, and hand the child to a manager-owned retiring set
  whose cleanup join runs in a task the manager retains. The gate is never held
  across that join: a child joins only after every adapter connection to it is
  dropped, so waiting there would let a retained connection block selection,
  add, and later removals. Adapters drop their cached connection to the tab
  before asking Core to cancel or remove it; Core never depends on that order
  for liveness. Manager shutdown joins every retiring child as well as the
  remaining tabs, and a retiring child's cleanup failure becomes the retained
  incomplete-cleanup result. Only signed-out children retire this way, so a
  retiring child never owns a live Matrix client.
- The account-tab list, persisted order, and last-selected key have one outer
  manager owner. Startup chooses that key before restoring sessions; restore
  completion order never selects an account.
- There is at most one unfinished add-account context. It becomes an account
  tab in place once the Matrix identity is known. If that MXID already has a
  tab, the new context is rejected and the existing tab is selected; an existing
  account session is never logged out by cancellation or duplicate-login cleanup.
- Cancelling the unfinished add-account context is allowed only while it is
  unbound and signed out and another tab exists. It removes that tab, retires
  its temporary runtime as above, and selects the tab that was selected when the
  add flow started (falling back to a neighbour). An in-flight password or OIDC
  login cannot be cancelled this way.
- Selecting an account binds commands and their completions to that account's
  runtime. A result from an earlier selected tab cannot mutate another tab's
  state. Async forms, secrets, dialogs, and local drafts are reset when their
  owning account changes.
- Ready, verification, restore, and failure states are per tab. A verification
  gate or restore failure in one account does not block another ready account.
  Logout removes only that account's local session data and leaves a signed-out
  tab for reauthentication; removing the tab is a separate signed-out-only
  action.
- With concurrent sync, only the selected account is the actively viewed room.
  Background accounts may sync and notify, but are never auto-marked read. One
  outer owner aggregates native delivery and badges. Search crawling and media
  prefetch share one app-wide single-flight budget, with selected-account work
  preferred.
- The account-tab badge and that account's Home rail badge render one Rust-owned
  per-account attention policy (`AccountAttentionSummary`): the sum of the
  per-room `room_activity_unread_count` over conversations that are not muted and
  not low-priority, plus pending invites. This is the existing Home aggregate
  policy, including unread content from a Mentions-only room with no highlight.
  `AccountHomeItem.attention_count` retains that value for consumers needing both
  categories, while the Home rail and account-tab conversation badge display
  `unread_count` and show pending invitations separately. Core's account-tab
  snapshot (`AccountTabsSnapshot`) reads the same function for every tab, selected or background. The native
  Dock/taskbar `badge_count` uses the same per-room `room_activity_unread_count`
  for its conversation contribution. Server-only notification counters,
  highlights without an observed unread message, and manual unread markers do
  not create numeric conversation badges. The native total
  deduplicates rooms, applies the same mute/low-priority exclusions and aggregates
  across accounts. Pending invites remain Home/tab attention, separate from the
  joined-conversation native badge. Disabling native badges or lacking platform
  capability suppresses the native output, without changing in-app attention.
  Transient notification candidates retain their own notification policy.

## Room List Filter

The visible room list is a Rust-owned projection (`AppState.room_list`). React
renders `active_filter`, `sort`, and `items` and must not recompute filter
membership, section order, or activity sort.

### Room-list bootstrap readiness

Room-list membership has a separate Rust-owned readiness contract from the sync
lifecycle. The service can report that its task is running before it has proved
connectivity or delivered a complete room snapshot, so `SyncState::Running` is
not evidence that an empty room list is authoritative.

```mermaid
stateDiagram-v2
    [*] --> Uninitialized
    Uninitialized --> Loading: RoomListBootstrapStarted(generation, source)
    Loading --> Loading: RoomListSnapshotProvisional(current generation)
    Loading --> Ready: RoomListSnapshotAuthoritative(current generation)
    Loading --> Failed: RoomListBootstrapFailed(current generation)
    Ready --> Loading: RoomListBootstrapStarted(new generation)
    Ready --> Ready: RoomListSnapshotAuthoritative(current generation)
    Ready --> Failed: RoomListBootstrapFailed(current generation)
    Failed --> Loading: RoomListBootstrapStarted(new generation)
```

- `RoomListReadiness` carries `Uninitialized`, `Loading`, `Ready`, or `Failed`,
  plus a coarse `RoomListSource` (`Cache` or `Live`) and a monotonically
  increasing service generation. It contains no Matrix IDs or raw SDK errors.
- **Canon amendment (#1737).** The one SyncService-owned `RoomListService` is
  observed from the accepted sync run's start, not from its first committed
  response: the restored SDK store already holds rooms, and a trusted session
  may read them while the first response is pending. The existing
  `TimelineManager`-before-room-observer binding order, the single service, and
  the actor cancellation/join ownership are unchanged.
- Observation before the first response is never authority. A projection claims
  authority only when this sync run owns a committed room-list response and
  that response's reconciliation is complete with distinct entry identities.
  The SDK's `Loaded` loading state, elapsed time, a warm cached count, a cached
  `range_fully_loaded`, and a response that omits `count` are not evidence of a
  response: a count-less response stays a complete response *only after* the run
  has owned a committed response. Until then every observation is provisional,
  including an empty vector, so a provisional empty can never become an
  authoritative zero-room account (#409).
- Bootstrap start changes readiness to `Loading` and retains the last usable
  room/space/invite snapshot. A current-generation provisional observation
  merges observed Spaces and rooms by stable ID, refreshing or appending them
  while retaining entries absent from that observation; a known Space wins over
  an ordinary-room entry with the same ID. An unproven empty snapshot does not
  replace the retained snapshot.
- Only an authoritative snapshot from the current generation changes readiness
  to `Ready`. That snapshot may legitimately contain zero rooms and replaces the
  retained snapshot. A current-generation failure changes readiness to `Failed`
  while retaining the last usable snapshot for recovery.
- Provisional, authoritative, and failure actions from an older generation are
  ignored. This fences a retired SyncService observer when the runtime starts a
  replacement service generation.
- While the list is provisional, Rust keeps the projected unread/count values
  last-known and provisional (zero means no locally known unread, not
  server-confirmed all-read), keeps cached joined rooms, Spaces, child edges,
  positive DM/Space associations, and invites, and never evicts or
  reclassifies them from a partial observation. Navigation settles through the
  existing typed Rust selection, so an available cached room or Space can be
  read before the first response without a second selection state machine;
  drafts and per-Space memory are preserved, and an authoritative removal is
  what clears or retargets them. Cached invites are retained the same way: a
  provisional observation refreshes known invites and keeps the ones it did not
  observe, and only an authoritative snapshot retracts one. Opening cached
  content never sends, never releases a queued send, never changes crawler
  admission, and never writes a receipt or fully-read marker from a provisional
  projection.
- One limit is accepted for the phase that introduced the #1737 read
  exception. The SDK send queue is paused through its own session-wide and
  per-room enablement flags; a session-wide pause that lands between the
  room-level check and the room-level enable can still resume one room, and
  closing that gap needs the pause at the SDK's final network boundary (#1677).
- The desktop shell renders `ConversationAccess` (#1748). It reaches React
  through `FrontendDomainState.conversation_access` and an ordinary
  `StateDeltaChangedSlices` slice published whenever the projected value
  differs, so a renderer never re-derives admission and no renderer-local latch
  decides whether the shell opens. `readable` replaces the previous
  React-held "shell already exposed" latch, `list_authoritative` decides whether
  the sidebar may present a room-list total and is what keeps a provisional
  cache from looking confirmed, and `send_admitted` is the whole user-content
  composer admission for main, thread, and upload surfaces — not only encrypted
  rooms. The two notices are separate and both honest: the provisional-cache
  warning states that saved conversations, and last-known unread counts, may be
  missing or out of date, while the send-blocked reason names Secure Backup. A
  delayed first response is never described as offline.
- `RoomListUpdated` remains the compatibility path for already-authoritative
  room operations and tests; service bootstrap projection uses the guarded
  readiness actions above. Both entry and snapshot paths reject all non-Ready
  sessions before mutation, explicitly covering `SignedOut`, `Locked`, and
  `SwitchingAccount`; whole-state regression tests require unchanged state and
  empty effects.
- Search-crawler admission is guarded by `RoomListReadiness::Ready`; sync
  running alone must not enqueue a room crawl.

```mermaid
stateDiagram-v2
    [*] --> Rooms
    Rooms --> Unread: RoomListFilterSelected(Unread)
    Rooms --> People: RoomListFilterSelected(People)
    Rooms --> Favourites: RoomListFilterSelected(Favourites)
    Rooms --> Invites: RoomListFilterSelected(Invites)
    Unread --> Rooms: RoomListFilterSelected(Rooms)
    Unread --> People: RoomListFilterSelected(People)
    Unread --> Favourites: RoomListFilterSelected(Favourites)
    Unread --> Invites: RoomListFilterSelected(Invites)
    People --> Rooms: RoomListFilterSelected(Rooms)
    People --> Unread: RoomListFilterSelected(Unread)
    People --> Favourites: RoomListFilterSelected(Favourites)
    People --> Invites: RoomListFilterSelected(Invites)
    Favourites --> Rooms: RoomListFilterSelected(Rooms)
    Favourites --> Unread: RoomListFilterSelected(Unread)
    Favourites --> People: RoomListFilterSelected(People)
    Favourites --> Invites: RoomListFilterSelected(Invites)
    Invites --> Rooms: RoomListFilterSelected(Rooms)
    Invites --> Unread: RoomListFilterSelected(Unread)
    Invites --> People: RoomListFilterSelected(People)
    Invites --> Favourites: RoomListFilterSelected(Favourites)
```

- `RoomListFilterSelected { filter }` is accepted only for a Ready session and
  only when `active_filter` differs. It recomputes `room_list.items` from the
  current `rooms` and `invites` snapshots and emits `UiEvent::RoomListChanged`.
- `RoomListFilterApplied { projection }` updates the projection directly when
  the sync backend/RoomActor has already computed filtered entries (for example
  from sliding-sync dynamic adapters). It is accepted only when the projection
  changes.
- `RoomListUpdated` and `InviteListUpdated` recompute the projection for the
  current `active_filter`. They are applied only for the current Ready session;
  updates delivered after provisional entry, trust loss, logout, or account
  switching are stale and must not repopulate cleared normal projections.
- Activity ordering first ranks the Rust-owned `room_attention_projection`
  under each room's effective notification mode: an unmuted room with SDK-local
  unread content, then an unmuted room the user marked unread, then everything
  else. A server notification or highlight counter cannot prove a visible unread
  message, so alone it creates no rank, and muting a room removes it from both
  ranks. This is the behavior an explicitly persisted `Activity` value keeps
  (#542); ties, and all Recent-first ordering, consume only the Rust-owned
  `RoomSummary.conversation_activity` projection. The projection records an
  actual message, undecryptable encrypted message, or thread reply timestamp; it
  is independent from preview-oriented `latest_event`. The SDK's opaque
  `recency_stamp` never creates conversation activity; it only orders the
  activity-less group, as described below. Membership/state events, reactions,
  edits/replacements, redactions, receipts, typing, and presence never create
  conversation activity.
- Within an Activity attention rank, and for Recent-first ordering, rooms with
  conversation activity sort before rooms without it, then by descending
  conversation timestamp. Equal or absent conversation timestamps fall back to
  the room's SDK `recency_stamp` in descending order (present before absent), and
  then to case-folded `display_label` and finally `room_id`. The recency stamp is
  consumed only below every room that has conversation activity, so a newly
  joined DM still cannot outrank an existing conversation; inside the
  activity-less group it preserves the server's room order instead of collapsing
  the section into label order when the Event Cache window holds a single
  non-conversation event (#1364). React renders this order and must not re-sort
  room projections.
- Recent-first order is the product default for every sidebar scope and
  section: Home and each Space, for both the Rooms and DMs sections. Unread,
  mention, notification, and mute state stay visible through badges and
  highlighting but never change a row's position (#542). The sidebar's sort
  selector offers Recent and Name only, and the Name mode stays locale-aware.
  `RoomListSort::Activity` remains deserializable so a settings document an
  older build persisted keeps attention-first ordering until the user picks
  another mode, and the reducer owns that projection: React renders the
  Rust-projected order without re-sorting or re-filtering it.
- The reducer remembers the newest conversation activity it has observed per
  room in `AppState.room_activity`. It is a Rust-only local cache: it never
  enters the frontend snapshot, and it is persisted per account as an
  envelope-encrypted `room-activity/activity.v1.enc` under the account root with
  a key derived from the local unlock secret, so it is deleted with the account's
  local data. It is written only when the map advances; a room-list update that
  changes no activity writes nothing. Every installed snapshot merges the remembered value
  in before the projection runs, keeping whichever timestamp is newer, so a load
  that lands after a live projection never moves a room backwards; the cache
  then advances from the snapshot's live values. An authoritative snapshot, a
  confirmed local leave, and `RoomLeftLocally` prune rooms the client should no
  longer remember. The record is never authoritative about the room and never
  outranks a live value; it exists so a restart whose rooms carry no in-memory
  conversation event still opens the section in true recent order (#1364).
- Notification-mode and room-preference-load changes recompute the projection,
  emit `UiEvent::RoomListChanged`, and preserve the active selection.
  `RoomMarkedAsReadSucceeded` likewise reorders through its existing room-state
  recompute while clearing `marked_unread`, `unread_count`, `notification_count`,
  and `highlight_count`. Success/failure settles may normalize matching
  in-flight request bookkeeping outside Ready, but must not recreate room
  projections after the session has left Ready.
- `RoomMarkedAsUnreadSucceeded` changes only the explicit `marked_unread` flag
  and recomputes the projection. It must not fabricate an unread-message count
  for the native badge; `unread: false` likewise leaves server-reported message
  counts untouched. `RoomMarkedAsReadSucceeded` clears every counter after the
  SDK confirms the read marker, and a confirmed main-scope read boundary settles
  the room's main counters earlier (see
  [room-list settlement](#room-list-settlement)).
- The explicit room-wide **Mark all as read** (#2216) resolves the room's latest
  remote event in Rust, without opening the room, and sends the same private
  fully-read marker plus private receipt pair `mark_room_as_read` sends at that
  event. The receipt is deliberately unthreaded: per the Matrix spec it covers
  earlier events in the main timeline and in every thread, which is the only way
  to read a thread with no local cache. A room whose latest event is not a
  remote event only clears the manual unread flag.
  `RoomAndThreadsMarkedAsReadSucceeded` carries the written boundary and settles
  the room's main counters and every observed per-root thread-unread entry only
  while the room list still shows that boundary event; a list that moved on
  keeps its counts. A failed write changes no counter.
- Requested mark-read/unread actions are accepted only for known rooms in a
  Ready session and emit `RoomListChanged`.

### Unread Source Of Truth

Unread state crosses three Matrix concepts that must not be collapsed into one
local flag:

- `RoomSummary.unread_count` is the main-timeline unread-message count; thread
  replies are a separate field (see "Threads and attention"), notification and
  mention counts are separate observations, as is `marked_unread`, and no badge
  surface reads this field directly: it reads
  `koushi_state::room_activity_unread_count`. The primary
  source is the SDK's client-side `read_receipts` counters
  (`num_unread_messages` / `num_unread_notifications` / `num_unread_mentions`),
  because servers cannot classify encrypted mentions and Synapse 1.157.0 Sliding
  Sync returns zero dummy `unread_notification_counts`. This follows Element X iOS
  room-summary use of the SDK client-side counters; do not replace notification
  counts with plain unread-message counts.
  Those client counters are computed over the room's cached events only, and the
  room list keeps one timeline event per room, so for a room the client has never
  read they are a lower bound (a never-read room with several unread messages
  reports 1) until something paginates the room. While no own read receipt is
  anchored in the loaded timeline (`read_receipts().latest_active.is_none()`), the
  room-list projection therefore tops the notification and mention counters up
  with the server's `unread_notification_counts` (per-counter maximum). The
  standalone attention summary (`room_attention_summary_from_room`) applies the
  same counter top-up for the same room state, but not the room list's
  read-marker suppression, so the room list can still report less when a read
  marker covers the projected latest event. A nonempty
  `pending` is deliberately not part of that condition: an unmatched receipt does
  not make the client counters a lower bound, because they are counted from the
  newest boundary the SDK did find. The top-up must stay before the read-marker
  suppression below, so a stale server count is still zeroed when the fully-read
  marker or the unthreaded private receipt covers the projected latest event and
  the room is not manually marked unread. On homeservers that report dummy zero
  server counts the top-up is a no-op.
  The unread-message counter is not topped up: `notification_count` is the total
  number of unread *notifications* and not an unread-message count, so
  `RoomSummary.unread_count` keeps the SDK value. Two cold-start residuals follow
  and are accepted for now: a stored receipt can be recorded as active while its
  target is absent from the loaded chunk (undercount this projection cannot
  detect), and a muted room — whose `RoomAttentionProjection.display_count` is
  its raw unread messages, `RoomSummary.unread_count` plus
  `RoomSummary.thread_unread_count`, never the notification counter — still
  shows the SDK's lower bound until the room is paginated. Fixing either needs
  more loaded history, not a different counter.
  The vendored SDK keeps the counts already known for a room when a sync response
  carries no `unread_notifications` pair at all (an empty pair means "no count
  update", not "none"), so a later sync cannot silently zero the top-up.
  These observations can arrive later than a
  local command response, and historical Matrix Rust SDK releases have had
  unread-count/read-receipt convergence bugs (for example
  matrix-rust-sdk#6211, fixed upstream by matrix-rust-sdk#6406). Koushi must
  treat these counts as input snapshots, not as proof that a just-issued
  mark-read command succeeded or failed.
- A room is persistently marked read only after the Matrix read marker request
  succeeds. The request must update the fully-read marker and a private read
  receipt together; fully-read alone is not sufficient to clear notification
  counts across devices. Runtime read-marker commands use the room read-marker
  API directly rather than the timeline receipt helper, because the timeline
  helper may suppress a receipt it believes is already covered while the
  room-list unread snapshot is still stale.
- `m.marked_unread` is separate from read receipts/read markers. Marking a room
  read must also clear the explicit unread marker, while marking unread must not
  move the fully-read marker.
- Redacted events and the `m.room.redaction` events that delete them do not
  contribute unread notifications or mentions, even when cached push actions
  still say notify/highlight. Both remain valid receipt ordering boundaries;
  later unread messages retain their own counts.

Activity may temporarily suppress rows to keep the panel responsive, but that
suppression is not an authoritative read state. Any reducer action that clears
room unread counts must be driven by a successful RoomActor/SDK operation or by
a later SDK/server room-list snapshot that already reports the room as read.
After a local successful mark-read, the reducer may suppress a later nonzero
room-list snapshot only when the room was locally clear, a fully-read marker is
known, and the incoming room-summary latest event and last-activity timestamp
match the room as that mark-read cleared it. The reducer records that activity
when the success clears the counts and compares later snapshots with the record,
not with the current state: the locally clear state can since have moved to a
newer latest event (for example a room-list update that carries the new event
before its count), and that zero is not a read of the new event (#1683). If
latest activity changes, the unread snapshot is treated as new information and
is preserved.
On startup there is no prior `AppState` to compare against, so the SDK room-list
projection also reads persisted room account data / own receipts. If
`m.fully_read` or the current user's unthreaded private read receipt points at
the room summary latest event, nonzero unread/notification counts in that same
SDK snapshot are treated as stale and projected as zero. If the marker points
elsewhere, the counts are preserved until a timeline-aware path can prove event
ordering.
Do not reintroduce optimistic unread clearing in React or in Activity projection
code without a matching command-success correlation.

## Navigation

- Spaces filter non-DM rooms.
- DMs are shown in full only in Home (no active Space). When a Space is active,
  the DM section shows DMs where at least one counterpart is a member of that
  Space's room (any counterpart for group DMs); a DM matching no Space appears
  only in Home. The association is counterpart space-room membership, computed
  Rust-side as `RoomSummary.dm_space_ids` (DMs are never assigned to Spaces via
  `m.space.child`/`m.space.parent`). Direct-member observations are partial until
  the SDK marks that Space's members synchronized. Partial observations retain
  prior positive associations; only a complete observation may remove one.
  Selecting a Space starts hydration through the room-list owner, independent of
  opening the Space members panel. The sidebar and `People` room-list projection
  apply the same active-Space predicate.
- If no active Space is selected, the room list shows the non-DM rooms no
  joined Space's `child_room_ids` holds — a room a joined Space lists as a child
  appears under that Space only — plus all DMs (Home shows DMs in full). A parent
  Space this account has not joined never hides a room, so it stays at Home
  rather than vanishing from every scope. The Home Rooms section and its
  unread/highlight aggregates follow this set; the Home rail badge and the
  account-wide Activity view stay account-wide (#1589).
- Navigation remembers the last non-DM room selected inside each Space. Selecting
  a Space restores that room when it still belongs to the Space, otherwise it
  falls back to the Space's first non-DM room and retargets the timeline.
- Room-list updates clear an active Space or room if the item disappears.
- Selecting a room closes any open thread pane and emits a timeline subscription
  effect. It hydrates the selected room's active composer from the Rust-owned
  draft store; it does not reset the draft to an empty composer unless no stored
  draft exists.
- The renderer switches its primary pane to the timeline only after the typed
  `SelectRoom` settlement survives the current room-intent epoch and the
  authoritative snapshot has both `active_room_id` and `timeline.room_id` equal
  to the target. Composer-drain refusal, supersession, failed/no-op settlement,
  or a mismatched snapshot must not reveal the previously committed room as if
  the newer navigation succeeded. Invite acceptance and direct join delegate to
  this shared selection path and never switch the pane independently.
- Room and Space selection is purely local navigation (#1060). AppActor admits
  `SelectRoom`/`SelectSpace` (user and internal event-navigation selections)
  and reduces them through its single action-batch commit pipeline: session and
  room guards, composer hydration, request correlation, publication, the one
  request-correlated terminal and projection generations are unchanged, but no
  step waits for the AccountActor/RoomActor network-operation mailboxes.
  RoomActor never projects a selection. After publication and before the
  terminal, AppActor replaces one retained, latest-wins navigation-enrichment
  value (session key, active room, active Space; Home/cleared included, and an
  already-active room re-admits). RoomActor consumes it after its serial SDK
  work: it refreshes the active room's pinned events and hydrates the active
  Space's members, ignores demand for another session, and replays the current
  demand when a session is established or sync (the room-list observer) starts.
  An unknown room schedules nothing. Restoring persisted navigation at launch
  reduces `NavigationLoaded` instead of a selection, so the launch path admits
  the same demand when the restored active room or Space differs from the
  current one; the retained-demand replay then schedules the restored room's
  pinned events and the restored Space's members (#1738). A late actor echo of
  a selection has no request owner left and is dropped, so it cannot restore an
  older room.

Event navigation is a Rust-owned outer operation. Its lifecycle is normative:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Opening: accept intent / generation += 1
    Opening --> Opening: newer outer navigation accepted / old Superseded
    Opening --> Anchored: exact generation + request + target + projection identity
    Opening --> LiveFallback: exact owner + authoritative Missing + Activity/Search policy
    Opening --> InPlace: exact owner + ReplyQuote + live room view already shows the target row
    Opening --> Failed: exact owner + current timeout or coarse current failure
    Opening --> Idle: room/thread/date-jump/return-live/anchored-send/logout/account/session/room cleanup
    Anchored --> Opening: newer intent
    LiveFallback --> Opening: newer intent
    InPlace --> Opening: newer intent
    Failed --> Opening: newer intent
    Anchored --> Idle: outer navigation cleanup
    LiveFallback --> Idle: outer navigation cleanup
    InPlace --> Idle: outer navigation cleanup / accepted main-composer send
    Failed --> Idle: outer navigation cleanup
```

Event-navigation completions are admitted only for the current generation,
request, target, and focused projection identity. Only an authoritative SDK
missing result, or a settled focused projection without the target, permits the
Activity/Search live fallback; transport, timeout, storage, and other SDK
errors remain failures. AppActor owns the focused-context deadline and publishes
`Failed` for a current timeout. A newer outer operation supersedes the prior
owner across room, thread, date-jump, return-live, Activity, Search, Pinned, and
reply-quote navigation; displaced work settles benignly and cannot mutate
presentation, ownership, or the waiter. Rust publishes every terminal or clear
state before releasing its public waiter. The operation is transient and is not
persisted with navigation preferences. A cancel from the pending banner
(`CloseFocusedContext`) restores the selection the navigation displaced — the
Space, the room, or a Space with no open room — together with the prior
`room_list.active_filter` and per-Space selection memory
(`last_selection_by_space_id` / `last_room_by_space_id`), and a prior Space
that has since left the room list resolves to Home; the close completes only
after that restore is published (#1848, #1850). A Space-without-a-room prior is
restored by one action that selects the Space and opens no room
(`SelectSpaceWithoutRoom`), batched with `RestorePriorNavigationSnapshot`, so
neither the displaced navigation's room nor a switched filter or cancelled-room
Space memory is ever published half-restored or persisted (when the room list
is authoritative, restored memory is pruned against live Spaces and rooms).
`SelectSpace` instead opens the Space's preferred optional room, and an
unchanged Space keeps the room the navigation selected. A user Space or room
selection supersedes the navigation and keeps the user's choice. A room-list
filter chosen while the navigation is pending does not supersede it and
survives cancel.

While an event navigation is `Opening`, AppActor names its room in the retained
navigation demand (`gap_repair_hold`), published when `NavigateToEvent` is
accepted (so no later than the internal selection of that room) and cleared on
the AppActor turn after the navigation settles or is superseded. Each hold that
begins also bumps a retained generation (`last_gap_repair_hold`), so a manager
that polls only after the hold cleared still learns that a navigation opened
the room. If the navigation ended while the demand's `focused` is an anchored
view of that room, TimelineManager keeps holding the room until that view's
first backward page settles (a page that settled before the release counts),
the view stops being the demanded focused timeline, or
`EVENT_NAVIGATION_TIMEOUT` elapses, whichever is first. While a room is held
its live timeline has no foreground gap demand: TimelineManager never begins
one, from a selection or an actor replacement alike, and ends one already
running (`EndGapRepairDemand`: a batch in flight completes, no further batch
starts; a jump inside the open room selects nothing new). The parked demand
resumes (`ResumeGapRepairDemand`, which always inspects gaps, since the
live-tail snapshot settled while it was held queued no repair) once no hold
covers the room, and only if the room is still the foreground. The focused
build seeds from the room event cache around the target and the anchored
view's first backward page reads the same cache, so live-room repair
back-filling it before that page would decide the anchored view's first window
(#1634).

A reply quote's open-original activation is the same outer operation with source
`ReplyQuote`. Rust projects the quote's canonical `matrix.to` permalink and a
`can_open` flag from its state; only `Ready` and `Redacted` quotes activate, while
`Loading`, `Missing`, `Unsupported`, and `Failed` quotes stay inert. The source
uses the failing missing-target policy: a deleted or forbidden original settles
`Failed` and uses the existing navigation-failure surface instead of landing at
the live edge. React never builds the permalink or decides openability.

Presentation depends on whether the original is already on screen (#1981).
When the internal room selection found the room already active
(`AlreadyActive`) and the main pane shows that room's live timeline (no
`main_timeline_anchor`), Core first asks the live `Room` timeline actor whether
its current display window holds a row whose content event is the original
(`item_occupies_display_row`, matched by its own `content_event_id`). A yes settles
`InPlace { generation, source, event_id }` with `Committed`: no network lookup,
no focused build, no anchor, and the main pane stays live. Opening a focused
context there would swap the pane away and, because that focused window starts
at the room's live tail, straight back through the live-edge return. Any other
answer, a room change, an anchored main pane, or a missing timeline actor keeps
the focused-context path, where the focused row applies the transient target
emphasis. Other sources never ask and keep their documented paths.

`InPlace` is presentation for the live view the reader was looking at. The
renderer scrolls the row whose content event is `event_id` towards the centre,
starting again for each `generation`, and applies the same transient target
emphasis. Core read its own display window, which can be ahead of the diffs the
renderer has applied, so the renderer retries a missing row as items arrive and
places it a bounded number of times, and otherwise does nothing: it never repairs
or reports navigation state. A run that placed nothing spends no placement. The
settle has arrived only when the row's whole box is inside the timeline's visible
band — a row taller than the band, or one without a layout box, is judged by
intersection — and only against a height model that has stopped changing, because
the measurement a jump defers can move the row afterwards. Such a row is
recentred rather than left just above the band, and every correction is bounded
by the same placement budget (#1987). The reader's own scroll ends the jump:
after it, no item or measurement change moves the view back to the row. A newer
intent and every outer navigation cleanup clear `InPlace` like `Anchored`, and an
accepted main-composer send clears it too, because the send moves the reader to
the live edge.

```mermaid
stateDiagram-v2
    [*] --> NoRoom
    NoRoom --> RoomSelected: SelectRoom [joined room] / hydrate composer
    RoomSelected --> RoomSelected: SelectRoom [joined room] / close thread + hydrate composer
    RoomSelected --> NoRoom: RoomListUpdated [selected room removed]
    RoomSelected --> NoRoom: LogoutRequested/SessionCleared
```

Room selection has a separate private projection lifecycle. Reducer commit is
the public terminal: the correlated `IntentLifecycle::Committed` is emitted
exactly once and is never delayed by old-room cleanup, persistence, receipt
network calls, or timeline background work. Projection readiness must not emit
a second intent terminal.

```mermaid
stateDiagram-v2
    [*] --> ProjectionIdle
    ProjectionIdle --> ProjectionDesired: committed active room / generation++
    ProjectionDesired --> ProjectionDesired: newer generation / replace latest
    ProjectionDesired --> CachedReplay: foreground manager admission
    CachedReplay --> ProjectionSettled: InitialItems [current generation]
    CachedReplay --> ProjectionDesired: newer generation
    CachedReplay --> StaleDiscarded: completion [older generation]
    StaleDiscarded --> ProjectionDesired: latest desired retained
```

- `generation` is AppActor-owned and monotonic; request IDs correlate events
  but never order projections.
- The latest desired projection is a retained value plus bounded wake. A full
  ordinary actor mailbox cannot lose it, and an equal-generation replay may
  only strengthen `replay_existing` without replacing the original cause.
- Old-room invalidation happens before best-effort cleanup. New-room
  cancel/start/begin controls use the actor control lane; a missing
  cancellation acknowledgement is bounded by one absolute deadline.
- Actor-originated subscription effects are admitted only when their target is
  still the reducer-owned active room. Late A/B work cannot replace desired C.

Read-state convergence is a separate private lifecycle and never gates the
navigation lifecycle above:

```mermaid
stateDiagram-v2
    [*] --> ReadIdle
    ReadIdle --> ReadDesired: explicit command or eligible live-edge observation
    ReadDesired --> ReadQueued: one newest target per read key
    ReadQueued --> ReadInFlight: FIFO dispatcher slot [active < 4]
    ReadInFlight --> ReadConverged: SDK success or authoritative sync proof
    ReadInFlight --> ReadBackoff: typed failure / retain newest target
    ReadBackoff --> ReadQueued: exact due token
    ReadDesired --> ReadDesired: newer target replaces / dominated waiters transfer
    ReadQueued --> ReadDesired: newer target cancels older operation
    ReadInFlight --> StaleReadDiscarded: old session/actor/operation completion
    StaleReadDiscarded --> ReadDesired: current desired retained
```

### Confirmed read boundary

One confirmed boundary exists per account session and read scope: a room's main
scope, or one thread. Two writers propose it -- the read write the user's action
just had acknowledged, and an authoritative observation from sync -- and both
merge through `confirmed_boundary_accepts` in
`crates/koushi-core/src/read_state.rs`, as does every projection the
`TimelineActor` applies. Order comes only from the timeline's live position
index, never from event ids or arrival time:

```mermaid
stateDiagram-v2
    [*] --> BoundaryUnset
    BoundaryUnset --> BoundarySet: first target
    BoundarySet --> BoundarySet: same target [idempotent]
    BoundarySet --> BoundarySet: strictly greater rank
    BoundarySet --> BoundarySet: observation, index cannot place current
    BoundarySet --> BoundarySet: acknowledged write, index cannot place current
```

- Both positions are read from one index snapshot; a rank is only comparable
  inside its own generation, so the actor re-derives both instead of trusting a
  stored one.
- A boundary the resident window cannot place is incomparable: the index holds
  only what it can place, so neither side can be ordered. An observation keeps
  it and reconciles once the index places it again -- for a scope whose reads
  never produce a write (a thread with receipts disabled), only reopening does.
  The acknowledged write replaces it, because in the case this exists for, the
  boundary does not become placeable on its own: a room opens with a marker
  older than its live-edge window whenever more events arrived than the window
  holds, and keeping it there would pin the scope for the actor's whole life.

### Room-list settlement

The room list's unread and attention normally follow the server's Sliding Sync
echo. A confirmed room main-scope boundary lets the sidebar drop them earlier,
but only when the boundary provably covers what the list shows. The proof has two
halves, each made where its evidence lives:

```mermaid
stateDiagram-v2
    [*] --> ListKept
    ListKept --> ListSettled: boundary is the room window's newest event and the list's newest activity
    ListKept --> ListKept: a newer event exists (timeline or list)
    ListKept --> ListKept: boundary unplaceable in the window
    ListSettled --> ListKept: a newer activity arrives
```

- **Core** (`TimelineManagerActor`) publishes
  `AppAction::ConfirmedReadBoundarySettled` only for the boundary of a write this
  device sent, and only when the current-generation position index names it as the
  room window's newest *readable* row: a state row or a thread reply may be newer
  without being activity of the main conversation. Hiding is a display decision,
  so a hidden row still counts as activity and still blocks. An observation never
  publishes: it reads `m.fully_read` account data, which no server derives unread
  counts from. An unplaceable boundary, or one a later event follows, publishes
  nothing, and the index is read again after the waiters settle so a row projected
  in between cannot be zeroed.
- **The reducer** (`reducer/live_signals.rs` → `reducer/room.rs`) publishes the
  boundary as the room's read position regardless of the foreground room, and
  clears the room's main unread and attention only while the room list's own
  newest activity is that same event, the session is ready, the room is in the
  projection, and the reader has not marked the room unread. Room-level
  notification and highlight counters are kept while a thread in that room is
  unread, because they can include thread replies this device has not observed and
  a thread highlight cannot be restored once dropped.

Preserved by construction, because they are different scopes or different
intents: a thread's unread and mention counts, an explicit mark-unread (a room
that is marked unread is not settled at all, so a stale snapshot can neither clear
that intent nor resurrect counts under it), and every other room's counts. Reading
a room is not a request to forget that a reader marked it unread.

The proof is conservative, so a settlement that cannot be proven is simply not
made: a list whose newest activity is a thread reply, a boundary the resident
window no longer holds, or a readable row the window holds but the list does not
keeps the counts until the echo arrives.

Rust keeps the local viewed boundary separate from server-confirmed read state.
For the displayed read divider, comparable local and confirmed boundaries in the
same canonical window use the newer position, mapped to a visible event at or
before that position. A stale local boundary cannot override a newer confirmed
one. Every loaded boundary (including a hidden local or confirmed event) maps
to the nearest visible in-scope event at or before it, even when unread events
follow. Without a loaded local boundary and with no remote unread events, the
existing own-message-tail display advancement remains valid. The receipt itself
is unchanged. Missing positions retain conservative fallback behavior. This display choice does not acknowledge unsent receipts or change
server-based unread counts.
Replaying `InitialItems` for a new or returning subscriber also republishes the
current `NavigationUpdated` snapshot, even when it is unchanged within the actor.
An earlier consumer having received that snapshot is not evidence that the new
consumer has it; room-level fallback must not substitute for thread read state.
The renderer retains the Rust navigation snapshot alongside rows by TimelineKey,
so mounting after a replay does not lose the snapshot. Same-owner/same-generation
row replays preserve it; resync or changed actor/timeline generation clears it.
Navigation is accepted only after rows initialize, and is never reconstructed
from room read state for a Thread. This mirror relies on the existing Core actor
generation emission gate and ordered InitialItems/NavigationUpdated delivery;
it does not infer receipt ordering or acknowledge reads.
Only a current Room or Thread actor may admit an at-bottom, gap-free, latest
attention-eligible event with exact position and actor-generation evidence.
An actual visible latest reply in a Thread is read even when the client placed
it in view while opening the pane; arrival method is not a substitute for
viewport evidence. A reply outside the viewport, or behind a visible gap,
remains unread.
Room observations require the atomic fully-read/private-unthreaded key and, when
receipt privacy permits, the room-wide public key. Neither receipt targets a reply. Separately, a foreground
Room viewport may report the exact replies whose body ends stayed visible for
500 ms after scrolling settled. This does not require the room's live edge.
The Room actor checks the window revision, actor and timeline generations,
visible range and thread relation. Core admits a thread-scoped read only for
a verified latest reply. The receipt targets the reported event, including
when another reply arrives during dispatch. It respects the public receipt
preference. Room display alone never sends this intent for another thread,
an off-screen reply, or a reply from a discarded viewport.
Hidden-edit notification repair uses the same SDK-local notification counter as
the room list; server notification counters are not interchangeable with it.
Thread observations require
only their per-root threaded key; Focused timelines never originate automatic
read intent. React renders `pending`/`failed`/`synced`/`notRequested` and the
Rust-derived divider but sends no viewport-derived receipt commands.

Each private read key retains one desired target and at most 32 explicit
waiters. The manager keeps at most 128 actor-scoped correlations and retires
them with the actor, account, or session. A four-slot FIFO dispatcher owns all
network starts; cancellation keeps its slot until the exact cancelled
completion. Failed keys leave the ready queue during exponential capped
backoff, and only their current due token may re-enqueue them, so healthy peers
cannot starve. Command waiters may report a terminal failure while the retained
newest target continues toward convergence.

The encrypted V2 outbox stores one event ID per key. V1 vectors migrate
conservatively using their last stored item; V2 is atomically written before V1
is removed, malformed V1 remains for diagnosis/retry, and a valid V2 wins over
and cleans a leftover V1. Persistence, retry, correlation, actor projection,
and completion are fenced by session, actor, target, and operation identity.
Diagnostics expose only closed stage/failure/count/delay-bucket fields.

### Space rail order

The Space rail follows Element's top-level Space order. Each Space carries
the `order` of its `m.space_order` room account data (MSC3230) as last synced,
`SpaceSummary.order`; the SDK stores the stable `m.space_order` type and
Element's unstable `org.matrix.msc3230.space_order` under one key, so either is
read. The projection sorts Spaces with an order first, ascending by that string
then by room ID, then Spaces without one by room ID. Koushi keeps no
device-local Space order: a Space missing from one room-list snapshot simply is
not shown, and returns at the position its own account data gives it.

The rail is flat and lists every joined Space, subspaces included, so the rule
applies to all of them and a drag may write `m.space_order` on a subspace.
Element applies `m.space_order` only to top-level Spaces and orders a
subspace through its parent's `m.space.child`, so such an order only matters to
Element if the subspace becomes top-level.

- `ReorderSpaces` carries the complete visible order. The reducer rejects an
  order that is not a permutation of the current Spaces, then plans the fewest
  `order` writes that make the sort produce it: Spaces whose existing orders
  already ascend keep them, a trailing run of order-less Spaces already in
  room-ID order stays order-less, and the rest get new strings strictly
  between their neighbours (printable ASCII, at most 50 characters; when no
  such string fits, the planner rewrites every ordered position).
- The planned orders show at once as local echoes, the projection re-sorts, and
  the reducer emits `RoomListChanged` and `WriteSpaceOrders`. AppActor hands the
  writes to RoomActor, which writes them in order as room account data and
  stops at the first failure: that write and every later one report
  `SpaceOrderWriteFailed`. Writes that already landed stay (room account data
  cannot be taken back), so a failed multi-write reorder can leave a mix of old
  and new orders, which sync then shows as it is.
- An echo remembers the newest order written for its Space, the earlier writes
  still in flight, and the order sync last carried. A room-list update carrying
  the newest order ends the echo; one carrying an earlier write of ours keeps
  the newest order showing, so a second drag before sync does not flicker; any
  other order (another client's) ends the echo. A failure of the newest write
  ends the echo and shows the synced order; a failure of an earlier write only
  forgets it. An authoritative room list drops echoes for Spaces it no longer
  lists.
- A sync update whose only change for a joined room is room account data still
  wakes room-list projection when it carries `m.space_order`, so an order
  changed on another device reaches the rail.
- Migration: builds before this rule kept a local order under the navigation
  store's `space_order` key. It loads as `NavigationState.legacy_space_order`.
  The first live authoritative room list (or the navigation load, if that list
  came first) seeds it once: only when no listed Space has an order yet, it is
  planned like a reorder (Spaces it never saw follow in room-ID order) and
  written; either way the legacy order is then cleared, so an order set in
  Element, or seeded from another device first, always wins. A cached room list
  never seeds, because Spaces cached by older builds carry no order.

## Room Tags

Room tags are Rust-owned room-list state. `RoomSummary.tags` carries the
Element-aligned subset of Matrix `m.tag` data that affects product IA today:
favourite and low priority. React may render tag affordances and dispatch typed
commands, but it must not locally decide tag membership, mutually-exclusive tag
cleanup, or section membership.

```mermaid
stateDiagram-v2
    [*] --> Untagged
    Untagged --> Favourite: RoomTagSet(Favourite)/RoomTagsUpdated(favourite)
    Untagged --> LowPriority: RoomTagSet(LowPriority)/RoomTagsUpdated(low_priority)
    Favourite --> Untagged: RoomTagRemoved(Favourite)/RoomTagsUpdated(empty)
    LowPriority --> Untagged: RoomTagRemoved(LowPriority)/RoomTagsUpdated(empty)
    Favourite --> LowPriority: RoomTagSet(LowPriority)/RoomTagsUpdated(low_priority)
    LowPriority --> Favourite: RoomTagSet(Favourite)/RoomTagsUpdated(favourite)
```

- `RoomTagsUpdated { room_id, tags }`, `RoomTagSet { room_id, tag, info }`,
  and `RoomTagRemoved { room_id, tag }` are accepted only when the session is
  Ready. Late deliveries after logout, restore, lock, or account switch are
  ignored.
- Unknown `room_id` inputs are ignored; tag actions never synthesize a room.
- Favourite and low-priority are mutually exclusive in the reducer. Setting one
  clears the other, matching the SDK `set_is_favourite` /
  `set_is_low_priority` behavior.
- Successful tag changes emit `RoomListChanged`. Phase B room-list sections
  (Favourites / People / Rooms / Low priority) are derived from this Rust-owned
  snapshot, not from React-local menu state.

### Sidebar Sections And Low Priority

`SidebarModel.sections` is the Rust-owned projection React renders. The three
visible conversation sections are mutually exclusive over the current Home or
Space scope, so one conversation appears exactly once:

- `sections.rooms`: in-scope non-DM rooms without the low-priority tag.
  Favourites stay in this section; `sections.favourites` remains a derived
  convenience list of the same items and is not a separate visible section.
- `sections.people`: in-scope DMs without the low-priority tag.
- `sections.low_priority`: in-scope low-priority conversations, rooms and DMs
  together, in the Rooms sort order.

`space_rooms` and `global_dms` remain the unsectioned in-scope lists. They are
inputs to the sections and to Rust-owned aggregates; they are not the render
source for a visible section. Home covers the conversations no Space scope
lists — every DM, and every non-DM room no joined Space holds in its
`child_room_ids` (#1589) — a Space covers its child rooms plus
`dm_space_ids`-scoped DMs, and a low-priority conversation outside the active
Space is not mixed in. React must not classify tags, merge sections, or hide a
section by tag.

Low priority is an attention-suppression tag, not a mute and not a read action:

- Low-priority conversations do not contribute to OS notifications, notification
  sound, the Dock/taskbar badge count, the Home and Space rail unread/highlight
  totals, or the Rooms/DMs section unread/highlight aggregates, including their
  mentions. The existing Activity recent/unread exclusion is unchanged. Pending
  invites are counted separately and stay unaffected.
- The Home rail's `AccountHomeItem.attention_count` and the account-tab badge are
  the shared per-account attention policy ("Account Tabs And Concurrent
  Sessions"). It applies the same muted and low-priority exclusions as the Home
  aggregate; a room's notification mode (Mentions-only or otherwise) is not an
  aggregate exclusion, so a non-muted, non-low-priority Mentions-only room keeps
  contributing its shared conversation attention to Home, its Space rail and
  section totals, the account tab and the native persistent badge.
- The room's own raw `unread_count`, notification/highlight counts, and read
  receipts are preserved, so the low-priority row still shows real unread state.
  Setting the tag never marks the room read and never writes a server push-rule
  mute.
- Tag set, tag removal, and other-client account-data sync recompute sections
  and aggregates from the next Rust snapshot. Removing the tag restores badge
  contribution without replaying notifications or sound for existing messages,
  because a metadata-only observation raises no transient candidate.
- `SidebarModel.space_unread_count` / `dm_unread_count` /
  `space_highlight_count` / `dm_highlight_count` are the Rooms and DMs section
  aggregates for the current scope. They exclude low-priority and muted
  conversations and are not recomputed from visible rows: React renders the
  Rust value even when search hides rows or a section is collapsed, and it must
  not sum per-room counts or add highlights on top of the unread total. The
  low-priority section itself gets no aggregate attention badge.
- The low-priority section is collapsible per scope through
  `SidebarSectionKind::LowPriority` and `SidebarScopeSettings.low_priority`.
  When that scoped preference is unset, the legacy device-global
  `SidebarCollapsedSections.low_priority` flag is the compatibility fallback.
  The section has no independent sort; it follows the scope's Rooms sort.
- `RoomActor` routes `RoomCommand::SetTag` / `RemoveTag` through
  `koushi-sdk` tag wrappers, emits `RoomEvent::RoomTagSet` /
  `RoomTagRemoved`, reliably dispatches the reducer action that updates
  `RoomSummary.tags`, and does not immediately refresh the room list. The SDK
  tag calls send account-data changes to the homeserver, so the next sync
  snapshot is canonical; an immediate local refresh can still contain stale
  tags and must not overwrite the reducer projection.

#### Sidebar Section Row Bound (#1363, #1366)

A visible section shows at most `SIDEBAR_SECTION_DEFAULT_VISIBLE_COUNT` (5) rows
unless it is expanded. The bound covers `sections.rooms`, `sections.people`, and
`sections.low_priority`; `sections.favourites` is a derived convenience list
and not a bounded section, and not-joined keeps its unbounded rendering.

```mermaid
stateDiagram-v2
    state "Bounded (visible_limit rows + pinned open row)" as Bounded
    state "Expanded (persisted expanded)" as Expanded
    [*] --> Bounded: settings without expanded
    [*] --> Expanded: settings with expanded
    Bounded --> Expanded: SettingsUpdateRequested(sidebar_section.expanded=true)
    Expanded --> Bounded: SettingsUpdateRequested(sidebar_section.expanded=false)
```

```mermaid
stateDiagram-v2
    state "No reveal" as Idle
    state "revealed_sidebar_section (scope + section)" as Revealed
    [*] --> Idle
    Idle --> Revealed: SelectRoom/SelectSpace settles in a collapsed section
    Revealed --> Idle: user collapse choice for that scope x section
    Revealed --> Idle: the active conversation is cleared
    Revealed --> Idle: NavigationLoaded replaces navigation
```

- The persisted preference is `SidebarSectionSettings.expanded` (default
  `false`), stored per scope x section next to `collapsed` and `sort`, written
  through `SidebarSectionPatch.expanded`. A scope key is `__home__` or the Space
  id (`sidebar_scope_key`). An older settings file that lacks the field stays
  bounded, and an inactive or legacy `low_priority` entry defaults to bounded.
- Truncation is Rust state. `SidebarModel.section_bounds` carries one
  `SidebarSectionBound` per section, projected by
  `SidebarSectionBound::project(total_count, persisted_expanded,
  active_room_index)`: `visible_limit`, `total_count`, `visible_count`,
  `hidden_count`, `expanded`, `pinned_row_index`, and `shows_expand_control`.
  React slices the matching `sections` list with `visible_count`, renders the
  row `pinned_row_index` names when Rust set it, and renders the control only
  when Rust set `shows_expand_control`; it must not derive a limit, a hidden
  count, or a visibility decision, and no second truncation path may exist.
- `expanded` is the persisted preference and nothing else. The fold control is
  honest: a press that asks for five rows gets five rows even when the open
  conversation is one of the rows the bound hides (#1939). The open
  conversation is nevertheless never hidden by the bound: while `expanded` is
  `false` and `active_room_index >= visible_limit`, the projection sets
  `pinned_row_index` and the renderer draws that single row below the bounded
  rows. `hidden_count` discounts the pinned row; `shows_expand_control`
  discounts the row a fold *would* pin, so the control is decided by the folded
  bound even while the section is expanded: a section the pin already shows in
  full offers no control that could not change what is visible. This also
  covers a reorder that pushes the open conversation past the bound, and moving
  the open conversation inside the bound or closing it drops the pin again.
- Collapse and bound are independent dimensions with a defined rendering for
  every combination: a collapsed section renders no rows and no control; a
  bounded section renders `visible_count` rows plus the pinned row plus the
  end-of-list expand control; an expanded section renders every row plus a fold
  control in the section header (only while folding would hide a row), between
  the create and options buttons where the section has them. Each bound action
  has exactly one control, so the two never coexist, and the end-of-list
  control only ever expands. The section toggle changes only `collapsed`; the
  bound control changes only `expanded`.
- `SidebarModel.space_unread_count` / `dm_unread_count` /
  `space_highlight_count` / `dm_highlight_count` and the section header count
  report the whole section. The header count is the pre-truncation list length
  and never the bounded row count, and the unread badge stays the Rust-owned
  whole-section value.
- Entry into a collapsed section reveals it: `NavigationState
  .revealed_sidebar_section: Option<SidebarSectionReveal>` records the scope and
  section of a settled conversation selection, set by `SelectRoom` and
  `SelectSpace` and applied by the projection only while the open conversation
  is in that section and the scope matches. The reveal is session state
  (`serde(skip)`, never part of the encrypted navigation payload), so a restart
  honors the persisted preferences instead of replaying it. The user's own
  collapse choice for the same scope x section clears it, as does clearing the
  active conversation. The bound toggle is the other dimension and leaves the
  reveal alone: ending it there would re-collapse a section the bound control
  sits in, so "Show more" on a revealed section shows more rows.
- The search/filter box is renderer presentation state: while it is non-empty
  every matching row renders and no bound control appears, and clearing it
  restores the bound. Ordering and truncation remain Rust-owned, so the filter
  exception must not move ordering into React.
- This is a deliberate divergence from Element Web's room list V3, which
  virtualizes without truncating and keeps only per-section expansion state.
- The browser harness and browser-fake snapshots look their bounds up in
  `apps/desktop/src/test/sidebarSectionBounds.generated.json`, which a
  `koushi-state` test writes and asserts against the Rust projection. A shape the
  fixture does not cover renders every row, and so does a bound whose row count
  disagrees with the list in hand (a stale fake snapshot): a bound Rust did not
  project for this list cannot hide one of its rows.

## Invites And Direct Messages

Incoming invite state is Rust-owned in `AppState.invites`. React may render the
invite list and submit commands, but it must not synthesize invite receipt,
acceptance, decline, or DM-start lifecycle state locally.

```mermaid
stateDiagram-v2
    [*] --> Empty
    Empty --> Listed: InviteListUpdated(non_empty)
    Listed --> Listed: InviteListUpdated(replace_snapshot)
    Listed --> Empty: InviteListUpdated(empty)
    Listed --> Empty: LogoutRequested/LogoutFinished/SessionCleared
```

- `InviteListUpdated { invites }` is accepted only when the session is Ready.
  It replaces the whole invite snapshot and emits `RoomListChanged`; duplicate
  or stale SDK deliveries must be folded into the next Rust-owned snapshot.
  Provisional and authoritative room-list snapshots normalize invite avatars as
  `NotRequested`, so the reducer carries an existing invite avatar thumbnail
  (Ready, Loading, or Failed) forward only when both the invite room id and the
  MXC URI still match. A changed or removed MXC starts `NotRequested`; the
  normalizer never reads prior state.
- `InvitePreview` carries room id for command correlation plus display name,
  `display_name_placeholder`, optional topic, optional inviter display name,
  and `is_dm`. GUI code must treat those fields as render data, not as a local
  membership state machine.
- `AcceptInvite` joins the invited room/space and emits
  `RoomEvent::InviteAccepted`; `DeclineInvite` leaves/forgets the invite and
  emits `RoomEvent::InviteDeclined`; `StartDirectMessage` reuses an existing
  joined DM or creates one through the SDK, then emits the request-correlated
  `RoomEvent::DirectMessageStarted`. The start outcome requires that event and
  the same-account room in the current Core snapshot. An already projected DM
  may settle at the command's baseline `StateDelta` generation; a newly created
  DM waits until its room appears in the projection. A room in the snapshot
  alone, without the matching event, never completes the request. With
  `missing = Report` (#1494; the default is `Create`) the command never
  creates a room: when no reusable DM exists it emits the request-correlated
  `RoomEvent::DirectMessageMissing`, which settles at once as a benign no-op
  without waiting for a projection. The Tauri `start_direct_message` command
  takes `createIfMissing` and returns the settlement with `status: "opened" |
  "missing"` (#1702). Person-targeted starts (a sender avatar, a People row's
  Message, Profile's Send message) pass `false`: an existing DM opens, and a
  missing one opens a confirmation whose only creating action, "Start chat",
  repeats the command with `true` once. The New DM dialog, where the user types
  the Matrix ID, passes `true`. These
  commands carry normal request ids; GUI pending/settle feedback must come from
  Rust events/snapshots. A direct-message start is pending in
  `AppState.basic_operation` (`StartingDirectMessage`, #1518; see Basic
  Operations).
- `RoomActor` owns projection from the single live `SyncService` and its
  `RoomListService`. The entries adapter uses the non-left filter so
  visible invited-room diffs wake projection. A bounded entries head is not a
  complete change feed: an invite may commit outside that head without emitting
  an entries diff. The same observer also listens to the base client's
  post-commit room-update broadcast as an auxiliary wake, coalesces queued
  batches, and reprojects only for an invite payload, an invite-membership
  change, or one bounded lag recovery. Ordinary joined-room updates with an
  unchanged invite fingerprint do not rebuild the room list. A closed auxiliary
  broadcast disables that arm without ending the authoritative entries
  observer, and this path never creates a second sync owner or
  `RoomListService`. Joined rooms/spaces are still normalized from
  `RoomState::Joined`; invite previews are normalized from
  `client.invited_rooms()`.
- The local core `invites_dm` QA scenario is the Phase A proof:
  `invite_recv=ok invite_accept=ok invite_decline=ok dm_start=ok`. Its output
  must remain private-data-free; do not print Matrix room IDs, user IDs, invite
  names, or raw SDK errors for this stage.
- The Phase B GUI is a view over the same Rust state. React may keep only
  presentation state for the currently visible pane, the selected invite
  preview, and unsent user-id drafts. Accept/decline/start-DM/invite-user
  actions cross the Tauri adapter as typed commands and must render their
  result from the returned Rust snapshot or subsequent state event. The browser
  headless IPC-contract test covers `accept_invite`, `invite_user`, and
  `start_direct_message`; the Linux virtual-display lane covers real WebView
  invite acceptance and DM start against disposable local Tuwunel. Simplified
  Sliding Sync invite projection remains covered by the Phase A core `invites_dm`
  local QA on Tuwunel and Synapse.

### Invite Workflow Admission

Accepted Open/Close/Query/Scope/Select/Remove actions emit `InviteWorkflowChanged`,
including idempotent accepted edits. The core publishes that projection before
emitting the request-correlated terminal `IntentLifecycle` outcome. Rejected
edits settle as failed no-ops, without changing the projection. Consumers must
report transport failures separately from an empty candidate search.
An accepted idempotent edit may settle at the baseline generation, but only
after its own correlated terminal arrives and the expected projection matches.

The invite-user workflow is a Rust-owned reducer projection. Its destination may
be either a joined room or a known Space; `InviteWorkflowState.query.room_id`
retains its historical wire name for both kinds of destination.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Editing: Open [disclosure context + known destination]
    Idle --> Editing: First Query [Ready + known destination]
    Editing --> Editing: Query/Scope/Select/Remove [Ready + active destination + not Pending]
    Editing --> Pending: Batch [Ready + exact scope/targets]
    Pending --> Completed: Completion [request + destination match]
    Pending --> Failed: Failure [request + destination match]
    Failed --> Failed: Query/Scope/Select/Remove [Ready + active destination]
    Completed --> Completed: Query/Scope/Select/Remove [Ready + active destination]
    Failed --> Pending: Retry [Ready + exact scope/targets]
    Completed --> Pending: Resubmit [Ready + exact scope/targets]
    Editing --> Idle: Close/session cleanup
    Pending --> Idle: Close/session cleanup
    Completed --> Idle: Close/session cleanup
    Failed --> Idle: Close/session cleanup
```

| Action | Admission guard |
| --- | --- |
| `InviteWorkflowOpened { room_id }` | A Ready or recovery-disclosure session (`AwaitingVerification`, `Verifying`, `AwaitingBootstrapConfirmation`, or `Locked`), a known room-or-Space destination, and no Pending operation. After admission it may refresh only scope/history/query-room disclosure projection; recovery admission is read-only. |
| `InviteWorkflowClosed` | Always admitted and resets the workflow, including SignedOut and every cleanup state. |
| `InviteTargetQueryChanged { room_id, .. }` | Ready, known room-or-Space destination, no Pending operation, and the active destination is `None` (the Space-panel first-query path) or the same room/Space. A query for another active destination is stale and cannot rebuild the query. |
| `InviteScopeSelected { room_id, scope }` | Ready, known active matching destination, no Pending operation, and a scope plan owned by that destination containing `scope`. |
| `InviteTargetSelected { room_id, user_id }` | Ready, known active matching destination, no Pending operation, and a currently selectable query candidate. A mismatched destination is never rebuilt. |
| `InviteTargetRemoved { user_id }` | Ready, known active destination, no Pending operation, and `user_id` is currently selected. |
| `InviteBatchRequested { request_id, room_id, user_ids, scope }` | Ready, known active matching destination, no Pending operation, destination-owned plan containing `scope`, effective scope equal to the selected scope or (when absent) the plan default, and a nonempty `user_ids` vector exactly equal to selected target IDs in projected order. |
| `InviteBatchCompleted` / `InviteBatchFailed` | Only a Pending operation with the exact request ID and destination settles. These are settlements, not Ready-gated commands. |

Invalid invite actions are effect-free and leave every field unchanged. Open,
query, scope, selection, and batch admission uses room-or-Space existence rather
than `room_exists` alone. Ready-only editing remains blocked in all recovery
states even when Open projects `InviteHistoryReadiness::RecoveryRequired`.
Completion clears selected targets only after exact correlation; failure keeps
them for retry. A Pending operation fences every edit and new batch. Failed and
Completed operations therefore retain their edit self-edges and may retry or
resubmit through the same exact-scope/ordered-target guard. `CapabilityBlocked`
does not authorize new commands, but an intact Pending owner may settle by
request-plus-destination correlation without a shared projection-context helper.
Canonical lock, logout, and account-switch cleanup clears Pending before any late
settlement, making those late completions/failures inert.

## Room-Subscription Residency

Room-subscription residency is actor-private Rust state owned once per account
session by `TimelineManagerActor`; it is not a reducer/GUI DTO. The desired set
is uncapped and in-memory only.

```mermaid
stateDiagram-v2
    [*] --> NotResident
    NotResident --> Resident: Opened/ValidVisible/ValidRestored/LocalJoinSucceeded
    NotResident --> LeavePendingObservation: LeaveOrDeclineSucceeded [admitted manager ack]
    NotResident --> NotResident: LeaveOrDeclineFailed/AdmissionRejected
    Resident --> Resident: Duplicate/ActorUnsubscribe/Rebuild/Replay/UnknownPosIntentRetained
    Resident --> Resident: LeaveOrDeclineFailed
    Resident --> LeavePendingObservation: LeaveOrDeclineSucceeded [admitted manager ack]
    LeavePendingObservation --> LeavePendingObservation: Visible/Restored/StaleGeneration/JoinedBeforeLeft
    LeavePendingObservation --> LeftObserved: CurrentGenerationMembershipLeft
    LeftObserved --> LeftObserved: Visible/Restored/DuplicateLeft/StaleGeneration
    LeavePendingObservation --> Resident: LocalJoinOrAcceptSucceeded [admitted manager ack]
    LeftObserved --> Resident: LocalJoinOrAcceptSucceeded [admitted manager ack]
    LeavePendingObservation --> LeavePendingObservation: LocalJoinOrAcceptFailed/AdmissionRejected
    LeftObserved --> LeftObserved: LocalJoinOrAcceptFailed/AdmissionRejected
    LeftObserved --> Resident: CurrentGenerationMembershipJoinedOrInvited
    Resident --> [*]: Logout/AccountSwitch/Reset/AccountDeletion
    LeavePendingObservation --> [*]: Logout/AccountSwitch/Reset/AccountDeletion
    LeftObserved --> [*]: Logout/AccountSwitch/Reset/AccountDeletion
```

- Opened timeline rooms, successfully delivered unique non-left room-list
  entries, and SDK-restored rooms with matching Sliding Sync continuity are
  additive inputs. Timeline actor closure and view changes never remove a room.
- A successful direct leave or invite decline enters
  `LeavePendingObservation`, removes the room from the desired SDK set, and
  blocks both restored and visible evidence from re-adding it. A failed
  operation leaves `Resident` unchanged.
- `RoomCommand::LeaveSpace { space_id, child_room_ids }` leaves a Space
  together with a chosen subset of its joined child rooms. The candidates are
  the Rust projection `SpaceRailItem.leave_candidates` (joined, non-DM rooms in
  `SpaceSummary::child_room_ids`, with `in_other_space` when another joined
  Space also shows the room); AppActor re-admits `child_room_ids` against the
  same projection, dropping anything else. RoomActor leaves each admitted child
  as a direct leave in order and stops at the first failure with
  `OperationFailed`, keeping the Space joined so a retry offers only the rooms
  still joined. After every child succeeds it leaves the Space and emits the
  ordinary `RoomLeft` for the Space. Subspaces are never left recursively.
- External membership transitions preserve SDK receipt order. Only `left`
  followed later by `joined|invited` clears leave state; `joined` before `left`,
  duplicate updates, delayed projections, and stale core generations cannot.
  Successful local accept/direct-join/directory-join may clear leave state
  immediately because its admitted SDK operation is authoritative.
- The private control binding carries the exact `Arc<MatrixClientSession>` plus
  manager handle. Every local leave/decline/join/accept first requires pointer
  identity with RoomActor's current session; mismatch during replacement fails
  before the SDK call. It then snapshots a manager-instance operation permit,
  waits for the residency acknowledgement, and holds the permit through the
  handler's final success/failure reducer action and `CoreEvent`. Account teardown first closes
  admission and drains permits while that manager is alive, then replaces or
  drops it. This prevents an old completion from mutating a new account and
  prevents a successful same-session operation from being lost.
- UnknownPos clears actual SDK coverage, not the in-process desired intent. The
  manager may reconcile that intent again, but the SDK still owns members-missing
  invalidation, reload, and Megolm rotation. Session teardown drops all residency
  and leave state; no separate persistence or LRU exists.

## Timeline And Thread

### Timeline Diff Relay Recovery

A room-timeline SDK `Clear` invalidates the old history window, including an
old pagination `EndReached` observation. The actor retains one coalesced
cache-reset refill demand. After existing pagination and causal gap work settle,
it uses the ordinary account-scheduled backward-page path once, independently
of browser viewport demand. A further Clear while that page runs queues one new
refill; it never creates concurrent pagination. Failure is the ordinary typed
pagination failure, not a retry loop. Explicit pagination cancellation discards
pending refill demand; actor replacement/shutdown drops it with that actor.
The replacement vector comes exclusively from the SDK's own diff stream, not a
separate stored snapshot. Thread drafts and focused navigation do not acquire
room-reset refill behavior.

Unloading old history (#2713) also ends an `EndReached` observation: the actor
publishes `PaginationStateChanged` with `Idle`, backward and no request id. It
is not a `Clear`: no refill is queued, and the rows that remain do not change.
See [the limit](overview.md#displayed-room-history-limit-2713).

```mermaid
stateDiagram-v2
    [*] --> NoRefill
    NoRefill --> RefillPending: accepted room SDK Clear
    RefillPending --> RefillPending: another Clear / coalesce
    RefillPending --> NoRefill: pagination and causal gap work idle / start one ordinary page
    RefillPending --> NoRefill: explicit cancellation or actor retirement
```


The SDK `Timeline` is the authoritative timeline source. Each timeline actor owns
one relay task and a monotonically increasing relay generation. Normal SDK
`VectorDiff` batches use the bounded data inbox and carry the generation of the
relay that observed them. The actor applies a batch only when its generation
matches the actor's current relay generation; delayed batches from a replaced
relay are discarded.

```mermaid
stateDiagram-v2
    [*] --> Subscribed: Timeline::subscribe / snapshot + stream generation N
    Subscribed --> Projecting: CanonicalDiffBatch(N) / apply canonical once
    Projecting --> Subscribed: valid display projection / ItemsUpdated(display indices)
    Projecting --> Subscribed: ambiguous or invalid projection / display Reset + fallback counter
    Subscribed --> Subscribed: Subscribe(request R) while active / replay InitialItems(cause R, retained Core projection identity)
    Subscribed --> Overflowed: data inbox Full / lossless Overflow(N) control
    Subscribed --> Overflowed: SDK diff stream ended / lossless StreamEnded(N) control
    Overflowed --> Resubscribing: actor stops relay N and advances to N+1
    Resubscribing --> Subscribed: Timeline::subscribe / ResyncRequired then InitialItems(N+1), start relay N+1
    Subscribed --> Subscribed: stale DiffBatch(<N) / discard
```

Overflow control has a dedicated lossless lane and never competes with diff
data for the already-full inbox. A relay terminates after reporting overflow;
it must not remain alive in a permanent drop mode. At recovery the actor stops
the old task, obtains the authoritative snapshot and matching new stream from
one `Timeline::subscribe()` boundary, emits `ResyncRequired` followed by
`InitialItems` for the new generation, and starts the replacement relay. The
next live diff is therefore emitted as an ordinary `ItemsUpdated`. Send-queue
broadcast lag recovery is a separate state machine and does not satisfy this
relay recovery contract.

Unexpected SDK diff-stream completion schedules the same generation-guarded
resubscription protocol with reason `SubscriptionRestarted`. The relay emits
exactly one lossless `StreamEnded(generation)` control before terminating. The
actor disables the closed data receiver immediately, then schedules one
actor-owned `RestartDue(generation, serial)` timer with bounded exponential
backoff (100 ms base, 5 s cap). Commands remain serviceable during the delay;
stale or duplicate due tokens are ignored, and actor shutdown aborts the timer.
Each immediately-ending replacement increases the delay, preventing a hot
subscribe/Resync loop. The first accepted live diff batch resets backoff to the
base delay. Queue overflow recovery remains immediate.

Room display-window transitions: interior viewport
observations preserve membership. A revision-matched observation at a historical
forward edge, or a cached backward pagination demand, moves a finite window while
retaining the visible event span. The window revision changes when represented
boundaries change, including SDK invalidation. Stale revisions are rejected before
read-boundary processing. Physical bottom is semantic live only when the window
reaches the canonical end. Cached backward completion publishes correlated Idle;
SDK pagination is used only after the retained canonical prefix is exhausted.

Canonical SDK positions and bounded display positions are distinct domains.
The timeline actor owns the only production projection transaction: it applies
the canonical batch once, advances exact pre-normalization display membership,
derives the authoritative bounded display, validates the display-relative
output in release builds, and publishes only that output. Invalid incremental
translation emits an authoritative display `Reset` and increments the
private-data-free fallback counter; normal focused and homeserver proofs require
the counter delta to remain zero.

An active-key Subscribe replay preserves the original projection request ID so
the TimelineActor can commit the exact actor/generation through the internal
Core route. It also carries the new Subscribe request as a separate causal
identity. Core requires that causal identity for command success; key equality
alone cannot settle a later Subscribe because an older same-key replay may
already be queued. WebView delivery is not an acknowledgement path.

The replacement snapshot also reconciles actor-owned auxiliary projections
before the replacement relay becomes live: media-source cache and media gallery
are replaced from the snapshot, live receipts are replaced only within the
union of old/new window event IDs, and search removes old-window IDs absent
from the new window before applying the snapshot's Upsert/Edit/Redact messages.
Window-external crawler/search and receipt state is preserved.

- The main timeline has one selected room.
- Timeline subscription signals only affect the selected room.
- The main and thread composers correlate every new-text send with one opaque,
  private-data-safe `SubmissionId`. The same ID is preserved from the frontend
  intent through Tauri, `TimelineCommand`, the timeline actor, and reducer.
  A composer accepts a submission ID at most once: duplicate commands cannot
  allocate or enqueue another transaction, and stale or duplicate terminal
  results cannot settle a newer submission.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Resolving: ComposerEnter [resolveInFlight=false]
    Resolving --> Idle: ResolverRejected / release resolve guard
    Resolving --> Submitting: ResolverSend / allocate SubmissionId; set submitInFlight
    Submitting --> Pending: SubmissionAccepted [matching SubmissionId] / clear matching draft
    Submitting --> Submitting: Timeout_or_Disconnect_or_Lag / mark Unknown; preserve ID, target, payload, draft, guard
    Submitting --> Submitting: ExplicitRetry [Unknown] / reuse same ID and captured payload
    Submitting --> Idle: SubmissionRejected [matching SubmissionId] / preserve draft; release guards
    Pending --> Idle: SendFinished [matching SubmissionId and transaction] / release guards
    Pending --> Idle: SendFailed_or_Cancelled [matching SubmissionId and transaction] / release guards
    Resolving --> Resolving: duplicate Enter / ignore
    Submitting --> Submitting: duplicate invoke / return same acceptance; do not enqueue
    Pending --> Pending: duplicate or stale completion / ignore
```

- `resolveInFlight` is acquired synchronously before invoking the asynchronous
  shortcut resolver. `submitInFlight` and the `SubmissionId` are acquired after
  a resolved send action and before the Tauri invocation. Edit actions share
  the resolve guard but do not allocate new-text submission IDs.
- Core admission uses a cross-actor one-shot permit. The manager first creates
  and owns the permit-blocked enqueue future and activates its terminal
  correlation, then delivers reducer acceptance, records/emits submission
  acceptance, and only then opens the permit. A closed or dropped permit
  prevents every SDK enqueue and terminal. Because manager-owned enqueue
  futures have no independent task scheduler, the accepted route then polls
  worker completions until that specific worker emits a one-shot signal at the
  start of payload-specific preflight. Polling one arbitrary ready worker does
  not establish this causal progress. Reply preparation may still suspend before
  the SDK queue call, so preflight start does not serialize SDK enqueue order;
  later FIFO retry policy and scheduling remain SDK-owned.
  Reducer-delivery failure records a rejected tombstone;
  replay of that ID is explicitly rejected and cannot reach the actor again.
- A draft is cleared only by the reducer transition that accepts the matching
  submission. An IPC return without matching reducer acceptance is not success.
  Explicit rejection releases both guards while preserving the draft. Accepted
  pending submissions release only after matching completion, failure, or
  cancellation. Existing transaction retry does not allocate a new submission.
  Timeout, disconnect, and lag are unknown outcomes: the frontend retains the
  ID plus the original target/payload and retries only on explicit user action
  with those exact captured values. Later accepted/terminal observation may
  settle the guard without a retry.
- Acceptance and settlement tombstones live in one Rust-owned global timeline
  submission registry, independent of the selected room or open thread. The
  accepted list is the non-evicting active set; settlement removes its ID and
  appends it to a 128-entry settled FIFO. Both are serialized in snapshots. Tauri
  confirms acceptance from this registry, so room navigation cannot hide an
  admitted submission. Frontend submission controllers are keyed by stable
  main-room or thread-room/root targets; navigation to another target creates a
  distinct controller while the original Unknown submission remains retryable
  only from its original target. Every snapshot reconciles all controllers
  against the global accepted and settled lists.
- Lock and recovery transitions retain the registry for the same authenticated
  account, and registry acceptance/settlement projection remains active while
  the visible composer is unavailable. Logout and account replacement clear
  it. Account replacement first sends a TimelineManager shutdown barrier and
  awaits its acknowledgement after child timeline actors are dropped; only
  then may reducer state reset for the new account. This prevents an old
  account action from entering the new account registry.
- The timeline actor carries the submission ID beside the client transaction
  through its send-completion tracker. Success, failure, and cancellation emit
  one `ComposerSubmissionSettled` action containing both values and the main or
  thread target. The reducer clears pending state only when ID, transaction,
  and target all match; legacy transaction-only terminal actions never clear a
  submission-owned pending ID.
- Admission replay memory is bounded. Active IDs live in a non-evicting map;
  terminal notification moves them into a 128-entry FIFO tombstone ledger.
  Reducer composer state independently retains the latest 128 accepted IDs.
  Active pending IDs are stored separately and are never evicted. Retry uses
  the existing transaction and does not enter either admission path again.
- Tauri `send_text` and `send_reply` wait for the matching accepted/rejected
  result and return a typed outcome with the same submission ID, optional
  transaction ID, and correlated snapshot. Timeout and disconnect are typed
  failures whose diagnostics contain no message body or raw Matrix identifier.
- Main-composer drafts are backed by a Rust-owned keyed draft store outside the
  transient `TimelinePaneState`. The authoritative value is a versioned
  `ComposerDocument` whose text and identity-bearing mention nodes are normalized
  together; `draft` is only its derived plain-text projection. V1/V2 persisted
  strings migrate to text-only V3 documents and never fabricate mention identity.
  `ComposerDraftChanged` writes the selected room's document through to that
  store, `SelectRoom` hydrates the active composer from it, and
  `SendTextSubmitted` clears the selected room's stored document. Each room and
  thread-root target has a monotonic `draft_revision`. It is a
  checked Rust `u128` and an opaque canonical decimal string on every wire
  boundary; JavaScript numeric conversion, wrapping, and saturation are
  forbidden. A draft
  write with a revision at or below the target's stored revision is stale and
  is ignored. Accepted plain/reply sends and scheduled sends advance the target
  to `max(stored, submitted) + 1`, clear content, and retain that revision as an
  encrypted tombstone. A prepared-upload (staged attachment) send settles the
  draft the same way — same revision successor, same accepted-send navigation —
  but keeps the content, because its payload is built from the staged items and
  their own captions and never dispatched the typed text (#1130). One exception
  seeds instead of clearing: the single attachment staged into a target that had
  none takes the renderer's captured draft document as its caption (#1194), and
  the dialog owns that caption afterwards. That caption is also the one case where
  the send consumes instead of settles: when it is still the submitted draft text
  and it is the only attachment, the acceptance clears the draft so the text is not
  left in two places (#1204); every other prepared send keeps the content. A
  captured draft write may
  still persist after its room/thread is no longer visible, but it never
  mutates another active composer. Each write and draft-accepting operation also
  captures its complete account owner (homeserver, user, and device);
  account transitions cancel pending webview timers and invalidate completions,
  while Tauri, AppActor, and AccountActor reject an owner that does not match
  the current ready session before routing or reducing it. The AccountActor
  recheck is ordered after any earlier account-switch mailbox message. Legacy payloads
  deserialize with revision zero.
  `RoomListUpdated`, logout, lock, and account switch prune or clear drafts so
  only joined-room account context remains. The draft store is not serialized to
  the frontend snapshot; React receives only the active composer for the
  selected room. `AppActor` observes draft-store changes after reducer actions
  and debounces persistence to an account-scoped encrypted local file. It loads
  the persisted store once a ready/recovery session is known and dispatches
  `ComposerDraftsLoaded`; corrupt or unavailable stores do not expose raw
  errors or plaintext to the webview. `AppActor` owns one session-keyed load
  state: `Unloaded`, `Loaded`, or `Failed`. A failed key is attempted once,
  records one coarse failure, rejects every revision-bearing composer command
  with `StoreUnavailable` before reducer, actor, SDK, or store effects, and
  cannot schedule draft persistence. Lock or account transition resets the
  state to `Unloaded`, so the next ready boundary retries the repaired store.
- `ComposerDraftSeeded { room_id, document }` (#1494) is the one draft write
  that does not come from a composer lease. It exists only inside the desktop
  command `start_advisory_direct_message` ([Sender Device
  Advisories](#sender-device-advisories)); no standalone desktop command seeds
  a draft, and `CoreCommand` `StartDirectMessage` carries no draft. After the
  direct chat's start outcome is settled (the room is already in the room
  list), the adapter submits `AppCommand::SeedComposerDraft { expected_account,
  room_id, document }` and then selects the room. Both commands travel the same
  ordered command lane and the `AppActor` reduces each in place (overview Async
  Rule 11), so the seed is reduced before the selection hydrates the composer.
  The runtime applies the exact-account owner check of the other draft
  commands. `SeedComposerDraft` holds no lease, so it is not lease-scoped. The
  reducer writes the document only when the session is Ready, the room is in
  the room list, and the room's stored draft is empty; it takes the successor
  of the stored revision (which already carries any accepted-send tombstone;
  Core chooses it, the renderer does not). When that room is the open timeline,
  it also hydrates the active composer under the `ComposerDraftsLoaded` rule
  (only an empty active composer with no pending submission). A non-empty
  draft is never replaced. The advisory dialog is modal, so the user cannot
  type into the composer while the seed is in flight. The renderer never
  decides which room is the target direct chat: it passes
  `occupied_editor_room_id`, the open timeline's room when its mounted main
  editor shows a non-empty document (persisted or not), and otherwise none.
  After resolving the direct chat, the adapter submits no seed and reports
  `kept_existing` when the resolved room equals `occupied_editor_room_id` or
  its stored draft is non-empty; otherwise it submits the seed and reports
  `seeded`.

- `AssistantDraftStaged { target, document, client_name, replace, reply_to_event_id }`
  (#1644) is the MCP `draft_message` write, the second draft write that does
  not come from a composer lease. `AppActor` reduces it only from the
  `DirectComposerDraft` envelope, after checking that the session is Ready, the
  account's draft store is `Loaded`, the target room is in the room list, the
  target's stored draft is empty (or, with `replace`, still the assistant's
  untouched draft), no composer command permit is held for that exact target,
  and the open target composer has no pending submission; any other case
  answers the caller without reducing. The reducer repeats the Ready, room, and
  draft guards, writes the document at the successor of the stored revision,
  and records `AssistantDraftMarker { client_name, revision }` for the target.
  When the target is the open main or thread composer it hydrates that
  composer under the `ComposerDraftsLoaded` rule. The marker lives only while
  the target has content: every path that removes the target's content removes
  the marker, and later renderer edits keep it.
  `replace: true` (#1905) is the one case where a non-empty target is
  written: it requires the target to hold exactly the assistant's untouched
  draft, meaning the marker names the stored revision (the state `get_draft`
  reports as `assistant`), and it is subject to the same command-permit and
  pending-send guards. The reducer takes the successor revision and replaces
  the marker with one naming this call's client, so the replacement is an
  ordinary assistant draft again; an open composer already showing the older
  revision hydrates it as a first stage does, with no navigation, focus, or
  mode change. A target whose text the user edited or whose marker the user
  dismissed is a `conflict` that writes nothing, with or without the flag.
  `AssistantDraftMarkerDismissed { target }` removes only the marker, leaves
  content and revision unchanged, and is idempotent. The marker is persisted
  with the draft entry (`assistant`, optional in payload schema 3).
- `reply_to_event_id` stages the draft as a reply (#1906). The MCP host reads
  that event through the same direct read `send_message` uses before it stages
  anything, so Core decides existence, room membership, and the target rules;
  `DirectMessageView::draft_reply_target_failure` refuses a deleted event and,
  for a thread composer, an event of another thread. A refusal changes no
  draft. On success the reducer stores the relation beside the text
  (`room_reply_targets` / `thread_reply_targets`), it is persisted with the
  draft entry (`reply_to_event_id`, optional in payload schema 3), and
  `composer_for_room` / `composer_for_thread` derive the composer mode from it,
  so opening that composer later starts in `Reply`. A `replace` sets the
  relation from its own `reply_to_event_id`, so a replacement without one
  drops the reply the replaced text had.

```mermaid
stateDiagram-v2
    [*] --> Empty
    Empty --> Editing: ComposerDraftChanged [revision > stored] / store target draft + revision
    Editing --> Editing: ComposerDraftChanged [revision > stored] / replace target draft
    Editing --> Empty: ComposerDraftChanged [empty and revision > stored] / retain revision
    Editing --> Empty: AcceptedSend [stored revision <= submitted revision] / advance revision tombstone
    Editing --> Editing: AcceptedSend [stored revision > submitted revision] / preserve newer draft + roll revision forward
    Editing --> Empty: RoomListUpdated [room pruned] / retain joined rooms
    Editing --> Empty: LogoutRequested/SessionCleared
    Empty --> Editing: ComposerDraftsLoaded [active composer empty and persisted draft exists]
    Empty --> Editing: ComposerDraftSeeded [room known, stored draft empty] / store document + successor revision
    Empty --> AssistantDrafted: AssistantDraftStaged [room known, stored draft empty, no command permit] / store document + successor revision + marker + reply target
    AssistantDrafted --> AssistantDrafted: AssistantDraftStaged [replace, marker names stored revision, no command permit] / store document + successor revision + new marker + given reply target
    AssistantDrafted --> AssistantDrafted: ComposerDraftChanged [non-empty and revision > stored] / replace draft, keep marker and reply target
    AssistantDrafted --> Editing: AssistantDraftMarkerDismissed / drop marker
    AssistantDrafted --> Empty: ComposerDraftChanged [empty] or AcceptedSend / drop content, marker, and reply target
    AssistantDrafted --> AssistantDrafted: ComposerReplyCancelled / drop reply target, keep content
```

Content, ActiveEmpty, and LeasedEmpty are protected. LeasedEmpty becomes a
QuiescentTombstone only after the final touching activation/command lease
settles while the target is inactive. QuiescentTombstone is the only state that
quota collection may remove. A retired renderer generation cannot reacquire or
deliver a command; a fresh generation rehydrates Rust state before admission.
Issue #755 Phase D leaves this state machine unchanged while removing the Tauri
identity mirror: canonical nonzero decimal wire tokens are parsed into opaque
Core identities, then the live Core registry revalidates generation, lease,
Ready account, exact active target, scope, and permit kind. Parsing alone never
moves state or grants authority.

```mermaid
stateDiagram-v2
    [*] --> Absent
    Absent --> ActiveEmpty: acquire + hydrate
    ActiveEmpty --> Content: accepted newer draft
    Content --> LeasedEmpty: accepted current operation clears
    ActiveEmpty --> LeasedEmpty: operation remains unsettled
    LeasedEmpty --> QuiescentTombstone: inactive + final touching lease
    QuiescentTombstone --> ActiveEmpty: fresh acquire + hydrate
    QuiescentTombstone --> Absent: oldest eligible beyond quota
```

Main retains 128 and thread retains 256 quiescent tombstones in lifecycle LRU
order; protected excess is outside those eligible-quiescent quotas.
Activation and command leases are touch protections: they temporarily remove
an empty target from the LRU, and retirement enqueues it newest. Store-pending
persistence holds are non-touching collector guards: they preserve an existing
LRU position and persisted quiescent order, block that target as a victim, and
may coexist with a remembered QuiescentTombstone without refreshing its age;
they do not alone classify it as a persisted protected-empty target. A transition
from touch protection to store-pending enqueues the empty target newest exactly
once. Collector scans skip store-pending entries in place and evict the oldest
eligible target; releasing the hold does not refresh age. Same-key persistence
replacement subtracts only the superseded pending save's holds for projection,
acquires replacement holds before swap, and retains the old pending save on
admission failure. Rust advances
`last_accepted_clear_revision` only for an accepted clear of current content,
and React uses that projection in the active IME key. Diagnostics contain
counts and coarse outcomes only, never content, identifiers, revisions, lease
tokens, paths, or raw errors.
- Scheduled send is Rust-owned state, not a React timer. The full queue lives in
  an `AppState.scheduled_sends` backing store that is excluded from the full
  webview snapshot because it can contain future message bodies for non-visible
  rooms. `TimelinePaneState.scheduled_sends` is the selected-room projection
  only, and `TimelinePaneState.scheduled_send_capability` advertises whether
  server delayed events or the local fallback is active.
- The capability follows the latest schedule operation, not the whole queue: an
  encrypted-room schedule falls back to a local item and lowers the capability
  while an unencrypted-room schedule raises it again, so one list can hold both
  paths. Delivery is therefore labelled per entry from `ScheduledSendItem.handle`
  (#1993), never from the capability: a local reservation must not be presented
  as server-held, or the reverse. The panel heading names a mixed list, and the
  local-fallback notice follows the entries rather than the capability.
- #1160 amends that boundary with exactly one explicit exception: the scheduled-
  sends panel projection `AppState.scheduled_sends_list` (transport slice
  `StateDeltaChangedSlices.scheduled_sends_list`, Tauri
  `ui.scheduled_sends_list`). It deliberately carries the same future message
  bodies, including for rooms the webview is not showing. It is admitted only in
  a `Ready` session, and it is derived synchronously in the reducer from the
  backing store for the Home account or for the Space captured when the panel
  opened (the sidebar's `space_rooms ∪ global_dms` membership, immediate children
  only). A narrow post-reducer invariant closes it whenever the session is no
  longer `Ready` — which covers `sync_failed_auth` and unsupported sliding-sync
  revalidation — or when the captured Space no longer exists or is no longer the
  active scope, before membership is derived. Room selection/clearing, Home/Space
  selection, a successful directory join, and an automatic room clear — including
  the active room losing its last child edge in the captured Space with no
  replacement room — close it explicitly. The renderer keeps no copy and the
  backing queue itself is still never serialized.
- Each scheduled item carries its room plus an optional thread root. It also
  retains the typed `ComposerDocument` behind its display `body`; older items
  without one fall back to plain `body`. Both the local fallback and MSC4140
  delayed-event paths build content with the same composer-document builder as
  an immediate send, so mentions and formatting survive scheduling, restart and
  reschedule. A room item clears only the captured room draft; a thread item
  clears only the captured `(room_id, root_event_id)` draft and open thread
  composer. Both paths add `m.thread` relation content when that root is
  present, including after reschedule/restart.
- `ScheduledSendCreated` inserts a queued item and advances the matching
  composer's causal revision through the Rust draft store.
  `ScheduledSendRescheduled` updates the typed document and its message body,
  due timestamp, and handle.
  `ScheduledSendCancelled` carries the server `delay_id` it cancelled (or no
  delay id for a local item) and removes the item only when that handle is still
  the item's current handle; a cancellation result for a handle a reschedule has
  since replaced is ignored, as is a local cancellation for a server handle.
  `ScheduledSendDispatched` removes the item. Room pruning, logout, lock, and
  account switch clear or retain the backing store by joined-room account
  context.
- Acceptance is not durability (#1159). A failed local store write dispatches
  `ScheduledSendPersistenceFailed`, which publishes exactly one coarse,
  identifier-free `scheduled_send_persistence_failed` error and never appends a
  second copy for a repeated failure; a later successful write dispatches
  `ScheduledSendPersisted`, which clears that code only and emits nothing when
  there was nothing to clear. Both actions require a `Ready` session and never
  change the queue. The composer renders the notice from `ui.errors` alongside
  the main and thread composers' other notices. The notice belongs to the
  session that produced it: every path that retires or replaces that `Ready`
  session withdraws it (`clear_session_views`, logout, sync failure, and
  sliding-sync capability retirement).
- `AppActor` owns the local fallback timer. When an item is due, it dispatches
  only `ScheduledSendHandle::Local` items through the account actor with the
  captured room/thread target and deterministic transaction id. Server
  `ScheduledSendHandle::Server` items are never fired by the local timer.
- #2541: the projection carries `ScheduledSendItem.is_dispatching` so the
  desktop scheduled-send list can disable Edit/Cancel while a `Local` dispatch
  is in flight and say it is sending. The flag is transient: the scheduled-send
  store strips it on load, so a restart never restores an item as permanently
  in flight. A refused cancel or reschedule (this fence or the server-handle
  fence in #2534) arrives as
  `TimelineOperationFailed { InvalidSendState }` for that command's request;
  the desktop surfaces it as a localized notice instead of leaving the click
  inert, without mislabeling unrelated `InvalidSendState` failures.
- #2535: `ScheduledSendDispatchStarted` marks the local item dispatching before
  the captured document leaves `AppActor`, and only that dispatch's own settle
  action clears the flag. While it is set, `AppCommand::CancelScheduledSend` and
  `AppCommand::RescheduleScheduledSend` are refused with `InvalidSendState` for
  their own request and change nothing: the row still belongs to the send in
  flight, so a cancel would report a removal that the started send contradicts,
  and a replacement could lose or be retimed by the stale completion under the
  shared `scheduled_id`. A `Server` item in flight is a delivery check instead
  and keeps its own fence on the current `delay_id`.
- #1973 / #2337: the homeserver fires a `Server` item, so Core only confirms
  delivery. A grace period after its due time, `AppActor` reduces
  `ScheduledSendServerCheckStarted` and asks `AccountActor`, which reads the
  user's MSC4140 delayed-event listing and falls back to the per-delay lookup
  (`GET /delayed_events/{delay_id}`) when the entry is absent or the bulk
  listing fails. An item retires as `ScheduledSendServerDelivered` only with
  timeline-confirmed delivery: either the bulk listing or per-delay lookup
  reports it finalised as sent without an error and its `event_id` is visible
  in the room/thread timeline, or the entry is absent from both endpoints and
  the room/thread timeline shows a self-authored delivered event tagged with
  the item's `unsigned.org.matrix.msc4140.delay_id`. An error-free finalised
  cancellation retires as `ScheduledSendServerCancelledElsewhere`. While the
  event is still scheduled, finalised with an error, not yet visible in the
  timeline, or neither endpoint can be read, `ScheduledSendServerCheckDeferred`
  moves its due time to the next check. All server-check and server-cancel
  actions carry the `delay_id` they concern and do nothing once a reschedule has
  replaced that handle. No message is sent by this check. The check's HTTP and
  timeline lookups run in an `AccountActor`-owned task bounded by one total
  timeout (and each timeline query by a send-plus-response timeout); its outcome
  returns to the actor and is fenced by the originating session, so the account
  loop stays free for unrelated messages and a timed-out check defers (#2491).
- `AccountActor` owns MSC4140 side effects because it owns the SDK session.
  It detects `org.matrix.msc4140` through the SDK `/versions` unstable feature
  set, creates delayed message events through Ruma's
  `delayed_message_event::unstable` request, and cancel/reschedule operations
  update the server handle before reducer state changes. Cancel and reschedule
  messages carry the originating session key and fail with `SessionRequired`
  without issuing HTTP when it no longer matches the active session (#2487). If
  capability detection or server create fails, the command falls back to a
  Local handle without exposing raw SDK errors or private content.
- Server MSC4140 delayed-event support is represented by the capability and
  handle boundary; GUI code must not call raw Matrix delayed-event APIs or run
  its own schedule timer.
- Headless core QA covers both paths with the `scheduled_send` scenario: the
  MSC4140 path on Tuwunel, which advertises delayed events, and the local
  fallback on the Synapse fixture. Its tokens are private-data-free:
  `scheduled_capability=matches_server` (Core projected the path `/versions`
  advertises), `scheduled_create=ok`, `scheduled_reschedule=ok`,
  `scheduled_cancel=ok`, and `scheduled_fire=ok`.

```mermaid
stateDiagram-v2
    [*] --> Empty
    Empty --> Queued: ScheduledSendCreated [Ready, joined room] / clear room draft
    Queued --> Queued: ScheduledSendCreated [same or other joined room]
    Queued --> Queued: ScheduledSendRescheduled [known id]
    Queued --> Queued: ScheduledSendCapabilityChanged
    Queued --> Queued: ScheduledSendCancelled [known id, stale handle] / ignore
    Queued --> Empty: ScheduledSendCancelled [known id, matching handle]
    Queued --> Empty: ScheduledSendDispatched [known Local handle]
    Queued --> Queued: ScheduledSendServerCheckStarted/Deferred [same Server handle]
    Queued --> Empty: ScheduledSendServerDelivered [same Server handle]
    Queued --> Empty: ScheduledSendServerCancelledElsewhere [same Server handle]
    Queued --> Empty: RoomListUpdated [room pruned] / retain joined rooms
    Queued --> Empty: LogoutRequested/SessionCleared
    Empty --> Empty: ScheduledSendPersistenceFailed [Ready] / publish local-save failure
    Queued --> Queued: ScheduledSendPersistenceFailed [Ready] / publish local-save failure
    Empty --> Empty: ScheduledSendPersisted [Ready] / clear local-save failure
    Queued --> Queued: ScheduledSendPersisted [Ready] / clear local-save failure
```

- **Issue #450 guards**: `ScheduleSend` and `RescheduleScheduledSend` validate
  slash semantics before any acceptance path clears or mutates the draft/item.
  A recognized-but-unavailable command (`/join`, `/invite`) is rejected
  terminally: nothing is scheduled, an existing item is preserved untouched, and
  a keyed `ComposerSlashCommandRejected` CoreEvent (composer target +
  `request_id`) is emitted so the GUI shows the localized notice on the owning
  composer — the main pane for scheduled-item edits (thread items included),
  the exact thread composer for initial thread scheduling. Unknown leading-slash
  text is ordinary content and schedules normally (#450). These checks come
  after the #2535 in-flight fence: a reservation that is already being sent is
  refused with `InvalidSendState` before any replacement body is validated, so
  the answer is about the send, not about the edit.

- The thread pane is either closed, opening a root event, or open with a focused
  thread timeline. Every opening/open pane retains a Rust-owned
  `ThreadOpenIntent`: `ExistingThread`, `NewThreadDraft`, or `PinnedReply { event_id }`.
- #1853: the renderer's own thread open and an MCP thread reply in the room on
  screen are the two openers, and both reduce the same `AppAction::OpenThread`.
  A direct thread reply is routed back through `AppActor`, which holds the
  caller's answer until the send settles and opens the pane only when the
  thread's resolved root belongs to the room `state.timeline.room_id` shows, in
  the session the request was made in, and only while this account's tab is the
  one the app displays (`AccountWorkScheduler::is_selected_account`, the
  scheduler's existing selection). It opens as `ExistingThread`, retries a
  `Failed` pane instead of treating it as open, and stamps the reply outcome
  with `thread_pane` (`opened`, or `not_opened_other_room` /
  `not_opened_background_account` / `not_opened_session_changed`), so the caller
  never has to infer the pane. A reply to another room, a background account
  tab, a changed session, or a failed root read answers without opening anything
  and without moving the account, the Space or the room. No new state,
  transition, or reducer action is introduced.
- The Threads panel is a separate Rust-owned `ThreadsListState`. Its
  `ThreadsListScope` is `Room`, `Home`, or `Space`; `Home` and `Space` resolve
  their participating room IDs from Rust-owned room/space projections before
  opening one bounded SDK `ThreadListService` per room. The actor merges rows,
  deduplicates by `(room_id, root_event_id)`, and preserves each row's owning
  `room_id` for navigation. React may render and paginate the projection but
  must not aggregate visible room or timeline data locally.
- The open-thread entry point chooses `ExistingThread` for a room timeline row
  whose Rust-projected `thread_summary.reply_count` is positive and for every
  Threads-list entry. A room-timeline “Reply in thread” action whose root has no
  known reply summary chooses `NewThreadDraft`. React carries that typed intent;
  it does not revise it from timeline emptiness.
- Thread subscription success or failure must match the current opening room and
  root event; stale thread signals are ignored.
- Opening a thread is not complete when `ThreadPaneState` changes to `Opening`.
  The production runtime must also subscribe the corresponding
  `TimelineKind::Thread { room_id, root_event_id }`. For `ExistingThread` and
  `PinnedReply`, an empty first SDK snapshot triggers one bounded scheduler-owned
  backward hydration request before any InitialItems or success action is published.
  The public Thread event-cache paginator targets 100 raw events across
  cached chunks, so an edit/reaction-only chunk does not stop hydration. The
  reducer copies its accepted `ThreadOpenIntent` into the AppEffect; runtime and
  manager carry a typed Core policy instead of rereading mutable state. Only successful pagination plus either authoritative end-reached or visible
  content observed on the pre-pagination SDK subscription, and actual thread
  timeline subscription success, may drive `ThreadSubscribed` and move the pane
  to `Open`. Pagination and visible-content readiness share one 10-second
  deadline; a non-end result waits for visible content on that same stream; an immediate empty snapshot is not failure. This is
  content readiness, not an exact page-publication barrier. Remaining updates
  continue through the actor subscription. Stream closure, deadline expiry,
  pagination error, or subscription failure publishes
  no InitialItems and drives `ThreadSubscriptionFailed { failure_kind }`, which
  moves the pane to `Failed { room_id, root_event_id, intent, failure_kind }`
  (never a silent close), clears pane-level thread attention, clears staged
  thread uploads (the thread composer draft is kept for Retry), and records a
  private-data-free recoverable error. A server that withholds the root or its
  relations answers HTTP 403/404 (Synapse: 404 `M_UNKNOWN` "Unknown parent
  event"); the status or `M_FORBIDDEN`/`M_NOT_FOUND` errcode maps to
  `Forbidden`/`NotFound`, a transport failure to `Network`, and expiry of the
  shared deadline to `Timeout`; a successful pagination whose projection never
  shows content stays `Sdk`. `Failed` is terminal until a user transition:
  Retry dispatches the same `OpenThread` with the stored intent, and Close
  returns to `Closed`; late `ThreadSubscribed`, `ThreadSubscriptionFailed`, or
  activity for that root are ignored. A failed hydration retains no thread
  actor, so leaving `Failed` (close, room change, replacement) has nothing to
  unsubscribe.
  `NewThreadDraft` skips this page.
- Renderer timeline recovery (the Tauri `ensure_timeline_subscribed` fallback)
  never builds a thread actor. For a Thread key it only replays an actor Core
  already retains; an absent Thread key yields a `NotSubscribed` operation
  failure for that request and no reducer action, so a failed open cannot leave
  an unhydrated actor behind that a later replay would report as success (#1473).
- Thread pane identity and open/closed state are Rust-owned `AppState`. Visible
  thread items are not stored in `AppState`; they flow as `TimelineEvent`
  batches/diffs keyed by the thread `TimelineKey`. Legacy top-level frontend
  placeholders such as `snapshot.thread` are not authoritative in production.
- A new-thread draft still subscribes its thread timeline so live remote
  activity and send routing work. It enters `Open { is_subscribed: false }`
  immediately with its Rust-owned composer, so editing and send acceptance do
  not wait for subscription; matching subscription success flips
  `is_subscribed` to true in the same pane. Its automatic backward-history
  eligibility is false.
  Initial-empty, pagination-terminal, replay, reset, layout, and gap-repair
  settlement signals cannot bypass that semantic guard. A matching accepted
  local thread submission or matching event-backed thread activity promotes
  the pane monotonically to `ExistingThread`; wrong-room/root and stale activity
  are ignored.
- Existing threads retain ordinary automatic backfill eligibility after their
  settled initial projection. Underfilled non-empty windows may use the
  centralized viewport backfill policy subject to its normal in-flight/transition
  fences. Automatic loading cannot be disabled (#1573). The pre-subscription empty-snapshot
  page and later viewport policy are generation-fenced and cannot overlap; no
  frontend empty-thread effect may issue another request.
- The open thread pane owns its own Rust `ComposerState`. The thread composer
  sends by routing `TimelineCommand::SendReply` to
  `TimelineKind::Thread { room_id, root_event_id }`, with
  `in_reply_to_event_id == root_event_id`. Focused timelines do not own
  composer state. Thread drafts use the same Rust-owned draft store keyed by
  `(room_id, root_event_id)`: `ThreadComposerDraftChanged` writes through,
  `ThreadSubscribed` hydrates the open thread composer, and
  `ThreadReplySubmitted` clears the matching stored thread draft.
- The thread composer renders the shared full composer surface with thread key
  resolution, mention/emoji handling, target-scoped upload staging, and
  scheduled-send target capture. Presentation context is explicit: a thread
  timeline suppresses only the conversation-start marker and root reply-summary
  chip; the room timeline retains that chip and formats its Rust-projected
  latest-reply timestamp.

Thread-summary presentation has one session-scoped Core owner. Its private
revision lifecycle is independent from pane-level unread attention:

```mermaid
stateDiagram-v2
    [*] --> SummaryUnknown
    SummaryUnknown --> SummaryPending: canonical SDK summary or live reply observed
    SummaryPending --> SummaryPending: newer activity / activity_revision++ + summary_revision++
    SummaryPending --> SummaryReady: exact event-cache aggregate completion
    SummaryReady --> SummaryPending: live reply/edit/redaction/rehydration / summary_revision++
    SummaryPending --> StaleSummaryDiscarded: older actor/activity/summary completion
    StaleSummaryDiscarded --> SummaryPending: newest desired refresh retained
    SummaryReady --> SummaryReady: duplicate/replay / no-op
    SummaryReady --> SummaryRemoved: authoritative count zero / clear latest fields
    SummaryRemoved --> SummaryPending: later eligible activity
    SummaryPending --> [*]: Room actor/session retirement
    SummaryReady --> [*]: Room actor/session retirement
    SummaryRemoved --> [*]: Room actor/session retirement
```

- The key is account/session + room + root. The SDK event cache remains Matrix
  history authority; Core retains only the bounded presentation record already
  used for off-window root hydration.
- A canonical root and an off-window hydrated root consume the same accepted
  aggregate. A canonical SDK `Set` is overlaid with the current accepted
  aggregate before publication, so an older bundled summary cannot regress it.
- A live Thread actor observation wakes the exact current Room actor through an
  actor-owned bounded latest-wins watch, not an awaited manager-to-actor mailbox
  send. The manager therefore keeps draining while the Room actor schedules
  aggregate work, avoiding a bounded-mailbox cycle. Exact actor, activity, and
  summary revisions fence replacement, unsubscribe, replay, and delayed
  completion. A missing Room actor means no visible room-root surface; normal
  initial subscription rehydrates from the SDK cache.
- Renderable observations use the existing stable matching-thread eligibility;
  transaction echoes and other roots are excluded. Redacted rows and pre/post
  removals carry an explicit invalidation observation that retires the live
  activity floor before the SDK aggregate is compared.
- Same-identity edits may repair preview/label without changing count. Latest
  redaction therefore selects the prior renderable reply or clears latest
  details at count zero instead of freezing the invalidated live event.
  Duplicate/replayed inputs are idempotent.
- React receives the resulting `ThreadSummaryDto` as render data. It does not
  infer latest activity, count, edit, redaction, or fallback fields from visible
  rows.

Thread-root projection lifetime and display placement use the same service/actor
owner:

```mermaid
stateDiagram-v2
    [*] --> Pending: accepted off-window activity / bounded admission
    [*] --> Ready: canonical root snapshot
    Pending --> Ready: root hydration succeeds
    Pending --> Failed: root hydration fails
    Failed --> Pending: newer accepted activity [transient failure] / rehydrate
    Ready --> Dormant: root/reply absent from bounded display window
    Failed --> Dormant: root/reply absent from bounded display window
    Dormant --> Ready: bounded display includes accepted root/activity again
    Ready --> Ready: SDK batch/replay/repair/setting change / Rust display diff
    Dormant --> Dormant: temporary empty/reset/reorder / no clear
    Pending --> Cleared: authoritative aggregate zero or Room unsubscribe
    Ready --> Cleared: authoritative aggregate zero/redaction or Room unsubscribe
    Failed --> Cleared: authoritative aggregate zero or Room unsubscribe
    Dormant --> Cleared: authoritative aggregate zero/redaction or Room unsubscribe
    Cleared --> [*]
    Pending --> [*]: session teardown
    Ready --> [*]: session teardown
    Failed --> [*]: session teardown
    Dormant --> [*]: session teardown
```

- `ThreadRootProjectionService` is the only lifecycle authority. A failed
  disappearance lookup retains the last accepted record; bounded-window absence
  changes visibility only. The service admits at most 120 roots per active Room
  owner and rejects over-cap admission without evicting accepted roots.
- Root hydration failures are classified by Matrix error code. `NotFound` and
  `Forbidden` mean the server withholds the root from this account (for
  example a root sent before joining under joined-only history visibility);
  they are terminal for the record. Every other failure is transient: the record stays `Failed`
  without a retry loop, and the next newer accepted activity for the root
  returns it to `Pending` and rehydrates once.
- A retained root body stays renderable during aggregate refresh and after an
  aggregate failure. Operation status remains on the service record while the room continues
  to display the replies the account can read.
- A hydrated root is the root's current content, not its first revision:
  hydration folds the newest valid `m.replace` from the cached relation events
  into the root's content, using the same selection `get_message` uses, keeps
  the root's own relations, and sets `is_edited` (#2205). An edit that never
  reached this device is not in the cache; that is a known limitation, not a
  projection rule, so the row must not be given a second, frontend-side edit
  layer.
- Rust State mirrors only explicit Observed/Ready/Failed/Cleared/RoomCleared
  actions. It does not keep an active-window set, roll activity backward, or
  reject a terminal because the current window omitted a reply.
- The Room actor projects each visible event at its canonical SDK slot. A
  reply carries its own content, timestamp and activity identity, and its thread
  relation identifies the root for opening the Thread pane. A thread summary
  updates an in-window root in place. Replies remain visible when the root is
  outside the window, pending or unavailable. Hydration never inserts a
  replacement row at the reply's position. InitialItems and subsequent display
  diffs follow the same rule.

- Room unsubscribe explicitly clears service, reducer mirror and emitted display
  storage before actor retirement; session teardown drops the complete manager
  owner and all retained workers.

- Pane-level thread attention is Rust-owned `AppState.thread_attention`. It is
  initialized when a thread is opened, receives counts only for the currently
  open room/root event pair, and is cleared when the thread closes or navigation
  selects another room. React may render the DTO but must not scan timeline rows
  or thread chips to invent pane-level notification counts.
- Thread summaries describe aggregate presentation state, not complete per-thread
  unread state. Capability advertisement (a server advertising the thread
  subscription extension) and a room-badge change do not prove that a thread
  event reached the client: a homeserver may already include thread replies in
  its own room counts. A per-thread unread contribution may therefore be added to
  room totals only with a proven non-overlapping decomposition, and the evidence
  for delivery must name the boundary (advertisement, subscription outcome, event
  arrival, cache counters) rather than infer it from a badge.
- That decomposition is now proven at the SDK event-cache boundary, so
  per-thread unread contributes to room badges. The room event cache's
  `RoomReadReceiptEventFilter` excludes thread replies (and edits/reactions that
  target a reply) and matches only `Unthreaded`/`Main` receipts, while the
  per-thread cache's `ThreadReadReceiptEventFilter` counts exactly one thread's
  replies, excluding its root (which belongs to the main timeline). Receipt
  coverage is separate from event ownership: each scope uses the newest own
  public or private receipt covering it. A root-specific receipt covers only
  that thread; an unthreaded receipt covers earlier events across all threads
  and the main timeline, including when its target is a thread reply. Coverage
  follows proven event-cache ordering, never event timestamps; an unknown
  target remains unresolved rather than clearing unrelated events. Incoming
  receipts and receipts restored from storage obey the same rule, including
  after pagination. The two counted scopes are therefore complete and disjoint,
  so summing them double counts nothing:
  `unread_count + thread_unread_count`. The per-root values are mirrors of the
  SDK's own counters, so a mirror that has not been refreshed yet can only
  undercount a thread; it can never invent or duplicate a reply.
- Badge counts and navigation counts are separate fields, never one overloaded
  number. `RoomSummary.unread_count` stays the main-only value: read markers,
  "Read up to here", the first-unread position and event navigation keep
  excluding thread replies. `RoomSummary.thread_unread_count` and
  `RoomSummary.thread_highlight_count` carry the per-room sums of the per-root
  SDK thread-cache counters for the rooms the reducer currently holds; a thread
  count never enters `unread_count`.
- `koushi_state::room_activity_unread_count` is the single Rust-owned numeric
  conversation badge helper for room rows, Home, Space, section, account tab and
  native badge: `unread_count + thread_unread_count`. Both terms are SDK-local
  observed unread counters. Server `notification_count`, highlight counts and
  manual unread markers retain their separate attention purposes but never add
  an unlocatable number to a conversation badge. An unmuted room row shows the
  same numeric value as its contribution to the containing Space and section.
  Muted and low-priority rooms retain their own local numbers but do not
  contribute to those aggregates. Invitations have a separate badge.
- The room's Threads button displays `thread_unread_count`; each projected
  Threads list row displays its own root's unread count. An observed unread
  root outside the current page receives a selectable temporary row identified
  by its root event ID; loading its metadata replaces that row. Temporary rows
  remain openable if metadata loading fails. Every displayed room thread total
  is therefore the sum of rows users can open. Forced SDK refreshes include
  tracked unread roots outside the room's current timeline window, so reading
  an older thread can clear its room and native badges.
- The reducer derives both thread fields from the per-root SDK thread-cache
  values its room timeline actors observed (`ThreadUnreadObserved`). The room
  actor publishes only changed attention, or the first observation for a root
  in its lifetime. Room leave and session reset retire the actor, so the next
  actor can replay the first observation even if the SDK value is unchanged.
  The values
  are session-scoped mirrors and are never persisted or computed in React. They
  survive a room-list snapshot (which does not carry them) and are cleared with
  the session. `RoomAttentionProjection.has_unread_content` and
  `has_unread_mention` include them, so a thread-only unread room renders its dot
  or mention affordance instead of looking read. A successful main-timeline read
  clears only `unread_count`, `notification_count` and `highlight_count` by
  that main-view completion transition; it never moves a root-specific
  receipt or blindly clears the thread fields. An unthreaded receipt written
  by that operation separately advances any covered thread counters through
  the SDK, without marking later unseen replies as read.

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> OpeningExisting: OpenThread(ExistingThread) [Ready, active room]
    Closed --> OpenDraft: OpenThread(NewThreadDraft) [Ready, active room] / subscribe asynchronously
    OpeningExisting --> OpenExisting: ThreadSubscribed [matching room/root]
    OpenDraft --> OpenDraft: ThreadSubscribed [matching room/root] / is_subscribed=true
    OpenDraft --> OpenExisting: ThreadSubmissionAccepted or ThreadActivityObserved [matching room/root]
    OpeningExisting --> Failed: ThreadSubscriptionFailed [matching room/root]
    OpenDraft --> Failed: ThreadSubscriptionFailed [matching room/root, not subscribed]
    Failed --> OpeningExisting: OpenThread retry (ExistingThread/PinnedReply)
    Failed --> OpenDraft: OpenThread retry (NewThreadDraft)
    Failed --> Closed: CloseThread/SelectRoom/session clear
    OpeningExisting --> Closed: CloseThread/SelectRoom/session clear
    OpenExisting --> Closed: CloseThread/SelectRoom/session clear
    OpenDraft --> Closed: CloseThread/SelectRoom/session clear
```

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Tracking: OpenThread [Ready, active room]
    Tracking --> Tracking: ThreadAttentionUpdated [matching room/root]
    Tracking --> Closed: CloseThread
    Tracking --> Closed: SelectRoom
    Tracking --> Closed: LogoutRequested/SessionCleared
```

- `ThreadAttentionUpdated` is accepted only for a Ready session and only when
  its `room_id` and `root_event_id` match the currently tracked open thread.
  Stale, wrong-room, wrong-root, or post-logout updates are ignored.
- The tracking state carries `notification_count`, `highlight_count`, and
  `live_event_marker_count`. Equal updates produce no UI event; changed counts
  emit `ThreadChanged` so the pane can re-render from the Rust snapshot.
- GUI thread indicators, including the Threads nav badge/markers, render those
  three fields directly from `AppState.thread_attention`. They must not be
  derived from room-list unread totals, timeline row `thread_summary` chips, or
  visible thread rows.
- The producer is an actor-owned semantic tracker seeded from the SDK
  timeline's latest own threaded receipt. Hydration, backfill, replay, reset,
  and reconnect/resubscription observations normally extend its stable event-ID
  frontier without incrementing attention. A recovery/reset snapshot may add a
  first-seen event only when its canonical position after the visible
  authoritative receipt proves it unread. Live reconciliation counts only event-backed,
  renderable `m.thread` replies whose relation matches the tracked root and
  whose sender is not the current user. The root, transaction local echoes,
  later own remote echoes, other roots, and duplicate stable event IDs never
  count. A live encrypted reply that is not renderable yet remains eligible for
  its later decrypted `Set`, including across unrelated batches; only event IDs
  explicitly carried by a batch consume that batch's provenance. Backfill/replay
  IDs are absorbed immediately.
- `PushBack`, insertion position, and other vector-diff shapes are transport
  facts, not evidence that a reply is new. The relay attaches the SDK event
  origin to each stable event before actor scheduling, so lifecycle provenance
  cannot race pagination completion or other ambient actor state. Sync origin
  is live; pagination is backfill; cache, reset, append, and unknown origin are
  conservative replay. When the receipt is visible in the
  canonical thread window, it is the unread baseline; when it is outside the
  retained window, the explicit lifecycle frontier is the conservative
  fallback. A successful threaded read receipt, including an observed receipt
  advance from another device, acknowledges counted events through that event
  when its canonical position is known and reliably emits the next
  `ThreadAttentionUpdated` projection. An out-of-window receipt advances the
  fallback baseline but conservatively retains counts whose ordering cannot be
  proven yet; later reconciliation prunes those counts once the receipt and
  counted event positions become visible together.
- After a successful local threaded receipt send, the actor re-queries the SDK's
  latest own receipt before acknowledging the tracker. It selects the newest
  canonically provable position among the queried, current, and requested IDs,
  so a stale SDK cache cannot delay the successful acknowledgement and the
  requested viewport ID cannot regress a newer multi-device boundary.
- `TimelineItem.thread_summary.reply_count` remains the total reply projection.
  It is never copied into or reconstructed as pane-level new/unread attention.

## Main Timeline Anchor (Jump To Date)

Jump-to-date (issue #161) navigates the MAIN room timeline to the event nearest a
selected date, at arbitrary depth, and must never open the right panel.
`NavigationState.main_timeline_anchor: Option<MainTimelineAnchor { event_id }>` is
the Rust-owned mode: `None` = the main pane renders the live room timeline;
`Some` = the main pane renders the event-focused timeline (reusing the
focused-context `TimelineFocus::Event` subscription lifecycle) anchored at that
event. It is only ever set for the active, known room.

```mermaid
stateDiagram-v2
    [*] --> Live
    Live --> Projecting: OpenAnchoredTimeline [Ready, active known room]
    Projecting --> Projecting: actor replacement / EnsureSubscribed replay
    Projecting --> Anchored: FocusedProjectionCommitted [same request/key/actor/timeline generation, target present]
    Projecting --> Live: FocusedProjectionCommitted [exact projection, target absent]
    Projecting --> Live: CloseFocusedContext / replacement / room change
    Projecting --> Live: accepted main-composer send [active room] / Core cancels owner
    Anchored --> Projecting: OpenAnchoredTimeline [other event, active room]
    Anchored --> Live: CloseFocusedContext (live-edge return)
    Anchored --> Live: accepted main-composer send [active room]
    Anchored --> Live: SelectRoom / room change
    Anchored --> Live: LogoutRequested/SessionCleared
```

- Activity Recent/Unread, search results, and both timestamp-jump paths use one
  Focused navigation contract. Core retains the pending navigation owner while
  the actor commits `InitialItems`; TimelineActor sends the exact
  `FocusedProjectionCommitted` fact through the reliable manager/account/AppActor
  route. AppActor acquires the active actor-generation lease and dispatches
  `EnterAnchoredTimeline` only for the matching request/key/actor/timeline
  generation and target-presence result. WebView application and DOM paint are
  not part of this transition. These paths do not open the right panel unless
  the target is a reply inside a thread (#1854, next bullet).
- #1854: a `NavigateToEvent` target that is a reply inside a thread opens that
  reply in the thread pane as `ThreadOpenIntent::PinnedReply` instead of
  anchoring the main pane. The event lookup that already reads the target
  reports its thread root from the event's own `m.thread` relation, so Core
  routes to `OpenThread` with no extra round trip; the main pane stays on the
  live room timeline, and the navigation settles `Committed` by clearing the
  owner (`EventNavigationCleared`). Every `NavigateToEvent` source gets this one
  decision in Core; the renderer reveals the thread pane from that Rust state and
  never decides from search-result content whether a hit is threaded. A threaded
  target is never presented as a main-pane Focused projection: the SDK switches
  an event-focused cache into thread mode, so such a projection holds only the
  thread's events and reports the thread's last reply as its live tail, which is
  neither the room nor a stable anchor. This is the existing `Opening --> Idle`
  (room/thread/date-jump/...) transition; no new state, transition, or reducer
  action is introduced, a rejected or failed thread open is an explicit failure
  rather than a silent live fallback, and a target without a thread root keeps the
  Focused contract above. That sentence was already untrue for Activity rows before this
  change: their existing `openActivityRow` -> `openThreadInRoom` path opens a
  thread reply in the right panel.
- TimelineManager never awaits the SDK `TimelineFocus::Event` build inline
  (#1146). The build is manager-owned preparation fenced by its actor
  generation; the manager keeps polling commands, navigation demand, and other
  completions meanwhile. A repeated subscribe for the same key adopts its
  request id as the projection owner only when AppActor admitted that id as
  the key's navigation owner in the demand (genuine same-key supersession, or
  navigation adopting a renderer-started build); any other subscribe for the
  key (renderer recovery/replay, a right-panel mount) is an observer that
  reuses the build, keeps the projection owner, and receives only its own
  failure terminal (#1465). Unsubscribe, demand retirement (supersession, Home, room
  change, navigation deadline), shutdown, and the 30 s build timeout release
  the lease and activation, and a late completion can never install an actor.
  SDK event-focused initialization is transactional: initial `/context`
  loading succeeds before cache state and the reusable handle are published,
  so cancelling or failing construction leaves no orphaned state that poisons
  retry. Core retains each preparation task; timeout drops its SDK future,
  and cancellation aborts and awaits the task before releasing its lease or
  acknowledging cleanup. Ordered shutdown aborts all preparation tasks and
  awaits their settlement; unexpected Drop aborts as a fallback, not as an
  orderly-shutdown acknowledgement. A focused-build failure or timeout settles
  the owning event navigation as `Failed` immediately instead of at the
  AppActor deadline.
- `EnsureSubscribed` may reproject actor-owned InitialItems after transport loss,
  but the internal focused-projection commit is independently reliable. There is
  no sleep, fixed retry count, visibility heuristic, renderer acknowledgement,
  or command-side event observer inside the Rust success contract.
  Renderer application evidence remains local to the App/TimelineView owner for
  layout and diagnostics. It may disappear on unmount and has no retry/backoff
  delivery adapter, Core command, navigation consequence, or repair timeout.
- `EnterAnchoredTimeline` is accepted only for a Ready session when `room_id` is
  the active, known room; otherwise it is ignored.
- `CloseFocusedContext` is the live-edge return: it clears
  `main_timeline_anchor` and, when leaving the anchored view, also drops the
  room's persisted `room_scroll_anchors` entry so the live timeline pins to the
  live edge rather than a stale pre-jump position. `ReturnMainTimelineToLive`
  clears the anchor for the active room without touching focused-context state.
- The anchored view reaches newer history only through `Paginate { direction:
  Forward }` on its `Focused` key (#1668); the bounded Room display window does
  not apply to it. The renderer requests the next page while the reader is near
  the loaded bottom, one page in flight, until Rust reports forward
  `EndReached`; a failed page retries only on a genuine user scroll. Before
  that end the loaded bottom is not the live edge, so it never takes live-edge
  scroll intent. The SDK's event-focused cache never ingests sync events, so
  newer live messages can never extend the anchored view (#1676). Core owns the
  live-tail decision: when a forward page reaches the end, the focused actor's
  pagination task reads the last event id of the focused cache it retained at
  build and waits, within the pagination timeout, until the SDK timeline has
  processed that event (`Timeline::latest_event_id`). The SDK's newest row
  then is the final tail, with no Koushi rule for which events become rows.
  Once Core's projection holds that row, the actor emits
  `FocusedLiveTailReached { key, actor_generation, generation, tail_event_id }`:
  under the committing batch's generation lease, right after its diffs, when
  the tail was already pending; or under a fresh current-generation lease
  with the pagination completion when the row was committed first. It
  re-emits it after a replayed `InitialItems` under that replay's lease. The latch is never cleared
  for that actor generation. The renderer accepts it only for the key's
  current actor and timeline generation, and dispatches the existing
  `CloseFocusedContext` live-edge return only while the reader rests at the
  bottom and the committed focused tail is `tail_event_id`. A reader above the
  bottom keeps the position; reaching the bottom later returns. A forward
  `EndReached` alone is not that proof, and neither is the room's latest
  event, which moves on with every live message.
- The anchored view reaches older history through `Paginate { direction:
  Backward }` on the same `Focused` key (#1675), under the renderer's ordinary
  backfill rules: near-top or underfilled demand, one request in flight, an
  admission-rejected Idle (no `Paginating`) fenced until `GapRepairReleased`
  unless a reset or timeline replacement invalidates that request, and
  prepended pages keeping the reader's anchored row in place. The desktop
  transport sends both directions for a `Focused` key through one
  `paginate_timeline { timelineKey, direction }` command; Core alone decides
  which directions a timeline kind accepts.
- An accepted main-composer send for the active room (`ComposerSubmissionAccepted`,
  its `AtRevision` form, legacy `SendTextSubmitted`, plain or reply, and the
  attachment path's main-target `ComposerDraftAccepted`, which prepared-upload
  sends reduce after every upload was queued) returns the main pane to `Live`
  on local acceptance, because pending outbound echoes are projected only into
  the live Room timeline (#1037). It does not wait for server acknowledgement
  or a remote echo, and captured reply metadata and the payload are unchanged.
  After every acceptance, revision, target-room, and duplicate guard:
  - an anchored main pane applies the `CloseFocusedContext` transition and then
    the `ReturnMainTimelineToLive` transition (event navigation becomes `Idle`);
  - an `InPlace` reply-quote target becomes `Idle` (#1981);
  - the reducer always emits `CancelPendingMainTimelineNavigation { room_id }`.
    Core then cancels every main-pane navigation for that room that the
    reducer cannot observe: a Focused navigation awaiting its projection ACK
    (`OpenAnchoredTimeline`, or a located event navigation)
    closes its focused context, is dropped, and settles `Superseded` when it
    has no event-navigation owner; an event-navigation owner for the room is
    cancelled (`Superseded`); and a date jump still awaiting the server is
    fenced, so the account actor's late `OpenFocusedContext` +
    `EnterAnchoredTimeline` pair is dropped and never subscribed. A late
    projection commit therefore finds no owner and cannot re-anchor the pane
    over the pending echo.
  Rejected, duplicate, other-room, and thread-composer sends leave navigation
  unchanged; a send from a live main pane with no pending main-pane navigation
  leaves an independent right-panel focused context open.
- Any room change (`SelectRoom`, `SelectSpace`) and account clear/logout reset
  the anchor to `Live` through `select_active_room_for_navigation` /
  `clear_active_room_for_navigation`.
- React renders the mode from the snapshot (the main pane's timeline key
  switches to the focused-timeline key when anchored) and reports viewport facts
  only; it must not compute the mode, placement, or which timeline is active.

## Timeline Navigation Projection

Timeline navigation aids are Rust-owned actor projections, not React-local
state machines. A room `TimelineActor` combines projected item order,
`room.fully_read_event_id()` / `SetFullyRead`, and GUI-reported viewport facts
to emit `TimelineEvent::NavigationUpdated`.

```mermaid
stateDiagram-v2
    [*] --> Unobserved
    Unobserved --> Projected: InitialItems + ObserveViewport
    Projected --> Projected: ItemsUpdated
    Projected --> Projected: SetFullyRead success
    Projected --> Projected: ObserveViewport
    Projected --> Unobserved: Unsubscribe/Resync reset
```

- `ObserveViewport` accepts only facts: first visible event id, last visible
  event id, and `at_bottom`. It does not carry unread counts, marker decisions,
  scroll intent, or Matrix API responses.

Those facts describe the viewport rather than the DOM. The renderer's height
model already states where every row sits inside the scrolled list, because the
spacers the window is placed with are written from the same cumulative heights;
the visible range is that model's offsets binary-searched at the container's
scroll position, clamped to the modelled extent because the browser clamps
`scrollTop` the same way. A list scrolled above its own chrome shows fewer pixels
of itself than the viewport is tall, so the band's bottom edge is the scroll
position plus the viewport height, not the viewport height alone. The observation
frame reads the container once for its scroll offset and viewport height, and the
scroll anchor reads that same container plus the rows it probes — an anchor
capture re-reads the container because it must not lag the scroll it was taken on,
so "once per frame" holds for the observation, not for every scroll event in that
frame. The row it names has to be one the reader can see: the model's first row
can end above the container's top edge (the same boundary row the +-1 row
tolerance below covers), and a height change inside such a row never moves its
own top, so an anchor on it cannot see the growth that pushed every row the
reader does see (#2101). A capture therefore walks the model range from its first
row until a row's own box crosses the container's top edge, reading the one rect
per candidate it already needed for the offset; a window whose rows all end above
the edge keeps the first such row, which is the anchor it would have had. The
top edge is the container's, the same edge the visible band measures from, so a
row behind the sticky navigation bar still counts as visible. The height
measurement pass that feeds the model reads the mounted rows as
the model's own input; nothing in the facts path measures a row to learn what is
on screen, so the cost of a fact does not follow the number of rows. A row the
model places more than two pixels away from its measured height is a model defect
to fix (wrapping, images, code blocks), not a reason to measure the window again
(#1890). Modelled heights are rounded, so a boundary fact can be one row out, and
`at_bottom` — which compares the last visible row with the newest one — inherits
that tolerance; the observation consumer treats the edges as +-1 row.
- The actor derives `read_marker_event_id`, `first_unread_event_id`,
  `unread_event_count`, `unread_position`, `newer_event_count`, and
  `can_jump_to_bottom` from Rust-owned item order. Local echoes, synthetic
  rows, hidden rows, and the current user's own events do not create unread
  counts. Room navigation also excludes thread replies: their unread state belongs
  to their Thread timeline. Canonical positions are retained, including thread
  replies, so an existing unthreaded read marker can still define the boundary.
  Room own-message divider advancement likewise excludes thread replies.
- With no unread main-conversation event, the Room `read_marker_display_event_id`
  names a displayed row by its activity identity: the last row whose content is
  at or before the boundary. Thread replies use their own activity identity.
- `first_unread_event_id` stays the canonical first unread main-conversation
  event. The Room divider uses the corresponding displayed main event.
  Thread-scoped unread counts and receipt dispatch keep their own scope.
- `NavigationUpdated` is emitted only when the projection changes. Diff-driven
  updates are emitted after the corresponding `ItemsUpdated` event so the GUI
  has the referenced rows before it renders or scrolls to an anchor.
- Jump-to-date is `AppCommand::OpenTimelineAtTimestamp`. Core resolves
  `timestamp_to_event` through the active Matrix session, in both directions,
  takes the message nearest to the requested time among the events around the
  answer (a time past either end of the room gives the message at that end) and
  then opens the existing focused-context timeline. Rows that happen to be
  loaded never answer: they have gaps. React must not call raw Matrix APIs or
  convert dates to event ids itself.
- The local core `timeline` QA stage proves this contract with token-only
  stdout `timeline_nav=ok`. Do not print Matrix room ids, event ids, user ids,
  message bodies, timestamps, or raw SDK errors for this proof.

## Room Timeline Continuity

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> AwaitingCommittedResponse: room open [LiveEdge]
    AwaitingCommittedResponse --> Inspecting: matching backend/room/actor committed response
    AwaitingCommittedResponse --> [*]: unsubscribe / logout / actor replacement
    Unknown --> Inspecting: InspectRequested
    Inspecting --> Healthy: InspectionComplete [SDK Complete, matching generation]
    Inspecting --> Incomplete: InspectionComplete [SDK Gapped, matching generation]
    Inspecting --> Unknown: InspectionComplete [SDK Unknown, matching generation]
    Inspecting --> FailedIncomplete: InspectionFailed [explicit gap already known]
    Inspecting --> Unknown: InspectionFailed [no explicit gap known]
    Incomplete --> Repairing: RepairRequested [coalesced]
    FailedIncomplete --> Repairing: RepairRequested [coalesced]
    Repairing --> AwaitingRelay: SDK reports a final tagged repair publication
    AwaitingRelay --> Inspecting: GapProjectionRelayed [exact actor/timeline/repair/minimum batch]
    AwaitingRelay --> Inspecting: relay overflow / settlement deadline [authoritative resync, queued intent retained]
    Repairing --> Inspecting: successful no-diff outcome
    Repairing --> FailedIncomplete: RepairFailed [matching generation]
    Repairing --> FailedIncomplete: automatic zero-budget Deferred(0)
    Healthy --> Inspecting: subscription / reconnect / cache update / live event / navigation
    Incomplete --> Inspecting: cache topology changed
    FailedIncomplete --> Inspecting: reconnect / retry inspection
    Unknown --> [*]: logout / account replacement
    Inspecting --> [*]: logout / account replacement
    Healthy --> [*]: logout / account replacement
    Incomplete --> [*]: logout / account replacement
    Repairing --> [*]: logout / account replacement
    AwaitingRelay --> [*]: unsubscribe / logout / actor replacement
    FailedIncomplete --> [*]: logout / account replacement
```

- Every inspection/repair start advances a room-local generation. Late SDK
  outcomes apply only when account, timeline actor, and room-local generations
  still match.
- On Simplified Sliding Sync, room-entry `LiveEdge` work does not acquire the
  gap scheduler until the SDK has committed the current service response to the
  room event cache. Timeline construction, `InitialItems`, and internal
  projection commit remain available while waiting. The retained committed-room
  observation is replayed when the response beats actor registration. Manager
  routing fences the service instance epoch, room key, actor generation, and
  response/subscription generation, so a queued observation from a replaced
  service cannot match a reused local generation.
- Each SDK room update carries the process-local response sequence assigned
  before publication. Service admission records the first successful response
  sequence and rejects committed observations from any earlier response;
  per-room commit sequences are delivered at most once from that boundary.
- A checkpoint carrying a committed sync gap selects only that opaque SDK gap.
  A response with no newer timeline, a continuous response, a stale generation,
  or a gap no longer present in the inspected topology never falls back to an
  unrelated persisted gap. An explicit no-update/no-gap response closes the
  `LiveEdge` intent. If the descriptor became stale before inspection, Core
  performs one authoritative re-inspection and then releases scheduler
  ownership without choosing a substitute.
- `Healthy` means the SDK proved the persisted timeline complete. No gap rows,
  an empty local list, a new live event, or edge `EndReached` cannot make this
  transition.
- `AwaitingRelay` is actor-private and does not enter `AppState`; public
  continuity remains `Repairing`. React may report viewport facts and settle
  local layout, but never decides continuity.
- `AwaitingRelay` is bounded by an actor-owned, generation-tagged internal
  settlement deadline. Relay overflow or an authoritative replacement snapshot
  that cannot contain the pending correlation clears the obsolete correlation.
  Actor/timeline replacement makes a late `GapProjectionRelayed` inert. These
  paths retain the highest-priority queued trigger and return through
  authoritative resync/re-inspection; stale timers/signals are ignored.
- SDK repair publications carry actor, repair, and repair-publication
  generations through the UI timeline relay. A diff-producing repair outcome
  re-inspects only after the final tagged publication receives an exact desktop
  batch ID and the relay returns matching-or-newer
  `GapProjectionRelayed` actor/timeline/repair/minimum-batch evidence to the
  TimelineActor. A successful no-diff outcome may re-inspect immediately. Core
  never closes a gap from an unverified local or renderer guess.
- Automatic repair uses no cached-chunk hydration. If the SDK returns
  `Deferred(0)`, Core stops instead of spinning through the repair ceiling and
  leaves the projected gap retryable through manual repair. The answer stands
  for that gap topology and demand: later sync, relay, or viewport observations
  do not repeat the request.
- Automatic repair selects projected gaps only; a gap with no projected
  boundary stays `Incomplete` until live-edge recovery, scroll-back, or manual
  retry reaches it. Offscreen automatic batches are capped at four per demand
  revision. Progress does not renew the cap; room selection, a newly visible
  gap, and manual retry do. A gap is newly visible when a viewport report
  brings it into view, by its row or by the visible row range, after it was out
  of view.
- `ObserveViewport` selects a projected gap candidate by viewport intersection,
  then live-edge proximity. A candidate/relation change queues automatic
  inspection; repeating the same candidate is idle. The queue survives an
  active inspection and `AwaitingRelay`, so internal relay settlement and
  viewport event order cannot lose the wake-up.
- Manual repair coalesces with an active automatic repair. Failures preserve
  the current event projection and leave a visible retryable gap state. After
  terminal failure processing first restarts any queued candidate inspection,
  Core emits `GapRepairReleased` only if no queued or active work remains; React
  uses that event to retry pagination commands rejected while repair owned the
  scheduler.
- **Start of conversation** is enabled only by the matching-generation
  `Complete`/`StartReached` proof, and is shown only while the displayed oldest
  row reaches the canonical start: Core carries the hidden timeline-start row
  only when a front insertion is boundary-adjacent, so the marker cannot sit
  above a trimmed prefix (#1443). Adjacency looks through hidden items that
  occupy no display row. A visible thread reply occupies its own canonical
  slot and participates in the same bounded-window rules as a main message. The projection keeps, for each unrepresented
  run, how far such items reach from either end, so that transparency survives
  a batch boundary; such items buried between two trimmed rows are kept as
  trimmed, which can only hide, never show, a row. A `Set` reclassifies a
  hidden item by its replacement, and a path that chooses the window wholesale
  recomputes the runs from the canonical items.

## Timeline Reactions

Reaction annotations are Rust-owned timeline projection data. Grouped reaction
state carries the reaction key, aggregated count, whether the current user has
selected it, and the current user's reaction event id when present. React may
render this projection and dispatch typed commands, but it must not keep local
reaction counts, ownership, target eligibility, or toggle semantics.

- `SendReaction` and `RedactReaction` are the only reaction commands accepted
  across the app boundary. They are accepted only for a Ready session and only
  through the Rust timeline actor that owns the current subscription.
- Reaction targets are restricted to reaction-eligible timeline events in the
  active subscription. Stale event ids, wrong-room or wrong-thread targets,
  state events, and other unsupported targets are rejected as invalid reaction
  failures.
- Rust projects the SDK's aggregated reaction annotations into grouped state
  keyed by reaction key. Duplicate annotations are deduplicated by the SDK
  aggregation layer, and redactions update the same grouped projection rather
  than creating React-local replacement state.
- The public SDK surface exposes `Timeline::toggle_reaction`. Rust must prove
  the current projected state before delegating to that toggle helper: add only
  when the projection says the user has not already selected the reaction, and
  redact only when the projection says the matching own reaction event is
  present. If the projection does not support the requested transition, settle
  it as an invalid reaction failure instead of guessing from React state.

## Timeline Room-Key Request Feedback (#460)

Undecryptable-message key-request presentation is Rust-owned. `RequestRoomKey`
carries a closed `User | Automatic` origin; Rust admits/coalesces/refuses
requests, tracks per-event presentation state, and publishes the outcome as a
`RoomKeyRequestStateChanged` CoreEvent. React renders the closed state only —
no timers, no outcome inference, no raw withheld reasons.

```mermaid
stateDiagram-v2
    [*] --> sent: RequestRoomKey(User) admitted
    [*] --> automatic: RequestRoomKey(Automatic) admitted
    sent --> still_waiting: operational timeout
    automatic --> still_waiting: operational timeout
    sent --> still_waiting: superseded by another request
    automatic --> still_waiting: superseded by another request
    sent --> withheld: m.room_key.withheld for session
    automatic --> withheld: m.room_key.withheld for session
    still_waiting --> withheld: late withheld observation
    sent --> decryption_recovered: late key / diff decrypts
    automatic --> decryption_recovered: late key / diff decrypts
    still_waiting --> decryption_recovered: late key / diff decrypts
    sent --> send_failed: enqueue/SDK failure
    automatic --> send_failed: enqueue/SDK failure
    withheld --> decryption_recovered: key later received
    decryption_recovered --> [*]
    withheld --> [*]
    send_failed --> [*]
```

Guard notes:

- **Admission**: user-origin commands are always admitted; the single-slot
  retry controller coalesces duplicates for the same current event and
  supersedes a previous request (the superseded event's presentation moves to
  `still_waiting` — its Matrix request is still outstanding). Automatic
  (thread auto-recovery) requests are refused once any request state exists for
  the event, so settled events are never re-spammed on re-render.
- **Deadline**: one operational timeout per current request; the timeout
  settles presentation to `still_waiting` (non-terminal — a late key or
  withheld observation still settles it).
- **Withheld**: `m.room_key.withheld` observations (to-device, no diff) settle
  matching pending events to `withheld` immediately and publish; the code is a
  closed token from the SDK store (`blacklisted | unverified | unauthorised |
  unavailable`); unknown/custom codes render the generic refusal copy.
- **Publication**: every transition publishes `RoomKeyRequestStateChanged`
  with the command `request_id` (`Some` for every externally-issued command
  including public `Automatic` requests; `None` only for actor-internal
  automatic work), so accepted commands retain their correlation. Coalesced
  duplicates republish the in-flight state with the duplicate command's id.
- **Stale generations**: settlement is fenced by the actor generation; a stale
  actor cannot publish outcomes for its replaced batch.
- **React contract**: local optimistic marker + toast on the user's click only;
  any Rust-published stage supersedes it; repeat clicks while a request is
  pending dispatch no duplicate command.

## Timeline Reply Quotes, Pins, And Actions

Reply quote previews and pinned-event state are Rust-owned message-interaction
projections. `TimelineItem.reply_quote` is projected in
`koushi-core` from SDK reply details; React renders that DTO and must
not resolve reply bodies, classify redactions, or repair missing quote state.

Message action affordances are also Rust-owned timeline projections.
`TimelineItem.actions` carries `can_copy`, `can_forward`, `can_reply`,
`can_pin`, `can_permalink`, `can_view_source`, and an optional `permalink`.
Rust sets `can_reply` only for a non-redacted stable event that is a replyable
message target, proven by a projected body or a projected media attachment;
state/non-message events and local echoes remain non-replyable. Rust sets
`can_pin` only for a non-redacted stable message-like event (messages, media,
polls, stickers, undecryptable message events); state events and room notices,
including the pinned-events notice, redacted events, and local echoes are not
pinnable. React offers Pin only when `can_pin` is true and offers Unpin for an
event that is already pinned regardless of `can_pin`, so a previously pinned
notice can still be removed. The permalink
is generated in Rust from the owning `TimelineKey` room id plus the event id as a
`https://matrix.to/#/<room>/<event>` URL. React may render or copy this value
only when the DTO says it is available; it must use `can_reply` for reply
eligibility and `can_pin` for pin eligibility and must not build Matrix permalinks, infer action eligibility from
`TimelineItemId`, body/media fields, or redaction flags, or invent
forward/source behavior.

`TimelineCommand::LoadMessageSource` loads a Rust-owned
`TimelineMessageSource` safe DTO for a subscribed event. It contains the
projected event id, sender, timestamp, visible body, reply/thread relation
ids, redaction/edit flags, and a media-presence flag; it is not a raw Matrix
event JSON dump. `TimelineCommand::ForwardMessage` resolves the source item in
Rust, sends only the projected visible body to the destination room, and emits
`MessageForwarded` when the destination send completes. React supplies source
and destination identifiers only; it must not copy the body, inspect raw event
JSON, or synthesize forward content. Media-only forwarding remains disabled
until a separate Rust-owned media-forward contract exists.

### Reply quote hydration

Each `TimelineActor` owns the lifecycle of the originals its reply quotes
point at (#1120). SDK `InReplyToDetails` are an input, not the authority:
`Ready` details project `Ready`/`Redacted`/`Unsupported`, while `Unavailable`,
`Pending`, and `Error` all project `Loading` until the actor's own lookup
settles. A row projected from a raw event has no SDK details at all (a thread
root fetched from outside the window, a hydrated sent reply), so it projects
`Loading` for its `m.in_reply_to` target and is settled the same way.

- **Known originals.** Before an item is committed or a pending send is
  projected, an unresolved quote (`Loading`/`Failed`) is resolved from the
  original when that original is in the actor's canonical items or in the same
  batch, otherwise from the actor's hydration ledger. An original the ledger
  already tracks is re-learned from each batch, and an original that a pending
  send resolves from canonical items is learned at that point, so an edit or
  redaction that reaches this actor's timeline replaces the stored content and
  refreshes the dependents. A pending send
  that replies to an event starts as `Loading` and receives the same overlay,
  so a reply to a known original is `Ready` from its first projection through
  its remote echo. A Thread actor seeds the ledger with its root at start, and
  that root is never evicted.
- **Hydration ledger.** The ledger is keyed by original event id and holds at
  most 256 entries; settled entries are evicted oldest first and new lookups
  are skipped while the ledger is full of unsettled entries. Eligible originals
  are the targets of `Loading` quotes among the actor's display items (the
  bounded display window plus pending sends), independent of viewport
  observation. At most 4 lookups are in flight. Each attempt loads the exact
  event cache-first through `executor::spawn` with a 30 s `executor::timeout`.
  Not-found and forbidden results settle as `Missing`; an event that cannot be
  projected settles as `Unsupported`. Network and timeout results retry after
  about 2 s and then 10 s and settle as `Failed` on the third transient
  failure. An undecryptable result has its own budget, because room keys often
  arrive late: it retries after about 15 s, 60 s, 180 s, then 300 s, and
  settles as `Failed` only after the eighth undecryptable attempt (an
  `executor::sleep` task posts every retry to the actor mailbox).
- **Fencing.** Ledger tokens are unique for the actor's lifetime. Each lookup
  and retry wake carries its token and is ignored unless it still matches the
  entry's live token, so a result from an evicted or superseded entry can never
  settle a later entry for the same original; the actor tracks each lookup and
  retry task by original with that token and removes it only on a token match.
  Learning an observation that supersedes an in-flight lookup aborts its task.
  All lookup and retry tasks are owned by the actor and aborted when it is
  dropped; a new actor generation starts with an empty ledger, which is the
  only way an exhausted (`Failed`) entry is retried.
- **Changed originals.** Learning an edit or redaction replaces the settled
  entry and records that original as changed, and every dependent quote whose
  target is that original is re-derived, whether it had already resolved or
  not, in both the batch overlay and the republish. An original outside this
  actor's timeline updates the ledger only when it appears in the actor's
  batch or canonical items, or when the actor is replaced; the rejoinder's
  quote cannot be kept current from a source the actor never observes.
- **Publication.** When a ledger entry settles, or a batch commits or changes
  an original that quotes already point at, the actor republishes the dependent
  canonical items as non-SDK `Set` diffs and reprojects pending sends. A Room
  actor applies the same overlay to the root items the shared thread-root
  projection retains for its room, because the room draws a thread root from
  that copy rather than from the canonical row, and reprojects the display
  when one changed. A fetched root reaches the room through a projection wake
  rather than a batch, so the wake applies that overlay before the row is
  drawn and then requests lookups for the displayed `Loading` quotes. A
  resolved quote never regresses to `Loading` while the same actor keeps the
  settled entry, and the shared projection keeps a retained root's resolved
  quote when a refetch of the same root brings it back as `Loading` for the
  same original. While an anchor restore is buffering its coalesced
  `restore_emit_buffer`, the republish is deferred and runs once at the end of
  the actor loop after that buffer has flushed, so a republished `Set` diff can
  never overtake the restore's single settled update. A deferred republish also
  retains the changed-original refresh set until it runs, so that set can hold
  one entry per changed original for the duration of a restore; the ledger's
  256-entry cap does not bound it.
- **Quoted media (#1769).** `ReplyQuote.media` is public metadata only: the
  media kind, an animated hint, width/height hints, and whether the event names
  an explicit thumbnail source. It carries no MXC URI, encryption key, or cache
  ref, and React renders its thumbnail slot from this DTO. A captionless image,
  sticker, or video quote shows no kind label, because the thumbnail already
  shows the media (#1874); file and audio quotes keep their file name. Each
  settled ledger entry also keeps the original's actor-private
  `PrivateMediaEntry`; learning a `Ready` original stores it, an edit that
  swaps the media replaces it, a redaction clears it, and eviction releases it.
  A resident original continues to use `media_sources`, while `DownloadMedia`
  for an off-window quoted original resolves through the ledger before it
  reports `missing_media_source`. `TimelinePaneState.reply_quote_thumbnails` is
  keyed by the quoted event id so several replies share one fetch state.
  `TimelineCommand::RequestReplyQuoteThumbnail` coalesces while a fetch for that
  quoted event is in flight, (legacy, see below) reuses an already-cached image
  `File` entry, and otherwise downloads `REPLY_QUOTE_PREVIEW_SELECTION` (`Thumbnail { 480, 360 }`,
  which covers 2× the 240×160 CSS preview box for HiDPI) through the same
  `download_media_for` path (decryption, timeout, managed cache, and the
  selection-keyed ref grammar above). An edit that swaps the media removes the
  cached `File` and preview-size entries for that event. React (legacy, see
  below: the request is not yet visible-only) renders it as the quote's content
  under the sender and caption, in a box of at most 240 x 160 px whose aspect ratio comes from the
  `ReplyQuote.media` hints in every thumbnail state, clamped to 1:2..3:1 with
  the image scaled to fit and centered rather than cropped (#1874), and opens
  the full file in the existing media viewer; the composer reply strip uses the
  same quote projection and a 32 px slot. Text, redacted, loading, failed,
  missing, and unsupported quotes render no slot.
  [Display media demand and release](#display-media-demand-and-release-2545)
  governs row and composer quote thumbnails. Each visible slot holds a grant.
  The last release drops the quoted event's state and preview pin.
- **Room media browser (#1969).** The room's main `TimelineActor` owns the
  gallery's `MediaGalleryPagination` (`Idle`, `Loading`, `ReachedStart`,
  `Failed`), published with every `MediaGalleryUpdated` and mirrored by the
  reducer into `TimelinePaneState.media_gallery_pagination` for the selected
  room; the reducer never transitions it. A new actor starts at `Idle` with no
  browser, and its first gallery publication resets the mirror.
  `TimelineCommand::PaginateMediaGallery` from `Idle` or `Failed` moves to
  `Loading`, starting the media browser on first use: a second SDK timeline
  (`Live { hide_threaded_events: false }` plus an image/video/file/audio
  message `event_filter`, as in Element X) whose task owns its diff stream and
  the projected row accumulator that only that stream advances. The request
  asks the task for one `paginate_backwards` page; a request while `Loading`
  coalesces into it and one at `ReachedStart` is absorbed. The page settles
  `Idle` (more may exist), `ReachedStart`, or `Failed`. `ReachedStart` has a
  settle guard (#2415): the SDK returns from `paginate_backwards` once the room
  event cache stored the page, but the browser timeline applies it later, so
  the task reports the start only after its rows show every cached event the
  media filter admits, never before the last page's rows; it requests no
  further page meanwhile. A 10 s settle bound
  (`MEDIA_BROWSER_START_SETTLE_TIMEOUT`) that expires first fails the page
  (`Failed`, retryable), never `ReachedStart`, which is terminal. A browser that stops
  (start failure or stream end) while `Loading` settles `Failed` and is
  dropped, so the next request starts a new one. Browser reports carry the
  browser serial and are ignored after it is replaced or dropped. While a
  browser runs, the published gallery is the union of resident window media
  and browser rows by event id, newest first, and `DownloadMedia` for an
  off-window gallery item resolves its private source from the browser rows
  after `media_sources` and the reply-quote ledger. Live back-pagination runs
  through the shared room event cache, so the main live timeline may also
  receive the older events. The GUI requests a page while the gallery end is in
  view, or while the viewer shows the oldest loaded image or its neighbour, and
  pagination is `Idle`; `Failed` waits for an explicit Retry.

`AppState.room_interactions[room_id]` carries the room's pinned-event
projection plus the current pin/unpin operation state:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> PendingPin: PinEventRequested
    Idle --> PendingUnpin: UnpinEventRequested
    PendingPin --> Idle: PinEventCompleted [matching request_id]
    PendingPin --> FailedPin: PinEventFailed [matching request_id]
    PendingUnpin --> Idle: UnpinEventCompleted [matching request_id]
    PendingUnpin --> FailedUnpin: UnpinEventFailed [matching request_id]
    FailedPin --> PendingPin: PinEventRequested [recoverable]
    FailedPin --> PendingUnpin: UnpinEventRequested [recoverable]
    FailedUnpin --> PendingPin: PinEventRequested [recoverable]
    FailedUnpin --> PendingUnpin: UnpinEventRequested [recoverable]
    Idle --> [*]: LogoutRequested/LogoutFinished/SessionCleared
    PendingPin --> [*]: LogoutRequested/LogoutFinished/SessionCleared
    PendingUnpin --> [*]: LogoutRequested/LogoutFinished/SessionCleared
    FailedPin --> [*]: LogoutRequested/LogoutFinished/SessionCleared
    FailedUnpin --> [*]: LogoutRequested/LogoutFinished/SessionCleared
```

- `ReplyQuoteState` is one of `Loading`, `Ready`, `Redacted`, `Missing`,
  `Unsupported`, or `Failed`. `Ready` may include a sender and body preview;
  the other states never require React to inspect Matrix event content.
  `Missing` is terminal and means the homeserver reported the original as not
  found or forbidden; it is never used for an original that has not been
  loaded yet. `Loading` means the original is unresolved and Rust still owns a
  bounded lookup for it. `Failed` means that lookup exhausted its retries.
  See [Reply quote hydration](#reply-quote-hydration).
- `TimelineItem.actions` is populated only for event-backed timeline items.
  Synthetic and transaction-backed items receive all-false affordances. Redacted
  event items keep event-scoped affordances such as permalink/source visibility
  but lose copy/forward affordances unless Rust explicitly restores them.
- Copy is allowed only when Rust projected a visible body and the item is not
  redacted. Forward is allowed only when Rust projected a visible body and the
  item is not redacted; media-only items stay non-forwardable until media
  forwarding has its own Rust-owned contract. Future source extensions must
  consume typed Rust-owned DTOs rather than raw React-side event inspection.
- Phase B message-action menus are presentation state only. Menu visibility,
  submenu focus, and clipboard invocation may live in React, but menu entries
  are gated by `TimelineItem.actions`; source details render only after
  `MessageSourceLoaded`; forward commands use Rust-snapshot destination room
  ids and do not copy message bodies through React.
- `RoomPinnedEventsUpdated { room_id, pinned }` replaces only that room's
  pinned-event list and emits `RoomInteractionsChanged` when the list changes.
  It may arrive from sync or as the post-command refresh after successful
  pin/unpin. It does not synthesize a room summary and does not settle a
  pending operation by itself. It is applied in session projection context so a
  transient `Locked` or `SwitchingAccount` state cannot lose the projection.
  Because cleanup may already have cleared profiles, this bounded transient
  projection can use the safe raw-sender fallback and remain orphaned until the
  next authoritative pinned refresh; it never recreates room/list/tag state.
  Selection commits without waiting for pinned bodies or for admission of their
  refresh: RoomActor schedules the selected room's refresh from the retained
  navigation-enrichment demand (#1060), and the desktop adapter no longer
  submits one. The actor owns the asynchronous refresh, discards results from
  older sessions or superseded requests, and cancels outstanding refreshes on
  session replacement/shutdown.
- `PinEventRequested` and `UnpinEventRequested` are accepted only for a Ready
  session, a known room, a non-empty event id, and an `Idle` or recoverable
  `Failed` pin operation. Requests while another pin/unpin is pending are
  ignored.
- Completion and failure actions settle only the matching request id and
  operation kind, including while the session is `Locked` or
  `SwitchingAccount`. Stale completions, duplicate completions, and opposite
  operation completions are ignored.
- Failures store a recoverable `Failed` state and push only a coarse
  private-data-free `AppError`; raw SDK errors, room ids, event ids, and
  message bodies must not appear in ordinary logs or QA output.
- `RoomCommand::PinEvent` and `RoomCommand::UnpinEvent` route through
  `RoomActor` and `koushi-sdk`; successful commands emit typed
  completion events and then refresh the Rust pinned-event projection. The
  completion action settles `Pending` before the follow-up pinned-state reload:
  if that reload fails, the command is still no longer pending and the failure
  is reported as a coarse operation failure. GUI code dispatches typed commands
  and renders the next Rust snapshot/event only.
- The local core `reply` QA scenario proves this Phase A slice with
  `reply_quote=ok pin_event=ok pinned_state=ok unpin_event=ok`. Its stdout must
  remain private-data-free. Message-action QA evidence must likewise use coarse
  tokens only; do not print Matrix IDs, message bodies, or generated permalinks.

## Timeline Media

Timeline media is a core-owned operation/effect state, not React-local logic.
`TimelineItem.media` is projected in `koushi-core` from SDK
`m.image`/`m.file` message content and flows to the UI as ordinary timeline
diff data. React renders the metadata and dispatches typed commands; it must
not parse Matrix media event content, infer encryption state, or synthesize
upload/download lifecycle locally.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Uploading: UploadAndSendMedia
    Uploading --> Uploading: MediaUploadProgress
    Uploading --> Sent: SendCompleted
    Uploading --> Failed: OperationFailed
    Sent --> Idle

    Idle --> Downloading: DownloadMedia
    Downloading --> Downloaded: MediaDownloadCompleted
    Downloading --> Failed: OperationFailed
    Downloaded --> Idle
    Failed --> Idle
```

- `UploadAndSendMedia { key, transaction_id, request }` is routed only to a
  subscribed timeline, whose cloneable SDK context is handed to a
  `TimelineManager`-owned enqueue worker. The worker fixes the SDK attachment
  transaction id to the caller-provided `transaction_id` so local echo and
  upload progress use the same Rust-owned key. Request/submission correlation
  is registered before asynchronous SDK enqueue, and both enqueue and terminal
  observation outlive presentation-actor replacement, so unsubscribe cannot
  lose `SendCompleted`.
- On successful SDK enqueue, the manager-owned worker publishes
  `MediaSendQueued` before binding the SDK transaction id. Binding may
  synchronously release a terminal retained before enqueue completed, so this
  boundary—not manager-loop polling order—guarantees that a terminal cannot
  precede the queue acknowledgement and later regress the operation state.
- Upload requests may carry filename, caption, mimetype, dimensions, and bytes
  because those are required to send the media. Those fields are private
  visible-content payloads: `Debug`, QA output, logs, and errors must redact
  them.
- Media captions are part of the single media event, not a follow-up text
  event. Each staged item stores a nullable `ComposerDocument`; at the Tauri
  send boundary Rust derives an optional `FormattedMessageDraft` from its plain
  body, formatted body, and mention intent on `UploadMediaRequest.caption`.
  The core maps that to Matrix caption-capable attachment content (`body` /
  optional `formatted_body`) on the same `m.image`, `m.file`, `m.video`, or
  `m.audio` event. Incoming media captions are projected back through
  `TimelineItem.body` / `TimelineItem.formatted` beside `TimelineItem.media`.
- Image preparation policy is Rust-owned. `SettingsValues.media` supplies the
  initial selection policy, while `koushi-media` deterministically decodes,
  resizes, and encodes PNG/JPEG/WebP candidates during staging. Re-encoded
  candidates report actual MIME, dimensions, byte count, metadata stripping,
  and thumbnail refresh; animated/unsupported sources remain original-only.
  The source encoding is judged from content, not the declared MIME: a BMP
  (WeChat serves one under `image/png`) is decoded and its Keep output is PNG.
- Upload staging is Rust-owned. `AppState.upload_staging` is the reducer backing
  store and is not serialized directly. Projections are target-scoped:
  `TimelinePaneState.staged_uploads` for the active room composer and
  `ThreadPaneState::Open.staged_uploads` for the exact open thread. Equal staged
  ids in different targets remain isolated. Each item has preparing/ready/failed
  state, selected prepared variant metadata, stable position, and caption.
  Prepared source/candidate bytes live in a bounded ephemeral Rust registry
  keyed by `(ComposerTarget, staged_id, variant_id)` and are cleared on remove,
  close, navigation, logout, send, or stale-target settlement. React renders
  the projection and requests previews; it owns no attachment state machine.
- Issue #755 Phase B makes `MediaStagingService` the production Core runtime owner for
  staging, selection, retry, caption/compression mutation, original adoption,
  and replacement orchestration. It publishes `Preparing`, performs detached
  preparation through the Core executor, and revalidates account, target,
  staged-id residency, and selection generation before registry/state commit.
  This is an ownership change only: it reuses these existing reducer actions
  and adds no `AppState`, `AppAction`, or reducer transition. Per-target
  admission serializes mutations, and preview/send methods validate the same
  account/target/item/lease/revision fences before returning bytes or accepting
  media send. Tauri is transport serialization only.
- Issue #755 Phase C adds no `AppState`, `AppAction`, or reducer transition.
  Saving a downloaded file is a Core policy operation over the adapter-owned
  filesystem port: its canonical containment and copy admission are not
  product state, and paths never cross the command/event/snapshot boundary.
- Room media gallery state is Rust-owned. `AppState.media_gallery` is the
  reducer backing store and is not serialized directly; the selected-room
  projection is `TimelinePaneState.media_gallery`, ordered by Rust from media
  event facts. React may render the gallery/viewer from this projection only; it
  must not scrape timeline DOM, parse Matrix event content, or assemble a
  gallery from local UI state.
- `MediaUploadProgress` carries only request/transaction correlation, progress,
  index, and safe media source metadata. It never carries filenames, captions,
  bytes, Matrix room ids, or raw SDK errors.
- `TimelineItem.media.source` may expose the MXC URI, encrypted flag, and
  encryption protocol version. Encrypted file keys, hashes, and decrypted bytes
  remain inside Rust actor-private SDK media sources and are never serialized to
  React.
- `DownloadMedia` resolves the actor-private media source by event id and emits
  `MediaDownloadCompleted` with `byte_count` and an opaque app-owned
  `source_ref` naming the managed cache entry, plus safe media metadata (mime
  type and dimensions). A ref is `download/<room-hash>/<event-hash>` for the
  original and `download/<room-hash>/<event-hash>/<width>x<height>` for a
  thumbnail, so the two selections of one event never share a cache entry; a
  ref never contains a filesystem path, and every component is validated as a
  short decimal hash or that size pair, so no ref can name a file outside the
  managed cache root. The Tauri adapter resolves a ref to a render URL
  or to the cache file for save/open, so local paths and bytes never enter Core
  state, events, commands, or the webview.
- Phase B GUI wiring is a transport client only: picker, paste, and full-surface
  HTML5 drop all enter one ingestion adapter that captures the current
  `ComposerTarget` and bytes before asynchronous staging. Tauri disables native
  drag/drop so packaged WebViews use the same `DataTransfer.files` route.
  WebKitGTK hides clipboard images from the paste event, so a paste carrying
  neither files nor plain text asks the stateless `read_clipboard_image_png`
  platform command (GTK on Linux, empty elsewhere) and feeds the resulting PNG
  `File` into that same adapter; a result that resolves after the composer
  target changed is dropped.
  Linux is the exception (`tauri.linux.conf.json`): WebKitGTK hides files
  dragged from a file manager, so native drag/drop stays enabled there. The
  adapter records the paths of the latest native drop, the Composer under the
  drop point claims them once through `claim_dropped_files`, and
  `read_dropped_file` serves each by a single-read token. The renderer never
  names a path, and the resulting `File`s enter that same ingestion adapter.
  Candidate selection, retry, Use original, caption edits, and preview reads are
  typed target-scoped commands. Send reads the already-selected Rust bytes and
  performs no decode/resize/encode or Ask prompt. Thread sends use a thread
  `TimelineKey`, including the media relation. `TimelineView`
  renders `TimelineItem.media` plus `MediaUploadProgress` keyed by the
  transaction id; event-backed media rows invoke `download_media`. React does
  not parse Matrix event content, infer encryption details, render MXC URIs, or
  own upload/download success/failure state.
- The local core `media` QA scenario is the Phase A proof:
  `send_media=ok media_caption=ok image_compress=ok upload_staging=ok
  media_gallery=ok recv_media=ok`. Its output must remain private-data-free.
- **Markdown document version chains and diffs (#2097).** Rust owns both version
  identity and diff computation; React never infers version chains from timeline
  items and never computes or HTML-renders diffs. Within a single thread (the
  thread root event plus every reply whose `thread_root` equals that root event
  id; top-level room messages without a `thread_root` belong only to their own
  root thread and never chain across separate top-level messages), two or more
  visible, non-redacted committed events (`TimelineItemId::Event`,
  `!is_redacted`, `!is_hidden`) carrying a Markdown file attachment
  (`TimelineMediaKind::File` with MIME `text/markdown` / `text/x-markdown`, or
  a `.md`/`.markdown` extension with a non-empty stem whose MIME type is not in
  the #2119 non-text exclusion list — PDF, CSV, office documents, archives,
  `image/*`, `audio/*`, `video/*` — mirroring the frontend rule and
  intentionally permitting `application/octet-stream` or an absent MIME type)
  whose `filename` is byte-for-byte identical (case-sensitive, with no path or
  prefix stripping) form an ordered version chain in display order.
  `DisplayProjectionState` annotates every item in a chain of length two or
  more with `TimelineMedia.document_version = Some(MarkdownDocumentVersion {
  version, previous_event_id })` (`1`-based `version`, `previous_event_id:
  None` on `v1`, and the immediately preceding version's event id on `v2+`); a
  lone Markdown attachment — including one edited in place, which retains its
  single event id — carries `None`. Comparing two versions reads both managed
  cache refs through the bounded UTF-8 reader (`MAX_TEXT_PREVIEW_BYTES`,
  canonical cache confinement) and computes a grouped line-level
  `MarkdownDocumentDiff` (with redacted `Debug`) in `koushi-core`, served by
  `read_downloaded_media_markdown_diff`.

### Display media demand and release (#2545)

Status: written contract (see overview
[Timeline Resource Lifetime](overview.md#timeline-resource-lifetime-2545) for
terminology, the owner table and defaults). Implementation order follows #2545:
headless reproduction, Rust state and task transitions proved headlessly, then
typed IPC and React. Stage 3 implements the Core side as a synchronous ledger
in `crates/koushi-core/src/display_demand.rs` (the Bounds constants, views,
replace demand, grants, shared work, task and pinned-byte accounting,
completion fencing, handles and version-specific cache entries), proved by
`crates/koushi-core/tests/core/display_demand.rs` with fakes. Stage 4 wires
it: `display_demand_service.rs` owns the ledger per runtime, validates entries
against a mirror of the published timeline projections (only the legacy quote
lookup tolerates missing rows after lag),
expires a view at its own deadline (`TIMELINE_DEMAND_VIEW_EXPIRY` after its
open, renewal or last accepted replace; a rejected replace never renews, and
unrelated service activity never postpones the timer), and runs reply-quote work through the timeline
actor, whose completion is reported back as the ledger's task outcome; a
`QuoteReleased` effect drops the quote's `reply_quote_thumbnails` entry, and
each published preview runs the unpinned-entry budget pass. The typed commands
(`open_display_view`, `replace_display_demand`, `renew_display_view`,
`close_display_view`, `open_media_handle`, `close_media_handle` and
`begin_display_renderer_connection`) carry `koushi-protocol`'s
`display_demand` DTOs, mirrored in `apps/desktop/src/domain/displayDemand.ts`
and pinned by `displayDemand.generated.json`. Their `Debug` is artifact-facing:
row identities print as `RowId(..)` and source event identities as `EventId(..)`.
The renderer's view client
renews after 20 s without an accepted replace and silently reopens an expired,
retired or unknown view.

Surfaces and purposes (#2605 stage B). A view is scoped by renderer
connection, pane, surface and exact timeline: `ViewScope.surface` is a
`DisplaySurface` (`Timeline`, the default, or `Gallery`), carried on the wire
as `OpenDisplayView.surface` (`"timeline"` / `"gallery"`, defaulting to
`timeline` when absent). `open_view` rejects a second live view with the same
pane, surface and timeline (`PaneViewExists`); the room media gallery opens
its own `Gallery` view beside the pane's `Timeline` view, and both count
against `TIMELINE_DEMAND_VIEWS_MAX`. A `Timeline` view opens only under the
actor and timeline generations Core published last (`StaleGeneration`
otherwise); a `Gallery` view reads the room gallery projection, not the
timeline window, so `open_display_view` skips that generation check for it
and `generation_changed` retires only the timeline's `Timeline` views. A
gallery entry is still validated one by one against the gallery projection
(event and source digest) before any I/O, so a window generation change
neither retires the gallery view nor churns its grants.

Three purposes extend the demand set, each with revision-0 or digest-pinned
source identities that Core validates before I/O:

- `ProviderGif`: an allowlisted provider GIF projected on a row
  (`gif:<url>` at revision 0, slot `gif:<occurrence>` in the row's
  `remote_gifs`). Valid only while `gif_picker.enabled` is on, the row's
  provider is the enabled one and its media allowlist admits the URL. Core
  renders it as `Rendition::GifRemote`: the bytes live in the bounded
  `GifRemote` cache class (128 entries / 24 MiB / 8 MiB per entry, its own
  class, not the 4 MiB generated-preview rule), shared with the picker under
  one app-wide scope because provider GIFs are public provider content keyed
  by URL; the worker resolves the provider from the media URL's allowlist.
- `ImagePackEmoji`: one custom emoji occurrence (`emoji:<mxc>` at revision
  0, slot `body:<n>`, `quote:emoji:<n>` or `reaction:<key>`) that must match
  the row's projected occurrence; rendered as a thumbnail.
- `GalleryPreview`: one room media gallery tile (the gallery item's event id
  and the digest of its projected media source, slot `gallery`), rendered as
  a bounded thumbnail under its own gallery cache identity; it never
  authorizes, overwrites or substitutes for an original.

All mounted timeline display resources use replace demand. The source of an
inline image or file is the event and its Core-projected source revision.
The #2605 stage-0 entry-point contract (existing/target owner, release edge,
cap and automated check per provider GIF, custom emoji, gallery, explicit
reader, save, cache, no-port and compatibility path) is frozen in the
[#2605 media ownership contract](../design/2605-media-ownership-contract.md);
its release edge is the first committed visible exit for a display slot and
the last-consumer release for work/publication/pins.
An avatar or receipt names the same immutable avatar MXC with the avatar
namespace. Link images use a separate link namespace. These thumbnail-only
identities cannot authorize original opens. Core validates sender, scoped
receipt membership and link image against the indicated row and current
profile or receipt projection. Unknown and mismatched sources fail closed.

The account service holds one publication per active work key and projects
the current room's ready or failed results through `DisplayMediaReplaced`
into `timeline.display_media`. Only a live job can publish its result and
its file pin or thumbnail lease. An empty replacement clears the map.
Revalidation, view close, expiry, disconnect and logout use the same release
path. A late completion drops its own lease. Renderer attachment is local
to a current visible slot. Explicit opens and saves use their independent
original acquisition and never consume a display thumbnail as an original.
Link metadata acquisition does not acquire image bytes.

Main and thread composers include the visible reply banner in the pane's
replacement as a separate composer slot on its target event. Closing the
banner removes that grant even if its target remains resident. The legacy
quote command remains for transports without the demand port. Account-level
avatar work outside the timeline shares the task counter. A session
end carries the ended ledger's unsettled tasks in that counter as retiring
until each reports, so a re-login of the same account cannot exceed the
unsettled cap; the process drops an account's counter when nothing references
it. The PDF
thumbnail canvas is capped to `PDF_THUMBNAIL_JOB_RESERVED_BYTES` less the
source in `pdfRenderer.ts`, on the final integer canvas sides, with the source
length measured before pdf.js may detach it; a read above
`PDF_AUTO_THUMBNAIL_MAX_BYTES` is never parsed automatically and shows the
capacity placeholder with an explicit open. The ledger applies the
account-wide order strictly: when the next deferred entry cannot be admitted,
nothing behind it is, so a cache hit is pinned only in its turn and is looked
up then (an entry evicted while its work waited is a miss). Closing a handle,
including at logout, tells the executor to release the original acquired on
its behalf or to cancel a pending acquisition, and an original of another
version than the one authorized is released on arrival. Core selects the
rendition per entry from the projection's media facts (`select_rendition`,
Media source rule 1), including the original-derived inline and quote
renditions; a thumbnail that fails or exceeds
`DISPLAY_PREVIEW_ENTRY_MAX_BYTES` moves its consumers to the original-derived
rendition (`RenditionFallback`) instead of settling the slot; only image
media falls back (a video poster or file thumbnail settles, since its
original is not an image). When the last
consumer of a quote rendition goes, judged after the whole replacement is
applied, the ledger reports `QuoteReleased`, on
which the runtime drops that quoted event's `reply_quote_thumbnails` entry.
The ledger's version-specific cache index is reaped by `evict_unpinned` in the
post-write disk-budget pass (Media source rule 4). The typed operation below adds wire DTOs; the change that
introduces them updates every
[wire mirror](../agents/state-ownership.md#snapshot-and-wire-contract-mirrors)
and exercises the real adapter serialization path.

A visible media slot is one display use of media by one row: inline image or
video, animated image, inline player, PDF surface, quoted thumbnail, avatar,
link preview or receipt image. Its identity is the stable row identity plus a
slot name within the row, never a list offset.

Slot sets. For one view and one committed revision, four nested sets are kept
apart; each is a subset of the one before:

- **Visible**: slots of visible rows (overview terminology).
- **Demanded**: the visible slots the renderer sends in its replacement set. It
  equals the visible set unless the visible set exceeds
  `TIMELINE_DEMAND_SET_ENTRIES_MAX`; then it is the first
  `TIMELINE_DEMAND_SET_ENTRIES_MAX` visible slots in viewport order (top to
  bottom, slot order within a row), and the rest are visible but undemanded.
- **Admitted**: demanded slots that hold a live Core grant whose work has
  started or that a validated cache entry satisfied. A demanded slot that Core
  installed but could not start (Bounds) is *deferred*, not admitted.
- **Attached**: admitted slots whose result arrived for the current attachment
  ID and is attached to the element.

Every visible slot that is not attached shows a placeholder of its committed
size: pending (demand sent, no result yet), deferred, capacity (undemanded,
or refused at a cache or byte bound), or failed.

```mermaid
stateDiagram-v2
    [*] --> Hidden: row mounted outside the visible range
    [*] --> Pending: row mounted inside the visible range and demanded (fresh attachment ID, fresh demand and fresh Core grant)
    [*] --> Empty: row mounted inside the visible range, undemanded (no attachment ID)
    Hidden --> Pending: enters visible and demanded (fresh attachment ID, fresh demand and fresh Core grant)
    Hidden --> Empty: enters visible, undemanded (no attachment ID)
    Pending --> Attached: result for the current attachment ID
    Pending --> Empty: failure, capacity refusal, or loses demand (ID invalidated, fetch aborted, grant released)
    Attached --> Attached: unchanged slot, same attachment ID
    Attached --> Pending: source replaced while visible and demanded (old ID invalidated, fresh attachment ID, fresh demand and fresh Core grant)
    Attached --> Empty: loses demand while visible (detach, ID invalidated, grant released)
    Empty --> Pending: source replaced while demanded, or slot demanded again after removal (old ID stays invalid, fresh attachment ID, fresh demand and fresh Core grant)
    Pending --> Hidden: leaves visible, still mounted
    Attached --> Hidden: leaves visible, still mounted
    Empty --> Hidden: leaves visible, still mounted
    Hidden --> [*]: row evicted, replaced or unmounted
    Pending --> [*]: row evicted, replaced or unmounted
    Attached --> [*]: row evicted, replaced or unmounted
    Empty --> [*]: row evicted, replaced or unmounted
    note right of Empty
        Removed then demanded again (A, empty, A)
        Removal invalidates the old attachment ID and Core releases its grant
        Re-entry to Pending takes a fresh attachment ID and a fresh grant
        A completion for the old ID is stale and attaches nothing
    end note
```

Every edge into `Pending` is a reset: the slot takes a fresh attachment ID and
sends a fresh demand entry, and Core gives the re-added slot a fresh grant
(Core demand rule 3); the previous attachment ID, invalidated at the edge that
left `Pending` or `Attached`, is never reused. This includes a slot removed
from the demanded set and demanded again in the very next set (`A → empty →
A`, renderer rule 2): it passes through `Empty` and re-enters `Pending` under a
new ID, never by keeping or reviving the old one.

Demand, not visibility alone, drives `Pending`: a visible slot enters
`Pending` only while it is in the demanded set, and entering `Pending` creates
the slot's demand under a new attachment ID. A visible slot outside the
demanded set (beyond `TIMELINE_DEMAND_SET_ENTRIES_MAX`) is `Empty` with the
capacity placeholder and has no current attachment ID. Only `Attached` holds
an attached source. `Pending` (which covers both waiting for admission and
deferred) and `Empty` (failed, capacity or undemanded) show only the
placeholder and hold no attached source, URL, decoder or player. The one
resource a `Pending` slot may hold is its own *in-flight fetch*: a file-preview
slot's renderer text read (or its queued or running PDF thumbnail job), keyed
to the current attachment ID, whose result is not attached to any element
until the `Pending → Attached` edge; it is accounted under Bounds from start
until it settles, including after an abort. `Empty` and `Hidden` hold no
in-flight fetch of their own; an aborted read still settling after the slot
left `Pending` belongs to the Bounds accounting, not to the slot. `Hidden` is
the same-size placeholder of a mounted row outside the visible range. A row
that mounts already visible enters `Pending` directly if demanded and `Empty`
otherwise. A source replaced under the same event ID while the slot stays
visible ends the attachment interval: the old source is detached and released
as on exit, and the slot re-enters `Pending` under a fresh attachment ID if it
is still demanded (`Empty` otherwise), so the old attachment's completion is
stale. A slot that is still visible but drops out of the demanded set (an
ordinary capped replacement pushes it past `TIMELINE_DEMAND_SET_ENTRIES_MAX`)
leaves `Attached` or `Pending` for `Empty`: the renderer runs the local detach
of renderer rule 3, aborts its in-flight fetch and invalidates its attachment
ID at that edge, so any later completion for that ID is stale; when demand
resumes, the slot takes a fresh attachment ID and only then enters `Pending`.
A failed or refused current attachment settles to `Empty` and is not retried
until its demand changes (source revision, re-entry, or admission after an
undemanded slot becomes demanded). Every edge out of `Attached`, every edge out
of `Pending` (except to `Attached`), and every edge out of `Empty` to `Hidden`
or `[*]`, runs the local detach of renderer rule 3 unconditionally; it never
waits for Core, a handoff or a pending acquisition.

Ownership by resource kind. A *consumer* is one owner below; a resource lives
while it has at least one consumer or sits in a bounded cache, and a cache entry
never counts as a consumer.

| Resource | Owner | Acquired | Released or transferred |
| --- | --- | --- | --- |
| Image or animated-image source on an inline `<img>`/`<video>` (asset URL from a Core ref, data URL, or Blob URL) and the browser decode behind it | The visible media slot in `Attached` | On the `Pending → Attached` edge, for the current attachment ID only | On every edge out of `Attached`: the element's source is detached in the same React cleanup, so no mounted element of an overscan row references media. Decoded pixels and graphics buffers belong to WebKit; the contract governs only attachment, and reclamation timing is measured separately in #2531. |
| Blob URL | The component that called `createTrackedObjectURL`, for the lifetime of its own consumer (slot, receipt reader popover, viewer download) | On creation | Revoked exactly once by that creator when its consumer ends. A Blob URL is never handed to another owner; a new consumer creates its own URL or reads through Core. |
| Reply-quote thumbnail (Core download state keyed by the quoted event) | One consumer per demanded quoting slot, plus the composer while its reply quote is staged | The quoting slot enters `Pending`, or the composer stages the quote | Each consumer releases independently; Core keeps the shared download while any grant remains and withdraws it when the last grant goes. A resident, mounted-but-not-visible or unmounted quoting row is not a consumer and issues no request. |
| Inline file preview (text read, PDF surface, PDF thumbnail job) | The demanded media slot: in `Pending` as the in-flight fetch for the current attachment ID; in `Attached` as the attached text or PDF surface | Text read started while the slot is in `Pending`, once the text-read limits in Bounds admit it (on entry if a place is free, otherwise later while still `Pending`; never after the slot leaves `Pending`); PDF thumbnail job enqueued on entering `Pending` in the serial `pdfThumbnailQueue`, and started only after it reserves its PDF job bytes (Bounds); the result becomes the attached source only on the `Pending → Attached` edge | Every edge out of `Pending` other than to `Attached`, and every edge out of `Attached`, aborts the read and drops the attachment; the aborted read stays counted under Bounds until it settles, and its late result is discarded as stale (renderer rule 4). A queued PDF job is removed from the queue at the exit edge (not left to be skipped later); a running one is marked cancelled and releases its document, worker, canvas and byte reservation when it settles. |
| Avatar, link-preview image, receipt image in a row | The visible media slot of that row | As for any slot | As for any slot; a shared image loses only the departing consumer. |
| Original (and optional display preview) for viewer, player, gallery or save | The viewer or explicit consumer's own Core handle | By an explicit open (Core demand rule 2); no open, from a row or explicit, starts one for a version already invalidated; while it is pending the viewer shows its own placeholder | Released on selection change, close, completion, failure or cancellation; a late acquisition is released on arrival. An accepted save is its own consumer and may outlive the viewer. |

Ownership transfers only from a row slot to a viewer or explicit consumer, and
only by the explicit consumer acquiring its own handle; the row's grant is never
moved. The row then releases on its own schedule without affecting the other
consumer.

Each pane sends one set covering inline images and stickers, bounded file
previews, reply thumbnails, sender and receipt avatars and link images.
A slot may attach a shared publication only after its own attachment was
accepted. The renderer withdraws it on exit, refusal or view retirement.
Video and audio playback, saves and viewers acquire the original explicitly.
The actor hands the file off under a pin and refreshes the residency window
on cache hits. Consumers hold separate leases while reading it.


The full-reader avatar scope in
[Profiles And Avatars](#profiles-and-avatars), with its eight prefetch
identities, serves the receipt reader popup, an explicit consumer outside the
timeline rows. Its prefetch is not row demand: it neither counts as a timeline
slot nor justifies prefetch for row avatars, and it ends when the popup closes.

Renderer rules:

1. Derive the complete visible slot set, and from it the demanded set, from
   committed rows whenever the committed range, content revision, pane
   visibility or timeline generation changes. Recompute when the visible
   boundaries change even if the mounted range is unchanged. Slot kinds not yet
   on the replace-demand operation use the paths in the migration table above.
   The renderer never sends more than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries;
   undemanded visible slots settle to `Empty` with the capacity placeholder and
   no attachment ID. A slot that a new capped set no longer demands while it is
   still visible moves `Attached → Empty` or `Pending → Empty` at that set's
   derivation: it runs the local detach of rule 3, aborts its in-flight fetch
   and invalidates its attachment ID before the set is sent, so a completion for
   the old ID is stale. When a later set has room, the slot takes a fresh
   attachment ID and enters `Pending` only then.
2. Assign a fresh attachment ID at the start of each continuous interval in
   which the slot is visible and demanded, before any coalescing, and keep it
   while the slot stays visible, demanded and unchanged. Replacing media under
   the same event ID, leaving the visible range, or dropping out of the
   demanded set ends the interval. Sets are compared including attachment
   IDs, so `A → empty → A` yields a different attachment for the final `A`.
3. React owns the DOM attachment. On release it first invalidates the outgoing
   callbacks locally, then cleans up: pause players, detach sources, revoke
   owned Blob URLs exactly once (never a URL it does not own), remove queued
   and cancel running PDF jobs, release listeners and abort cancellable reads.
   This local detach is unconditional and immediate at the exit edge.
4. A late completion (success or failure) whose attachment ID is no longer
   current releases its result and attaches nothing. This holds after rapid
   exit and re-entry of the same row and after remount into a new instance.
   Cache hits are allowed on re-entry after validation.
5. The row-height cache stores heights, width and compact freshness facts
   within its existing cap; it does not retain item objects for measurement.
   Diagnostic and request sets are removed or bounded to current owners; no
   all-history set survives a scroll. Product semantics are unchanged.
6. Geometry, read receipts and scroll stabilization never wait for, or react
   to, resource delivery.
7. A view open refused with the typed capacity error leaves that pane with
   empty demand (every visible slot shows the capacity placeholder); the
   renderer retires one of its own views and retries the open. A replacement
   rejected as oversized (Core demand rule 3) is a renderer defect. Because
   Core has then installed the empty set for the view, the renderer treats
   every slot of that view as released by Core: it runs the local detach of
   rule 3 on each `Attached` or `Pending` slot and invalidates every current
   attachment ID (so completions for the old IDs are stale), then re-derives
   the capped demanded set under rule 1. Visible slots in that set enter
   `Pending` under fresh attachment IDs; visible slots outside it stay or
   become `Empty` with the capacity placeholder and no attachment ID. It sends
   that capped set as the next revision. View expiry,
   connection loss and generation change are handled the same way, with a
   fresh view (Core demand rule 5) in place of the next revision. A slot is
   therefore never left `Attached` without a live Core grant.

Core demand contract:

1. Timeline presentation uses a typed **replace demand** operation scoped to
   the account session, renderer connection, exact `TimelineKey`, actor and
   timeline generations and a Core-issued view instance. Each complete set
   carries an increasing revision and, per entry, slot, attachment ID, source
   revision and display purpose, in the renderer's viewport order. Core selects
   the rendition and validates membership and source against its own
   projection. It never receives scroll coordinates, DOM nodes, raw bytes or
   private paths. Tauri transports the operation and makes no admission or
   retry decision.
2. A viewer, player or save uses a separate Core handle scoped to the account
   and the authorized operation; a bare reference never crosses an unpinned
   gap. An open from a row names the view, slot, attachment ID, event and
   source revision, and is carried on the same per-view serialized channel as
   replacements; the renderer sends it before any replacement it sends later
   and never waits for its result before sending that replacement or running
   the local detach. Core processes it in channel order:
   - If the slot's grant is still live and names a version that has not been
     invalidated when the open is processed, Core in the
     same serialized step takes the handle's own pin on the displayed preview
     entry, if one is published (so the viewer can show it) and starts or joins the original's
     acquisition under the handle. The row grant keeps the preview's bytes
     accessible up to that step because the replacement that would remove it
     is processed after the open; once the handle holds its own pin the row
     grant may go.
   - If the grant is already gone (the open was processed after a replacement
     omitting the slot, after view expiry or close, or after a generation
     change), exit has won: the handle gets no preview pin, and Core acquires
     the original independently by validating event, source revision and
     authorization against its projection or quote ledger.
   - An `Edited` invalidation leaves the grant installed until the
     replacement arrives, but that grant no longer vouches for its version: an
     open naming an invalidated version is always validated afresh and is
     refused as `Replaced` even when the projection has not caught up, so no
     handle and no original acquisition start for the old version. An
     explicit open (gallery, quote, save) of an invalidated version is
     refused the same way.
   - Core reports `unavailable` to the opener, and creates no handle, when
     that validation fails: redacted or replaced source, loss of
     authorization, logout, or an event outside every projection and ledger.
     A fetch failure after the handle exists is a handle failure, not
     `unavailable`.
   The existing viewer file hold already follows this shape and keeps
   releasing late acquisitions.
3. Core serializes replacements per view and applies additions and removals
   atomically. Compatible requests are deduplicated within one account and
   access scope by source version and rendition, with separate consumers
   tracked for the same image. Unchanged slots keep their grant; a removed then
   re-added slot gets a fresh grant. Stale generations and older revisions are
   rejected. Replaying an identical revision is idempotent and its
   acknowledgement describes the installed set: an entry refused at
   installation (or revoked since) is reported with that refusal even if it
   validates now, and a grant that no longer validates is revoked in the same
   step before its refusal is reported, so the acknowledgement never names a
   set Core did not install; a conflicting
   payload for an accepted revision fails without changing the accepted set. A
   set with more than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries is rejected with
   a typed `DemandSetTooLarge` error and is never truncated by Core; in the same
   serialized step Core installs the empty set at that revision, releasing
   every grant of the view under rule 4, so a rejection never keeps departed
   grants or pins. The renderer's next capped set (renderer rule 7) restores
   the demand.
4. Release has two steps that never wait for each other. **Local detach**
   happens in the renderer at the slot's exit edge (renderer rule 3) and does
   not wait for Core. **Core release** happens when Core accepts the
   replacement that omits the slot (or the empty set of rule 3, a close or an
   expiry): in that same serialized step it removes the grant, and when the
   last grant for a piece of work goes it withdraws the ready reference, drops
   deferred work, signals cancellation of owned tasks and releases display-only
   holds. The step does not await cancellation; the task becomes retiring work
   and the step returns, so a slow task cannot delay the next replacement, its
   acknowledgement or a view's retirement. Retiring work never exceeds its cap
   because every task reserved its retiring place when it started (Bounds,
   task accounting), so moving any number of active tasks to retiring at once
   needs no admission check. While it settles, the retiring task is fenced: its
   completion carries the job identity and source version, and Core applies it
   only if a live grant still names that job. Otherwise the output is dropped,
   its staging files and holds are released, and no state, cache entry or
   ready reference is restored. A re-added slot gets a new job rather than
   reviving the retiring one; a validated cache entry written before the
   release may still satisfy it. Non-cancellable operations retire the same
   way and hold their reservation until they settle. Retry, failure and
   deduplication stay in Rust. Losing visibility never becomes a failed user
   download.
5. At most one replacement is in flight and one latest set is pending per view.
   Acknowledgement means Core installed the set; a lost acknowledgement permits
   replaying the same revision. Closing a view permanently retires its token
   and supersedes pending updates; a late close cannot clear a replacement view
   or an accepted save. On renderer reload, window destruction or terminal
   transport failure the host reports connection loss to Core. Core expires a
   view whose renewal is missing for `TIMELINE_DEMAND_VIEW_EXPIRY`, which also
   covers a lost close, and retires views on generation change and logout.
   Expiry, connection loss, generation change and logout release the view's
   grants exactly as a close does. After expiry or reconnection the renderer
   opens a fresh view and sends a full set.

Media source and cache invalidation:

1. Core state and command routing separate the **automatic preview** from the
   **original** before file pins are shortened, on the replace-demand
   operation. Core selects
   the rendition; the original is not used when a thumbnail rendition exists.
   An inline image of a plaintext source uses the server
   `Thumbnail { 800, 600 }`, except PNG and lossless WebP, which stay
   original so text screenshots are not degraded; an encrypted image (PNG and
   lossless WebP included) uses its
   `thumbnail_file` when that file's long edge is at least 800 px, and the
   original otherwise. Animated images (GIF, animated WebP, APNG) and
   stickers use the original, and so does an image whose thumbnail fails or
   exceeds `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`: the slot's consumers move to the
   original-derived rendition and the slot stays pending rather than
   becoming a placeholder. A non-image (video poster, file thumbnail) never
   falls back to its original. A reply quote uses the 480x360 thumbnail (an
   encrypted `thumbnail_file` of at least 480 px long edge) with the same
   original fallback; a lossless still image is quoted through the
   thumbnail. The original-derived inline and quote renditions are their own
   rendition-scoped cache entries: the original kept for a viewer or save is
   never reused for them and never overwritten.
2. Stale `Ready` references are withdrawn or revalidated across every
   projection, including download and quote state. Access is preserved across
   handoff (Core demand rule 2) and during active range reads.
3. Bytes are protected as well as completion events. Cache entries are
   immutable and version-specific, reached through opaque handles or equivalent
   synchronization. Hits, staging, publication and deletion are scoped by
   account, source version and rendition, and validation and publication are
   serialized against invalidation. A stale writer may discard only its own
   staging files. Invalidation withdraws `Ready` references and retires the
   version's cache entries in the same serialized step, so a later demand or
   cache lookup for that version misses, and a row or explicit open naming it
   is refused (Core demand rule 2) rather than starting a new original acquisition.
   Handles opened before the invalidation keep reading the bytes they already
   hold. That is retained access, distinct from a new acquisition: a save
   accepted afterwards from such a handle starts no original acquisition of
   the invalidated version but takes its own hold on the original that handle
   already acquired, released by the save's own close and kept when the
   handle closes; a handle whose original is still pending holds no bytes, so
   its save is refused until the original settles. The retired entry is
   reclaimed after its last hold. A version the ledger knows when its source
   is invalidated (cached, demanded, running or retiring work, or named by a
   grant or handle) is never admitted again in the session (a new
   consumer of it settles `Invalidated` with no writer), so a retired entry is
   never replaced while a holder reads it, a retiring writer is never joined
   by a new one, and the last holder keeps byte identity until it releases. Eviction never
   reclaims an entry that a live grant or handle pins. Redaction, loss of authorization and logout take
   precedence over reuse. An unverifiable version is a miss. Legacy ref
   handling, resolver validation and eviction are written into this section
   before the on-disk format changes.
4. The current post-write disk budget, with its age and lease exceptions, and
   its expiring platform leases are not a per-row memory budget and not a cap:
   they bound only unpinned retained disk entries, after the fact. The same
   pass reaps the ledger's version-specific cache index through
   `evict_unpinned`, so index entries no grant or handle pins do not
   accumulate over history. File holds
   protect disk access only; neither measures JS or graphics memory. Pinned
   display bytes have their own cap in Bounds.
5. Platform media-cache leases (#2509, #2605) protect a managed download
   for an external reader the timeline cannot see (the `Save` dialog, the
   viewer/player hold). `hold_downloaded_media` acquires one under the
   account tab's current session epoch (the runtime's
   `session_disclosure_epoch`), `renew_downloaded_media_lease` renews it and
   `release_downloaded_media` releases it; both name the account tab, and a
   lease of another tab or of an earlier session of the same tab can be
   neither renewed nor released. At most `MEDIA_CACHE_LEASE_MAX_COUNT` (64)
   live leases exist per process: expired leases are reclaimed first, and
   the 65th live acquisition is refused with the typed `lease_capacity`
   error without evicting any of the 64. A live reader renews on the
   `MEDIA_CACHE_LEASE_RENEW_INTERVAL` (10 min) heartbeat; a lease expires
   `MEDIA_CACHE_LEASE_MAX_AGE` (30 min) after its acquisition or last
   accepted renewal, on monotonic time, even without further writes. A
   refused renewal fails closed in the renderer: the reader holds the file
   again, and a file that is gone is reported missing. The session epoch
   changes on logout, disconnect, an account switch or a lock, and the
   runtime then releases every lease of the previous epoch at once; removing
   an account tab, replacing tabs on restore, shutdown and a WebView
   (re)load (a lost renderer) release them too, so expiry is only the
   backstop. A native copy in progress holds its own pin on the managed
   cache path (and its canonical path when it differs) until the copy
   settles.

Bounds:

1. No display media is requested for a quote, reply or row that is not
   visible. Thumbnail and preview requests come only from the demanded slot
   set, never from iterating the resident projection or the mounted slice.
2. Every renderer-side structure that survives a scroll is either bounded by
   current owners (it shrinks when they leave) or capped by a fixed entry count.
   The row-height cache keeps its existing cap of
   `TIMELINE_ROW_HEIGHT_CACHE_MAX_ENTRIES` (4,096) entries and stores numbers
   and compact freshness facts, not item objects. Request, diagnostic and
   bookkeeping sets are owner-bound; none accumulates event IDs over history.
3. Named limits. Each is a constant in code with the initial value below;
   stage 3 of #2545 defines it and adds its boundary test (Observable
   invariant 10). A change to a value updates this table.

   | Constant | Initial value | Scope | Admission at saturation |
   | --- | --- | --- | --- |
   | `TIMELINE_DEMAND_VIEWS_MAX` | 8 | Live views per renderer connection (and at most one per pane, `DisplaySurface` and `TimelineKey`: a pane's timeline view and gallery view on the same room are two views and both count) | The next open is rejected with a typed capacity error; Core never retires a live view to make room (renderer rule 7). |
   | `TIMELINE_DEMAND_SET_ENTRIES_MAX` | 256 | Entries per replacement set; one in flight and one pending per view | The renderer caps its demanded set; a larger set is rejected and the view's accepted set becomes empty (Core demand rule 3). A newer set overwrites the pending one. |
   | `DISPLAY_TASKS_ACTIVE_MAX` | 6 | Running display tasks per account (not cancelled, not settled) | No new task starts; its demand stays deferred. |
   | `DISPLAY_TASKS_UNSETTLED_MAX` | 16 | Started and not yet settled display tasks per account, active and retiring together; this is the retiring cap | No new task starts; its demand stays deferred. Cancellation never waits. |
   | `DISPLAY_PREVIEW_ENTRY_MAX_BYTES` | 4 MiB | One generated thumbnail or bounded preview rendition (disk entry, or in-memory read of it); original-derived inline and quote renditions are not capped by it | A larger generated result is refused (`TooLarge`): an inline image or quote falls back to its original-derived rendition (Media source rule 1); any other slot settles to `Empty` with the capacity placeholder and an explicit open. |
   | `DISPLAY_PINNED_BYTES_MAX` | 256 MiB | Disk bytes per account pinned by live display grants and by reservations of active tasks (an original-derived task reserves the declared `info.size`, 4 MiB when unknown) | No new task starts and no cache hit is pinned; its demand stays deferred. A single entry larger than the cap is admitted only when nothing else is pinned. |
   | `PDF_THUMBNAIL_JOB_RESERVED_BYTES` | 16 MiB | Renderer payload reserved by one PDF thumbnail job, charged when the job starts (before it loads the document) and held through cancellation until it settles: the PDF source (at most the existing auto-thumbnail source cap `PDF_AUTO_THUMBNAIL_MAX_BYTES`, 8 MiB) plus the thumbnail canvas backing store, whose size the job caps to the remainder | A larger PDF is not loaded automatically: its slot settles to `Empty` with the capacity placeholder and an explicit open. The next queued job does not start while a reservation is held. |
   | `TIMELINE_DEMAND_VIEW_EXPIRY` | 60 s | Missing renewal before Core expires a view | The view is retired as on close. |

   Task accounting. A display task is any Core fetch, read or rendition job
   started for row display, whichever path demanded it (replace demand,
   `DownloadMedia` for an inline slot, `RequestReplyQuoteThumbnail`, the avatar
   bridge, link-preview images). Viewer, player and save handles are not
   display tasks. A task may start only when active tasks are below
   `DISPLAY_TASKS_ACTIVE_MAX` and unsettled tasks (active plus retiring) are
   below `DISPLAY_TASKS_UNSETTLED_MAX`; the start reserves one unsettled place,
   held until the task settles. Retiring tasks are therefore always at most
   `DISPLAY_TASKS_UNSETTLED_MAX`, even when every active task, cancellable or
   not, is cancelled in one step by exits, closes or expiry, and no exit,
   close or acknowledgement ever waits for a retiring place.

   Byte accounting, kept separately:

   - *Pinned disk bytes*: a started task reserves
     `DISPLAY_PREVIEW_ENTRY_MAX_BYTES` (a generated rendition) or the
     original's declared `info.size` (an original-derived rendition; 4 MiB
     when unknown) against `DISPLAY_PINNED_BYTES_MAX` until it publishes
     (then the reservation is returned and the actual size is admitted like
     a cache hit: held while a grant pins the entry, or, if it does not fit,
     the slot stays pending until the entry is pinned in its turn) or settles
     (then the reservation is returned). A cache hit pins its entry's actual
     size. An entry pinned by several grants counts once. A reservation or hit
     that does not fit stays deferred, except that one entry larger than the
     cap is admitted when nothing else is pinned.
   - *Unpinned retained disk bytes*: governed only by the existing post-write
     disk budget (Media source rule 4), which is a target, not a cap; this
     contract claims no cap for them and does not count them as live
     resources.
   - *Core in-memory preview bytes*: a read that materializes preview bytes
     in Core memory is a display task, so generated renditions hold at most
     `DISPLAY_TASKS_UNSETTLED_MAX` × `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`. An
     original-derived rendition is not materialized whole in Core memory; it
     is written to its staging file, and its bytes are bounded by its pinned
     reservation.
   - *Renderer payload bytes* (data URLs, Blob URLs, renderable thumbnail
     cache): the renderable thumbnail caps (256 entries, 8 MiB avatars, 32 MiB
     link-preview images, 16 MiB image-pack images, each with its per-entry
     cap) for cached thumbnails, plus at most one per-entry-capped payload per
     attached slot, plus one `MAX_TEXT_PREVIEW_BYTES` reservation per
     unsettled renderer text read (running or aborted, until it settles; see
     the table below), plus one `PDF_THUMBNAIL_JOB_RESERVED_BYTES` reservation
     for the renderer PDF thumbnail job that is running or cancelled and not
     yet settled (at most one per renderer connection, because each
     connection's serial queue starts the next job only after the previous one
     settles; queued jobs hold no bytes and no reservation). Insertion into a renderable thumbnail cache evicts the least
     recently used entry without a live consumer; if every entry has one, the
     new entry is refused and its slot settles to `Empty` with the capacity
     placeholder, and it is not refetched until its demand changes.

   Which limit covers each path:

   | Path | Running | Queued or deferred | Settling | Bytes |
   | --- | --- | --- | --- | --- |
   | Replace-demand entries | `DISPLAY_TASKS_ACTIVE_MAX` | Installed sets only: at most `TIMELINE_DEMAND_VIEWS_MAX` × `TIMELINE_DEMAND_SET_ENTRIES_MAX` per connection; Core keeps no queue entry without an installed grant | `DISPLAY_TASKS_UNSETTLED_MAX` | Pinned, Core in-memory |
   | Renderer text preview read | At most one *unsettled* read (running, or aborted but not yet settled) per file-preview slot, keyed by the slot identity (`TimelineKey`, event ID, slot) and not by row instance or view instance, so a remount or a reopened view does not open a second place; at most `TIMELINE_DEMAND_SET_ENTRIES_MAX` unsettled reads per view; and at most `TIMELINE_DEMAND_VIEWS_MAX` × `TIMELINE_DEMAND_SET_ENTRIES_MAX` unsettled reads per renderer connection, a counter that also includes reads started by retired views, by a view superseded by a replacement view, and by unmounted rows until they settle, so a replacement view's new reads share the ceiling with the superseded view's reads still settling | A `Pending` slot whose read cannot start under any of these limits waits in `Pending` with no read; it starts when the slot's previous read settles or a per-view or per-connection place frees, and is dropped if the slot leaves `Pending` first | Aborted at the exit edge (including view retirement and unmount) but counted against every limit it was admitted under until its IPC promise settles; the settled result is discarded unless its attachment ID is current | Each unsettled read reserves `MAX_TEXT_PREVIEW_BYTES` (256 KiB, enforced by the bounded UTF-8 reader) of renderer payload from start until settlement; once attached, the text is the slot's one per-entry-capped payload |
   | Renderer PDF thumbnail job | 1 (serial queue, one per renderer connection) | At most one queued job per demanded PDF slot in `Pending`, keyed by slot identity, so at most `TIMELINE_DEMAND_SET_ENTRIES_MAX` per view and `TIMELINE_DEMAND_VIEWS_MAX` × `TIMELINE_DEMAND_SET_ENTRIES_MAX` per connection; removed from the queue at the slot's exit edge, including view retirement and unmount | At most 1 (the cancelled running job, from any view including a retired or superseded one; running and settling together are at most 1, because the next starts only after it settles) | One `PDF_THUMBNAIL_JOB_RESERVED_BYTES` reservation of renderer payload, charged when the job starts (before it loads the document) and held through cancellation until it settles, then returned; queued jobs reserve nothing; once attached, the thumbnail is the slot's one per-entry-capped payload |
   | Viewer, player, save handle | One handle per open viewer or player selection plus one per accepted save; not a display task, so outside the display counters | None in this contract | Late acquisition released on arrival | Own pins, outside `DISPLAY_PINNED_BYTES_MAX`; this contract claims no cap on them beyond that handle count |

   Account-wide order. When a task place or pinned-byte headroom frees, Core
   starts the next deferred entry in one account-wide order: views in
   descending order of the acceptance time of their latest accepted revision
   (ties by view instance), taking one entry per view per pass; within a view,
   the entry order of its latest accepted revision. A pass continues across admissions: Core records which queues had
   their turn in the current pass, and when a place frees the next start
   comes from the first queue, in the current order, that has not had its
   turn; the pass ends (and the next starts at the newest view) once no
   queue that has not had its turn has deferred work. A revision that moves a
   view therefore neither gives it a second turn nor costs it the one it is
   owed, and a view never takes a second entry before every other queue with
   deferred work had its turn. In its turn a queue takes its first deferred
   entry not already taken by an earlier turn, so work shared with an earlier
   queue never costs a queue its turn and the order is the same whether
   places free one at a time or several at once. The order is deterministic
   so tests can assert it. Acknowledgement
   never waits for capacity.

   Each shared cache has a fixed bound; the bound, not scroll history, decides
   its size after the scroll settles.
4. Without a separate bounded prefetch budget, attached slots ⊆ admitted ⊆
   demanded ⊆ visible, so renderer-side Blob URLs and data URLs are bounded by
   the visible slot count times the per-entry cap.

Observable invariants. Stages 3 to 5 of #2545 prove these at each settled
checkpoint (after the committed revision, Core acknowledgement and pending
completions have settled), using the measured-viewport reproduction from #2548
and the e2e cleanup and retention specs:

1. **Visible-only demand.** Demanded slots equal the visible slots capped at
   `TIMELINE_DEMAND_SET_ENTRIES_MAX` in viewport order; Core grants exist only
   for demanded slots of installed sets; admitted ⊆ demanded and attached ⊆
   admitted; every visible slot that is not attached shows a same-size
   placeholder. Quotes outside the visible range have no thumbnail request;
   two visible replies quoting the same image cause one shared request with
   two consumers only when both quoting slots are demanded. A visible quoting
   slot excluded by the `TIMELINE_DEMAND_SET_ENTRIES_MAX` cap is not a
   consumer and issues no request, so if only one of the two is demanded the
   shared request has one consumer.
2. **Release on viewport exit.** A slot that leaves the viewport while its row
   stays mounted has no attached source within the same settled checkpoint, its
   placeholder keeps the committed size, and the release happens whether or not
   the mounted range changed.
3. **Shared release.** When the last visible consumer of a shared image leaves,
   Core holds no grant for it. An open viewer still has its own handle, and
   closing the viewer releases it, including a late acquisition; an accepted
   save started from the viewer still completes.
4. **Instance teardown.** Rows that leave overscan leave no DOM nodes, element
   refs, observers, listeners, timers, animation frames or scheduled callbacks
   for those instances, verified before global teardown.
5. **No stale reattachment.** After exit and re-entry, including before
   acknowledgement, a completion for an earlier attachment ID attaches nothing;
   the returning row issues a fresh demand, and a validated cache hit may
   satisfy it.
6. **Scroll independence.** At a fixed viewport size, scrolling through 100,
   1,000 or 10,000 distinct synthetic rows and returning to the same viewport
   keeps every resource within the Bounds limits and leaves the counts of live
   grants, jobs, DOM targets, Blob URLs and bytes, players, scheduled work,
   pinned file bytes and cache bytes equal to those of the current consumers
   plus the fixed cache bounds, independent of the distance scrolled. Resident
   DTOs are counted separately from mounted and visible rows, and after
   projection eviction no item is retained solely by a height cache,
   diagnostic set or callback.
7. **No global step.** None of the above needs a room change, WebView reset,
   forced garbage collection or purge.
8. **Unchanged behavior.** Anchoring, pagination, focus, input, IME and
   drafts behave as before.
9. **Ownership proof (normative, the #2545 matrix).** Each case below is a
   required test; after settlement every retired owner (slot, row instance,
   view, connection, session, handle) has zero live grants, exclusive jobs,
   pins and callbacks, and shared work survives exactly while a consumer
   needs it:
   - late success and late failure after exit; cancellation; duplicate and
     reordered replacements; exit and re-entry before acknowledgement
     (`A → empty → A`); remount into a new instance;
   - a capped replacement that pushes a still-visible `Attached` slot out of
     the demanded set (detached, ID invalidated, `Empty`, then `Pending` under
     a fresh ID when room returns); an oversize rejection with more visible
     slots than the cap (only the capped set returns to `Pending`); rapid
     exit and re-entry of a file-preview slot whose aborted text read has not
     settled (no second read for the slot, unsettled reads and their
     reserved bytes within the Bounds limits);
   - source replacement while visible and while hidden; redaction; no stale
     `Ready` reference in any projection; a fresh demand after eviction; the
     original unchanged by preview handling;
   - handoff: open from a visible row then scroll it out (viewer keeps
     access, row holds no grant); the exit-wins order of Core demand rule 2;
     an open that reports `unavailable`; save during viewer close;
   - a lost close: the view expires after `TIMELINE_DEMAND_VIEW_EXPIRY` and
     its grants, jobs and pins are released; a late close does not clear a
     replacement view or an accepted save;
   - concurrent panes on the same and different `TimelineKey`s, session
     change and logout, transport loss and renderer reload, each while other
     views stay live and keep their grants;
   - paused writer: pause an old disk writer, edit the source, publish the
     replacement, then resume the old writer while an authorized save reads
     the prior version. Assert both byte identities (the save reads the
     prior version's bytes, new readers get the replacement's), that the
     resumed writer discards only its own staging files, and that neither
     its late cleanup nor eviction under cache pressure invalidates the
     authorized reader.
10. **Limits at their boundary.** For each constant of Bounds item 3: the
    admission that reaches the limit succeeds, and the next attempted
    admission behaves as the table says. This includes saturation with
    `DISPLAY_TASKS_ACTIVE_MAX` active tasks (cancellable and
    non-cancellable) and retiring tasks already present, followed by
    simultaneous exits and a view close in one step: every grant is released
    and acknowledged without waiting, retiring work never exceeds
    `DISPLAY_TASKS_UNSETTLED_MAX`, and deferred demand starts in the
    account-wide order as tasks settle. It also includes a steady viewport
    with more than `TIMELINE_DEMAND_SET_ENTRIES_MAX` visible slots, where
    departed slots hold no grant or pin after the next checkpoint, including
    after an injected oversized set, after which no slot of that view stays
    attached without a live grant and the capped set restores demand
    (renderer rule 7).

WebKit's reclamation of decoded pixels and graphics buffers is outside these
invariants; #2531 measures it.

## Files View (Attachment Browser)

The files view is a Rust-owned attachment browser. `AppState.files_view` is the
reducer state machine; React may render the snapshot and dispatch typed open,
close, refresh, and selection commands, but it must not build attachment queries,
parse media event content, or maintain local browser state.

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Loading: FilesViewOpened [Ready session] / resolve scope
    Loading --> Open: FilesViewQuerySucceeded [matching request_id]
    Loading --> Failed: FilesViewQueryFailed [matching request_id]
    Open --> Loading: FilesViewQueryRequested [Ready session] / refresh
    Failed --> Loading: FilesViewQueryRequested [Ready session] / retry
    Open --> Open: FilesViewSelectionChanged
    Closed --> Closed: FilesViewClosed
    Loading --> Closed: FilesViewClosed
    Open --> Closed: FilesViewClosed
    Failed --> Closed: FilesViewClosed
    Loading --> Closed: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
    Open --> Closed: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
    Failed --> Closed: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
```

- `FilesViewState` is one of `Closed`, `Loading { request_id, scope, filter, sort }`,
  `Open { request_id, scope, filter, sort, items, selected_event_id }`, or
  `Failed { request_id, scope, filter, sort, message }`. `selected_event_id`
  identifies the currently selected attachment result by Matrix event id.
- `FilesViewOpened { request_id, scope, filter, sort }` is accepted only for a
  Ready session. It resolves the requested `FilesViewScope` into an
  `AttachmentScope` and enters `Loading`.
- `FilesViewQueryRequested { request_id, scope, filter, sort }` is accepted only
  for a Ready session. It allows refreshing or retrying an existing view and
  re-enters `Loading`.
- `FilesViewQuerySucceeded { request_id, items }` and
  `FilesViewQueryFailed { request_id, message }` settle only the matching
  in-flight `request_id` while the state is `Loading`. Stale successes, stale
  failures, duplicate completions, and completions when no query is in flight
  are ignored.
- Before a Files success, SearchActor obtains SDK redaction and target-scoped
  replacement-validity proofs, then retries body-free attachment mutations under
  one bounded deadline. Invalid versions are selectively refused; missing/UTD
  events are unknown rather than invalid. Media roots are seeded before queued
  text provenance is consumed. Cache errors or deadline expiry preserve
  metadata/retry state and emit `FilesViewQueryFailed` plus the correlated
  `AttachmentsFailed` event. No resident row is returned on proof failure.
- `FilesViewSelectionChanged { event_id }` updates `selected_event_id` only when
  the view is `Open`. Equal updates are a no-op. Selection changes when the view
  is `Closed`, `Loading`, or `Failed` are ignored.
- `FilesViewClosed` resets any non-`Closed` state to `Closed`. Closing an already
  closed view is a no-op.
- Logout, lock, account switch, and session clearing reset `files_view` to
  `Closed` and emit `FilesViewChanged` when it was not already closed.
- Scope resolution is reducer-owned. `FilesViewScope::Room { room_id }` maps
  directly to `AttachmentScope::Room`. `FilesViewScope::Space { space_id }`
  resolves to `AttachmentScope::Space` by looking up the current space's
  `child_room_ids` in `AppState.spaces`; an unknown space resolves with an empty
  child list. `FilesViewScope::Account` maps to `AttachmentScope::Account`.
- Attachment results are Rust-projected `AttachmentResult` DTOs. Each result
  carries the event id, sender, timestamp, kind, filename, mimetype, size, and
  safe source/thumbnail MXC metadata. React must not re-derive attachment
  presence or metadata from timeline DOM or Matrix event content.
- Filenames are visible/private UI content. Debug output, logs, QA tokens, and
  snapshots must redact filenames and MXC URIs; the reducer `Debug` impl already
  hides them.

## History Export

`AppState.history_export` is the Rust-owned state machine for exporting a
room, or every joined non-DM room of a Space, into an archive folder: HTML
pages, Element's chat-export `messages.json`, the lossless `events.jsonl`,
and the rooms' attachments (spec:
`docs/superpowers/specs/2026-09-25-history-export-archive-design.md`).
React may render the state and dispatch typed export, stop, and retry
commands; it must not page history, select rooms, download attachments,
build files, decide resume, or decide whether an export succeeded.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Preparing: HistoryExportRequested [Ready, known room or Space, valid range]
    Completed --> Preparing: HistoryExportRequested [same guard]
    Stopped --> Preparing: HistoryExportRequested [same guard]
    Failed --> Preparing: HistoryExportRequested [same guard]
    Completed --> Preparing: HistoryExportRetryRequested [Ready, matching target]
    Stopped --> Preparing: HistoryExportRetryRequested [Ready, matching target]
    Failed --> Preparing: HistoryExportRetryRequested [Ready, matching target]
    Preparing --> Preparing: HistoryExportStopRequested [matching request_id, not yet requested]
    Preparing --> Running: HistoryExportPrepared [matching request_id]
    Preparing --> Stopped: HistoryExportStopped [matching request_id]
    Preparing --> Failed: HistoryExportFailed [matching request_id]
    Running --> Running: HistoryExportRoomProgressed [matching request_id, known unsettled room, phase not backward, changed]
    Running --> Running: HistoryExportRoomSettled [matching request_id, known unsettled room, Completed or Failed]
    Running --> Running: HistoryExportStopRequested [matching request_id, not yet requested]
    Running --> Completed: HistoryExportCompleted [matching request_id]
    Running --> Stopped: HistoryExportStopped [matching request_id]
    Running --> Failed: HistoryExportFailed [matching request_id]
    Preparing --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/session gate
    Running --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/session gate
    Completed --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/session gate
    Stopped --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/session gate
    Failed --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/session gate
```

Each room of a `Running` export has its own phase, which only moves forward:

```mermaid
stateDiagram-v2
    [*] --> Pending
    [*] --> Skipped: not joined (listed by Core, never exported)
    [*] --> Completed: completed by an earlier run of this folder
    Pending --> Fetching
    Fetching --> Attachments
    Attachments --> Rendering
    Rendering --> Completed: HistoryExportRoomSettled
    Fetching --> Failed: HistoryExportRoomSettled
    Attachments --> Failed: HistoryExportRoomSettled
    Rendering --> Failed: HistoryExportRoomSettled
```

- `HistoryExportState` is `Idle`, `Preparing { request_id, scope, range,
  stop_requested }`, `Running { request_id, scope, range, rooms,
  stop_requested }`, `Completed`/`Stopped { request_id, scope, range, rooms }`,
  or `Failed { request_id, scope, range, rooms, failure_kind }`.
  `HistoryExportScope` is `Room { room_id }` or `Space { space_id }`.
- Each `HistoryExportRoom` carries `room_id`, `display_name`, `phase`,
  private-data-free `counts` (fetched, exported, and undecryptable events;
  attachment total, done, and failed), and a skip reason or failure kind.
  `display_name` is a deliberate exception to "ids and counts only": rooms the
  account has not joined are absent from `AppState.rooms`, and the progress
  list must name them. It is redacted from `Debug` output like the ids.
- `HistoryExportRange` is `AllAvailable` or `Period { start_ms,
  end_exclusive_ms, time_zone }`. The platform adapter resolves the civil
  start and end dates in the named IANA time zone: `start_ms` is 00:00 of the
  start day and `end_exclusive_ms` is 00:00 of the day after the end day. Rust
  rejects an empty period or a missing time zone, and includes an event exactly
  when `start_ms <= origin_server_ts < end_exclusive_ms`.
- Start guard: `HistoryExportRequested` needs a Ready session, the room in
  `AppState.rooms` or the Space in `AppState.spaces`, a valid range, and no
  export in `Preparing` or `Running`. A rejected request leaves the state
  unchanged; the runtime settles the command with
  `OperationFailed { RoomOperationFailed }` and releases the directory
  registration. A settled export is replaced by the next accepted request.
- Retry guard: `HistoryExportRetryRequested { target_request_id }` needs a
  Ready session and a settled state whose `request_id` is the target. It keeps
  the scope and range. The account actor resumes the folder the target
  resolved; if it never resolved one, the retry fails as
  `DestinationUnavailable`.
- Commands: `AccountCommand::ExportHistory` projects `HistoryExportRequested`;
  `StopHistoryExport { target_request_id }` projects
  `HistoryExportStopRequested`; `RetryHistoryExport { target_request_id }`
  projects `HistoryExportRetryRequested`. `ExportHistory` and
  `RetryHistoryExport` reach the account actor only when their projection was
  accepted. Only the account actor produces `Prepared`, room progress, room
  settlements, and the terminal action.
- Stop is cooperative. The task checks the stop request between history pages
  and attachments and races it against an in-flight download; it then removes
  the interrupted room's `.partial` folder, rewrites the manifest and the
  table of contents, and settles `HistoryExportStopped`. A stop for a request
  that is not the actor's active export settles as
  `OperationFailed { RoomOperationFailed(NotFound) }`.
- Room progress is best effort (a full action channel drops it) and throttled
  during attachments to one update per 250 ms or per 10 files, with the last
  file always reported. `Prepared`, room settlements, and the terminal action
  are always delivered. Stale request ids, unknown rooms, backward phases,
  duplicate counts, and progress that would settle a room are ignored. A room
  settles once; the first terminal action for the active request is final.
- Session teardown aborts and awaits the export task and forgets the retry
  target. Logout, lock, account switch, and every other transition through
  `clear_session_views` reset the slice to `Idle` and emit
  `HistoryExportChanged` when it was not already idle. The folder's manifest
  remains, so starting an export on it later resumes it.
- Folder and resume: the chosen directory is a native artifact registered by
  the platform adapter for the exact request. When it contains
  `koushi-export.json` it is the export folder; otherwise Core creates a new
  `<stem> - Export <local date>` folder inside it, adding ` (2)`, ` (3)`, …
  when the name is taken. Choosing a parent never resumes an existing export.
  A manifest of another scope, range, format, or version, or one whose room
  folder is not a single plain name, fails the export as `ManifestMismatch`
  without touching the folder.
  On a matching manifest, completed rooms are kept, rooms that newly joined the
  Space are added, and every other target room is redone. Each room is built
  in `rooms/.<folder>.partial/` and renamed into place only when every stage
  succeeded; leftover `.partial` folders are removed at the start of a run.
- Room selection: a Space export walks joined subspaces breadth-first with a
  visited set, exports joined non-DM rooms, and lists unjoined rooms and
  subspaces as `Skipped { NotJoined }`. A subspace whose children cannot be
  read is left out; an unreadable root Space fails the export.
- Failures: a room whose history cannot be fetched settles `Failed` and the
  export continues. A write the room's own names or files cannot make (the
  filesystem rejects a name, a folder vanished) settles that room
  `Failed { Write }` and the export continues. A full disk fails the export as
  `NoSpace`, and a denied folder or any other write failure outside a room as
  `Write`; completed rooms remain. Room folder and attachment names are capped
  at 120 characters and 150 UTF-8 bytes. A failed attachment
  download (after three attempts for transient errors) is recorded in the
  room's `attachments.json` and page, and does not fail the room.
- History windows are unchanged from #59/#988: a full export reads every event
  the account can read; a period export reads a window bounded by a 24-hour
  margin around the period, seeking with `timestamp_to_event` when the server
  supports it. An in-range event displaced from its neighbours by more than
  the margin is omitted. `messages.json` keeps Element's renderer filter and
  carries no Koushi-specific fields; `events.jsonl` holds every distinct
  in-range event before that filter.
- Paths, file names, message content, labels, and the folder stem never enter
  commands' `Debug` output, state, events, or logs.

## Timeline Formatted Message Projection

Received Matrix `formatted_body` is a Rust-owned security projection. The
timeline actor extracts SDK `FormattedBody` from text, notice, emote, and
caption-capable media message content, accepts only Matrix HTML format, and
sanitizes it before exposing it through `TimelineItem.formatted`.

- Matrix message type display is Rust-owned. The timeline projection sets
  `TimelineItem.message_kind` to `text`, `emote`, or `notice`; React may map
  that value to CSS/markup only and must not infer msgtype from body text.
- `TimelineItem.formatted` carries a safe render contract: sanitized HTML,
  plain text derived from that sanitized tree, and extracted code-block metadata
  (`language` plus code body). The plain text concatenates the sanitized text
  nodes without block separators, and every projected offset (spoilers, link
  ranges) addresses that text. Clickable URL ranges are detected with block
  boundaries (`p`, `li`, `br`, and the other block elements) preserved and then
  mapped back onto it, so a bare URL at the end of one item cannot swallow the
  next item's first word (#1596).
- Spoiler semantics are Rust-owned. Plain `||spoiler||` fallback text is
  normalized to display text plus `TimelineItem.spoiler_spans`; sanitized
  Matrix HTML `<span data-mx-spoiler>` is preserved as a reveal affordance and
  also projected to spoiler spans. Span offsets are UTF-16 string offsets over
  `TimelineItem.body` when formatted content is absent, and over
  `TimelineItem.formatted.plain_text` when formatted content is present.
- Unsafe tags, unsafe attributes, unsafe URL schemes, and script/style contents
  are removed in Rust. React must never render server `formatted_body` directly
  or re-run ad hoc sanitization as product logic.
- Plain `TimelineItem.body` remains the fallback when formatted content is
  absent, empty after sanitization, unsupported, or invalid.
- Code-block line wrapping is controlled by Rust-owned
  `SettingsValues.display.code_block_wrap`, defaulting to `true` and persisted
  through the settings store. GUI code may map the snapshot value to CSS only;
  it must not keep a separate wrap preference.
- Redacted-event visibility is controlled by Rust-owned
  `SettingsValues.display.hide_redacted`, defaulting to `false` (opt-in; #2166)
  and persisted through the settings store. Settings schema 5 resets the
  `true` that older builds wrote as their default, once. Redacted events remain in timeline state; Rust
  projection marks redacted timeline DTOs with `TimelineItem.is_hidden` when
  the preference is enabled. React omits rows only from that DTO flag and must
  not filter redacted events from a local preference. `DisplayPolicyUpdated`
  reprojects already-loaded rows without removing non-redacted items.
- Exactly one Rust policy decides whether a timeline row is visible (#1110).
  It combines three reasons: deliberate content suppression (a bodyless
  technical, moderation, or unsupported state event), the ignored-sender
  reason, and the `hide_redacted` preference. Every reason is derived from
  current content and viewer state, never from a previously projected
  `is_hidden`, so redaction toggles and ignore/unignore stay reversible and no
  reason is lost while another is recomputed. The timeline actor owns the
  decision: when the ignored set or the redaction preference changes it
  recomputes the canonical rows and publishes the changed ones as ordinary
  `ItemsUpdated` diffs. `DisplayPolicyUpdated` is an acknowledgement of the
  stored preference, not a request for the renderer to recompute visibility.
  The same policy sizes the bounded display projection, so a row that renders
  nothing never consumes a displayed-row slot.
  The policy applies to SDK event rows only. Synthetic display rows, such as
  the not-visible or pending thread-root slot that carries a reply chip, are
  not content and are never content-suppressed, neither by the actor nor by
  the consumer export (#1141).
- The React timeline renderer is a presentation adapter over this DTO. It may
  map sanitized tags into React nodes, attach copy-code controls using the
  Rust-provided code-block body, and highlight search terms over rendered text.
  It must not decide Matrix HTML safety or render server `formatted_body`
  directly.
- The presentation adapter follows HTML whitespace semantics: source newlines
  collapse as ordinary whitespace and never synthesize `br`; only an explicit
  sanitized `br` renders a line break. Whitespace-only list children are
  omitted, inline sibling spacing and code/pre content are preserved, and
  pretty-printed and minified equivalent markup must produce equivalent compact
  layout. This normalization happens after Rust-owned UTF-16 link/spoiler range
  projection and must not shift those range inputs.

## Derived timeline projections (#2795)

These projections are derived, never product truth. Product state remains the
committed canonical timeline, the timeline generation fence and the bounded
thread-root/quote ledgers.

- **Ownership and lifetime.** One `PreviewProjectionCache`,
  `RoomThreadActivityIndex` and `QuoteDependencyIndex` belong to one timeline
  actor (the thread-unread signature/sender map belongs to the shared
  `ThreadRootProjectionService` and is cleared for a room on confirmed leave).
  Entries are bounded by the existing cache constants; the last consumer is the
  owning actor or room clear, which releases them with the actor. No derived
  plaintext is persisted or crosses accounts.
- **Invalidation inputs.** A preview entry is valid for `(event id, content
  revision)` over body, formatted body, spoiler spans, mentions and media
  filename. Root activity depends on the committed batch's replaced/added rows
  and the canonical root set; quote dependents depend on committed quote-target
  edges and ledger settlements; thread unread depends on the room-side summary
  signature, latest sender, stored attention and targeted root identity. Local
  quote overlay updates its dependency entry when a row changes.
- **Demand and coalescing.** Activity rows and thread activity compute the
  preview once at first demand and reuse it across consumers. A hidden Activity
  pane and unrelated batches do no preview parsing for unchanged events; a
  targeted thread read reads one root's SDK cache; a scheduled recheck reads
  only outstanding roots. MCP Recent reads use the same projection and its
  own immutable pagination scope, not a second projection path.
- **Hidden account.** `AccountVisibility` has two states. `Shown → Hidden` (the
  tab of another account is selected) stops the actor from starting automatic
  fetches; triggers go on being recorded. `Hidden → Shown` starts the deferred
  live-tail refresh unless it was cancelled meanwhile, then the pending gap
  inspection, then a held topology snapshot, and releases the waiting quote and
  thread lookups. Selecting a third account keeps `Hidden`; clearing the
  selection at shutdown is no transition. Which work waits is listed under
  [Account demand](overview.md#demand-driven-timeline-projections-2795).
- **Always-on bookkeeping.** Position publication is skipped when a batch only
  changes metadata outside the position index (same event identity, text byte
  totals, readability, redaction and thread root). Undecryptable-event evidence
  updates by event identity from the diff stream; removals request a rebuild
  only while UTD evidence exists, and resets/recovery snapshots rebuild it. The
  no-premature-recovery-close rule across gaps is unchanged.
- **Receipts and reducer projections.** Compact live receipt summaries read the
  maintained per-endpoint reader indexes: one endpoint yields its exact count
  and newest three readers without materializing the full set; a row with
  policy-hidden partners merges the involved endpoints by user once, excluding
  own and ignored readers, while the paged popover keeps its revision-bound
  union. A draft-store revision token changes only on a real draft mutation and
  drives persistence/lifecycle decisions without per-action clones or full
  comparisons; thread badge totals change by the affected root's delta and
  room-list replacement sums all roots once; the open scheduled-sends list
  recomposes only for actions that can change its inputs.
- **Failure, reset and reactivation.** A stale generation rejects the commit
  and neither mutates indexes nor publishes. Recovery/reset replaces the
  canonical window and rebuilds the indexes from the authoritative items,
  clears the preview cache and re-arms demand on the next read. Failed
  hydration/aggregate refreshes keep their existing bounded retry and terminal
  records; reactivation starts from the rebuilt state without replaying hidden
  frames. A renderer view reactivates by reading the current model and only
  notifying or reporting viewport demand for events that apply to its key.

## Profiles And Avatars

Profiles and avatars are Rust-owned account and room projections.
`AppState.profile.own` holds the current account display name and avatar,
`AppState.profile.users` holds the account-scoped per-user profile cache used by
timeline and profile surfaces; it is not evidence of membership in a room.
`AppState.profile.local_aliases` holds personal local display
aliases keyed by Matrix user id, and room/space/invite summaries carry their
own avatar DTOs.
Own-profile metadata refresh and matching profile-update completion preserve the
previous own avatar's thumbnail state only when the incoming avatar has the
same exact MXC and `NotRequested`. This includes in-flight and terminal states;
metadata refresh must not reset their request/deduplication lifetime. Explicit
incoming thumbnail state wins. A changed MXC starts its own lifetime and `None`
removes the avatar. Thumbnail state from another user's or room's copy must not
override the previous own avatar during this merge.
React renders these DTOs and dispatches typed profile commands only; it must not
query Matrix profiles, parse MXC URIs, upload avatar bytes outside the command
boundary, resolve personal aliases locally, or infer profile operation success
from component state.

```mermaid
stateDiagram-v2
    [*] --> Empty
    Empty --> Loaded: OwnProfileUpdated/UserProfilesUpdated
    Loaded --> Loaded: OwnProfileUpdated/UserProfilesUpdated
    Empty --> Updating: ProfileUpdateRequested
    Loaded --> Updating: ProfileUpdateRequested
    Updating --> Loaded: ProfileUpdateSucceeded [matching request_id]
    Updating --> Loaded: ProfileUpdateFailed [matching request_id]
    Empty --> Empty: LogoutRequested/LogoutFinished/SessionCleared
    Loaded --> Empty: LogoutRequested/LogoutFinished/SessionCleared
    Updating --> Empty: LogoutRequested/LogoutFinished/SessionCleared
```

```mermaid
stateDiagram-v2
    [*] --> AliasIdle
    AliasIdle --> AliasIdle: LocalUserAliasesLoaded
    AliasIdle --> AliasSaving: LocalUserAliasUpdateRequested
    AliasSaving --> AliasIdle: LocalUserAliasUpdateSucceeded [matching request_id]
    AliasSaving --> AliasIdle: LocalUserAliasUpdateFailed [matching request_id]
    AliasSaving --> AliasSaving: stale success/failure ignored
```

Room mention candidates are an independent bounded domain slice keyed
logically by `(room_id, surface)`, where `surface` is `main` or `thread`. Both
surfaces for one room may be demanded concurrently. Only SDK members proven to
have `join` or `invite` membership are eligible; account profile-cache presence
is never an eligibility signal.

```mermaid
stateDiagram-v2
    [*] --> Absent
    Absent --> Loading: QueryMentionCandidates / generation++
    Loading --> Complete: members_no_sync(ACTIVE) [members synced]
    Loading --> Partial: members_no_sync(ACTIVE) [members incomplete]
    Partial --> Refreshing: members(ACTIVE) refresh started
    Refreshing --> Complete: refresh succeeded [matching account/room/surface/request/query/generation]
    Refreshing --> Failed: refresh failed [matching account/room/surface/request/query/generation]
    Loading --> Loading: newer query / generation++
    Partial --> Loading: newer query / generation++
    Complete --> Loading: newer query or base-room membership update / generation++
    Failed --> Loading: newer query or base-room membership update / generation++
    Refreshing --> Refreshing: stale completion ignored
    Loading --> Absent: target eviction / logout / lock / account switch / session clear
    Partial --> Absent: target eviction / logout / lock / account switch / session clear
    Complete --> Absent: target eviction / logout / lock / account switch / session clear
    Failed --> Absent: target eviction / logout / lock / account switch / session clear
```

- The no-sync projection is fail-closed: `Loading`/`Partial` may contain only
  cached users already proven joined or invited. Knocked, left, banned, and
  account-global-only profiles are absent.
- One room membership refresh is shared by concurrently demanded main/thread
  targets. A base-room membership update invalidates the actor's directory and
  recomputes every demanded target for that room without restarting the actor.
- Exact account, room, surface, request, query, and generation must match before
  refresh settlement. Room selection changes the consumed target immediately;
  late room-A data cannot appear in room B.
- Rust owns alias/display-name/MXID-localpart matching, Unicode/CJK
  normalization, exact-before-prefix-before-substring ranking, collation, and
  stable user-id tie-breaking. Within each match tier, joined members precede
  invited members, then CJK collation and user-id tie-breaking apply. Candidates
  retain their actual membership; React labels invited rows with the localized
  People-panel invitation marker. Invite acceptance changes the candidate to
  joined; revoked/declined invitations remove it on membership refresh. React
  preserves the supplied order.
- `@room` is a separate synthetic result. `Allowed` includes it, `Denied`
  excludes it, and `Unknown` fails closed rather than becoming allowed.

- Profile actions are accepted only for a Ready session. Late profile snapshots
  after logout, lock, or account switch are ignored.
- Joined-room member profiles may enter `AppState.profile.users` through the
  Rust-owned room-list observation path (`RoomActor` normalizes SDK active
  member profiles and emits `UserProfilesUpdated`), but cache presence never
  makes a user eligible for room mention autocomplete. React must not query
  Matrix profiles or create member candidates from profile, DOM, or timeline
  data.
- `ProfileUpdateRequested { request_id, request }` is accepted only when no
  profile update is in flight. It records either `SettingDisplayName` or
  `SettingAvatar` and emits `ProfileChanged`.
- `ProfileUpdateSucceeded` and `ProfileUpdateFailed` settle only the matching
  in-flight request id. Stale or duplicate completions are ignored. Failures
  also emit `ErrorChanged`.
- Local user aliases are personal "only I see this name" data persisted as
  private global account data under `app.koushi.local_aliases`. `AccountActor`
  hydrates them after login/restore, and `SetLocalUserAlias` writes them through
  the SDK account-data boundary. They never become Matrix profile updates,
  room events, outgoing message content, notification text, or QA tokens.
- Alias display resolution is Rust-owned. Identity/detail contexts may use
  `alias ?? upstream display name ?? profile cache/own profile ?? MXID`.
  Normal people-facing contexts use
  `alias ?? room/upstream display name ?? profile cache/own profile ?? none`.
  Timeline/read-receipt/member/person surfaces must consume the Rust-resolved
  optional DTO labels; React must not join user ids to `local_aliases`, invent
  a separate alias cache, or promote a raw user id when a friendly label is
  absent.
- Per-user profile DTOs carry `display_label`, `original_display_label`, and
  `mention_search_terms` as Rust-owned profile/search projections.
  `display_label` may contain a local alias; `original_display_label` is the
  alias-free upstream, own-profile, or identity-context value. Room mention
  autocomplete instead consumes `AppState.mention_candidates`; profile views,
  mention highlighting, and tooltips may consume the profile projection but
  must not recompute alias precedence or strip aliases in React.
- Room summaries carry `display_label` as the Rust-projected room list/header
  label and `original_display_label` as the alias-free room/DM context label.
  For one-to-one DM rooms, `dm_user_ids` supplies the target identity and labels
  resolve through the alias/profile precedence above; for non-DM rooms they use
  trimmed upstream `display_name` with `room_id` as the final fallback.
  `display_name` remains the upstream/original room name. React must render
  `display_label` for normal room title surfaces, may show
  `original_display_label` for context affordances, and must not infer DM
  identity from a display name or synthesize generic labels such as `Member`.
- Timeline CoreEvents preserve raw sender MXIDs only as identity fields.
  `CoreConnection` projects `TimelineItem.sender_label`,
  `ReplyQuote.sender_label`, and `ThreadSummaryDto.latest_sender_label` from
  the latest Rust `AppState.profile` before events reach consumers. The label
  falls back to the Matrix account name (the user-id localpart, else the full
  id) when no alias or display name resolves, so a known sender is not shown as
  an unknown user. Timeline GUI surfaces render those label fields; they must
  not display raw sender ids except as explicit identity/debug/source data, and
  they must not synthesize the account-name fallback themselves.
- When `ProfileChanged` follows a profile or local-alias transition, the core
  runtime emits `TimelineEvent::DisplayLabelsUpdated` containing Rust-resolved
  `user_id -> display_label` patches. `SetLocalUserAlias` includes its target
  user id in that emission so clearing an alias also relabels rows for users
  that are not present in the profile cache. One sender can carry a different
  genuine room name in each room (#2367), so `CoreConnection` records the raw
  SDK sender-name hint of every timeline row it projects, per room and sender
  (message sender, reply quote, thread latest sender, reaction senders), and
  re-projects each patch entry into one room-scoped entry (`room_id`) per room
  it has shown that sender in. Each scoped label comes from the same policy and
  hint as the initial projection (`resolve_sender_label`: local alias, genuine
  SDK hint, room member name, account-wide name, own profile, account-name
  fallback); a sender shown in no recorded room keeps the unscoped entry.
  Timeline stores apply a scoped entry only to that room's timelines (it wins
  over an unscoped entry for the same user) and an unscoped entry to every
  room, by matching raw identity fields (`sender`, reply quote `sender`, thread
  `latest_sender`, reaction `sender_preview[].user_id`); they must not derive
  the label values in React. A sender-name hint equal to the sender's own
  Matrix ID (a pending send or local-echo summary) is not a name.
- Activity Recent rows (#2367) keep each source's genuine upstream name hint
  (resolver rows: none; canonical window rows: the SDK sender profile name;
  latest-event rows: the summary's member name) and resolve the published
  `sender_label` at publication through the same `resolve_sender_label` policy
  for the row's room. A resolver copy inherits the canonical window's hint for
  the same event, so releasing the window cannot regress the name. The open
  Activity incremental gate treats a changed resolved label like a changed
  avatar: it rebuilds only when an emitted row's label differs.
- `LocalUserAliasUpdateRequested` is accepted only for a Ready session and only
  while `local_alias_update` is idle. It trims non-empty aliases, treats empty
  aliases as clear, records `Saving { request_id }`, and emits
  `ProfileChanged`. Matching success returns to `Idle`; matching failure returns
  to `Idle`, records a private-data-free `local_user_alias_update_failed`
  `AppError`, and emits `ProfileChanged` plus `ErrorChanged`.
- Debug and QA output must redact local alias user ids and alias text.
  `ProfileState` debug reports only profile/avatar presence and counts,
  including `local_alias_count`; the SDK account data DTO debug reports only
  `alias_count`.
- `SetDisplayName` carries the submitted display name only across the typed
  command and reducer pending-state boundary. Normal logs, Debug output, QA
  tokens, and issue evidence must not expose real account display names.
- `SetAvatar` may carry mimetype and bytes only across the typed command
  boundary. Debug output redacts the bytes. The reducer pending state records
  mimetype and byte count, never bytes.
- Avatar images store the MXC URI as Rust-owned metadata. React must not render
  an MXC URI directly; it renders an image only when Rust/platform-owned media
  handling has settled `AvatarThumbnailState::Ready { source_ref, .. }`.
  `NotRequested`, `Loading`, and `Failed` render the colored-initial fallback.
- Avatar thumbnail fields settle through Rust-owned snapshot actions. The
  existing `AvatarThumbnailUpdated` action updates every matching avatar copy by
  exact MXC URI across own/global/relevant-room user profiles, rooms, Spaces,
  invites, live-signal receipt readers, and the `AppActor`'s cached Activity
  projection rows. Activity rows are outside `AppState`, so the projection
  records those thumbnail states itself and settles its row copy from them,
  including the `NotRequested` downgrade that retires evicted bytes; the record
  stays bounded to MXCs the cached rows reference.
  When any receipt copy changes, the reducer emits one
  `LiveSignalsChanged` after existing profile/room-list effects. Duplicate
  thumbnail state and unrelated MXCs are inert; no new action or renderer-side
  profile join is required.
- Scoped full-reader avatar observations are bounded, connection-owned, account/session-qualified
  scope updates containing stable source identities/windows and monotonically
  ordered revisions, not renderer-selected MXCs. Retired/stale or oversized input
  is rejected rather than truncated. Each scope admits at most 256 visible and
  eight prefetch identities, using the existing 64-scope budget. Rust resolves and
  serializes demand, prioritizing visible resources before prefetch. AppActor's
  latest-wins watch handoff makes scope removal durable; it must not depend on a
  best-effort cancellation message. AccountActor reconciles the demand using its
  existing six active/256 queued downloader; excess live demand is deferred and
  reconsidered as capacity becomes available, not lost or put in an unbounded
  queue. React owns neither a demand/ref-count registry nor retries for this
  migrated path. Other avatar surfaces retain their existing bridge under the
  user-approved delivery scope;
  their full migration is not a completion claim or requirement of this batch.
  Core cancels
  a released waiter's active/queued fetch without a terminal event for that
  released demand. Shared MXCs remain single-flight until their final consumer
  releases them; account teardown still uses the session-generation fence. Within one session, a completion must also match the
  currently registered fetch task identity for that MXC. An already queued result
  from a canceled task must not settle or remove a later replacement's waiters,
  populate its cache, or decrement its active-fetch count. The existing task
  handle supplies this identity; no second fetch-generation counter is needed.
- A `Ready` avatar never survives its own bytes (#1433). The renderable cache is
  bounded per kind, so storing one source can evict another. The AccountActor
  downgrades any `Ready` entry whose retained bytes are gone at the reconcile
  that follows, whether or not the scoped demand still references it, and
  whether or not that reconcile was driven by a new observation: a stale
  `Ready` would otherwise make the renderer show nothing while claiming success.
  A source whose bytes disappeared while its demand persisted is additionally
  capacity-terminal for that demand: the AccountActor does not refetch it, a
  renderer re-request is answered with the terminal
  `AvatarThumbnailFailureKind::Capacity` instead of a fetch, and only a changed
  demanded resource set clears the terminal state and retries the source once.
  A working set larger than the cache therefore settles into retained sources
  plus capacity failures instead of evicting and refetching forever. This bounds
  re-requesting; it never justifies a `Ready` that points at missing bytes.
- The timeline media download contract emits byte counts, safe media metadata,
  and an opaque app-owned `source_ref`; it does not put downloaded bytes in React
  state. Avatar thumbnail and timeline download source references are opaque
  app-owned handles produced by Rust/platform media handling; decrypted bytes,
  encrypted media keys, local filesystem paths, and raw SDK errors stay outside
  snapshots and QA output.

## Ignore, Block, And Report

Ignore/unignore and report commands are Rust-owned account/room operations.
React renders the resulting `AppState.profile.ignored_user_ids` snapshot and the
`IgnoredUserUpdateState` pending indicator, dispatches typed commands, and does
not maintain a separate ignore/report policy.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Saving: IgnoreUserRequested/UnignoreUserRequested [Ready]
    Saving --> Idle: IgnoreUserSucceeded/UnignoreUserSucceeded [matching request_id]
    Saving --> Idle: IgnoreUserFailed/UnignoreUserFailed [matching request_id]
```

- `IgnoredUserUpdateState` carries only `Idle` or `Saving { request_id }`. The
  reducer applies the optimistic `ignored_user_ids` change when the request is
  accepted and reverts it on a matching failure. Stale or duplicate completions
  are ignored.
- Ignore/unignore requests are accepted only for a `Ready` session. Logout,
  lock, account switch, and session clearing reset the state to `Idle`.
- Report commands (`ReportUser`, `ReportContent`, `ReportRoom`) are fire-and-
  forget one-shots from the GUI perspective. The typed command carries the
  target identifiers and reason; success is signalled back through a coarse
  `ReportCompleted` event and any resulting snapshot update. The reducer does
  not keep a dedicated report pending state.
- GUI code may open a lightweight reason dialog for report actions, but it must
  not log or display the reason, target user ids, event ids, or room ids in
  diagnostics or QA tokens. Browser-headless GUI evidence for these affordances
  should use private-data-free tokens such as `ignore_user=ok`,
  `unignore_user=ok`, `report_user=ok`, `report_content=ok`, and
  `report_room=ok` when that lane is added; there is no separate core
  ignore/report QA scenario at this point.

## Live Signals

Live signals are Rust-owned room/account projections in
`AppState.live_signals`. They cover per-room read receipts, fully-read markers,
typing users, and account/user presence. React renders this state and dispatches
typed commands; it does not infer Matrix signal semantics from timeline rows,
DOM hover state, timers, or local component state.

```mermaid
stateDiagram-v2
    [*] --> Empty
    Empty --> RoomSignals: LiveRoomSignalsUpdated
    Empty --> RoomSignals: LiveRoomReceiptSummariesUpdated
    Empty --> RoomSignals: LiveRoomReceiptsWindowReconciled
    Empty --> RoomSignals: FullyReadMarkerUpdated
    Empty --> RoomSignals: ConfirmedReadBoundarySettled
    Empty --> RoomSignals: TypingUsersUpdated
    Empty --> PresenceSignals: PresenceUpdated
    RoomSignals --> RoomSignals: LiveRoomSignalsUpdated
    RoomSignals --> RoomSignals: LiveRoomReceiptSummariesUpdated
    RoomSignals --> RoomSignals: LiveRoomReceiptsWindowReconciled
    RoomSignals --> RoomSignals: FullyReadMarkerUpdated
    RoomSignals --> RoomSignals: ConfirmedReadBoundarySettled
    RoomSignals --> RoomSignals: TypingUsersUpdated
    RoomSignals --> RoomAndPresence: PresenceUpdated
    PresenceSignals --> PresenceSignals: PresenceUpdated
    PresenceSignals --> RoomAndPresence: LiveRoomSignalsUpdated
    PresenceSignals --> RoomAndPresence: LiveRoomReceiptSummariesUpdated
    PresenceSignals --> RoomAndPresence: LiveRoomReceiptsWindowReconciled
    PresenceSignals --> RoomAndPresence: FullyReadMarkerUpdated
    PresenceSignals --> RoomAndPresence: ConfirmedReadBoundarySettled
    PresenceSignals --> RoomAndPresence: TypingUsersUpdated
    RoomAndPresence --> RoomAndPresence: LiveRoomSignalsUpdated
    RoomAndPresence --> RoomAndPresence: LiveRoomReceiptSummariesUpdated
    RoomAndPresence --> RoomAndPresence: LiveRoomReceiptsWindowReconciled
    RoomAndPresence --> RoomAndPresence: FullyReadMarkerUpdated
    RoomAndPresence --> RoomAndPresence: ConfirmedReadBoundarySettled
    RoomAndPresence --> RoomAndPresence: TypingUsersUpdated
    RoomAndPresence --> RoomAndPresence: PresenceUpdated
    RoomSignals --> Empty: LogoutRequested/LogoutFinished/SessionCleared
    PresenceSignals --> Empty: LogoutRequested/LogoutFinished/SessionCleared
    RoomAndPresence --> Empty: LogoutRequested/LogoutFinished/SessionCleared
```

- Every live-signal update is accepted only for a Ready session. Late SDK
  deliveries after logout, lock, account switch, or session clear are ignored.
- `LiveRoomSignalsUpdated { room_id, update }` replaces the room's full
  live-signal snapshot. The reducer normalizes duplicate receipts by user,
  sorts receipt event entries, and sorts/deduplicates typing user ids.
- Receipt summaries are scoped by the timeline that observed them, because the
  SDK resolves each timeline's receipt thread independently. The room main scope
  (`ReceiptScope::Main`) is published by the Room timeline, whose receipts are
  unthreaded. A focused scope (`ReceiptScope::Focused { event_id }`) is published
  by the permalink/context timeline for that target, and a thread scope
  (`ReceiptScope::Thread { root_event_id }`) by that root's Thread timeline.
  A focused timeline cannot share the main scope unconditionally: the SDK
  resolves `TimelineFocus::Event` to unthreaded receipts only when the target is
  not part of a thread, and to that thread's threaded receipts when it is. The
  scopes are stored separately: `RoomLiveSignals.receipts_by_event` holds the
  main scope, `RoomLiveSignals.focused_receipts_by_event[event_id]` holds one
  focused scope, and `RoomLiveSignals.thread_receipts_by_event[root_event_id]`
  holds one thread scope. Two actors that observe the same event ID in different
  scopes therefore cannot overwrite each other's readers, and a pane reads only
  the scope of its own timeline key. GUI code must not merge or fall back across
  scopes.
- `LiveRoomReceiptSummariesUpdated { room_id, scope, scoped_event_ids,
  receipts_by_event }` first removes the entries named by `scoped_event_ids` in
  `scope`, then merges the bounded live summaries into that scope. Each entry
  contains at most the compact reader cap and an exact total; it does not clear
  typing users or the fully-read marker. A live diff that observed only
  incremental changes passes an empty `scoped_event_ids` and therefore only
  merges.
- `LiveRoomReceiptsWindowReconciled { room_id, scope, scoped_event_ids,
  receipts_by_event }` is an authoritative replacement only for the stable
  event-ID union of the actor's old and replacement timeline windows, within
  `scope`. It first removes receipt entries in that scope, then inserts the
  replacement snapshot; receipt state outside the scope is preserved.
- A timeline actor's initial receipt observation is a reconcile of its own scope
  over its own initial window, not a merge. When a reader moved while no actor
  observed the room, the new actor's reconcile removes the retired actor's
  summary on the old event instead of leaving stale readers behind.
- Receipt reader display data is resolved in Rust before it reaches the GUI.
  `AvatarThumbnailUpdated` also settles already-enriched reader avatar copies by
  exact MXC URI and emits `LiveSignalsChanged` when at least one copy changes, so
  pending initials can become the ready image without a new receipt event.
  Each event's receipt projection deduplicates by reader user id using the
  newest timestamp, fills missing display labels and avatar DTOs from
  `AppState.profile`, orders readers most-recent-first with deterministic
  tie-breaking, caps the rendered reader list at the shared receipt-reader cap,
  and carries `total_count` plus `overflow_count`. GUI code renders that
  projection and must not join receipt ids to profile maps, choose ordering, or
  infer hidden overflow readers locally.
- `FullyReadMarkerUpdated { room_id, event_id }` replaces only that room's
  fully-read marker; `event_id: None` clears it.
- `TypingUsersUpdated { room_id, user_ids }` replaces only that room's typing
  user list with the normalized list from Rust. GUI timers or focus state must
  not repair typing state after the fact.
- `PresenceUpdated { user_id, presence }` updates the Rust-owned presence map.
  Current Phase A presence proves command/event/state ownership. Full network
  propagation remains tied to the sync backend's presence-setting API and must
  stay in Rust when implemented.
- Session-view clears reset all live signals and emit `LiveSignalsChanged` when
  anything was present.
- `TimelineCommand::SendReadReceipt` and `SetFullyRead` are routed to the
  subscribed `TimelineActor`. `TimelineCommand::SetTyping` is admitted by the
  session-owned room-scoped typing lane below, which does not require a
  subscribed actor. Success events carry request ids; failures are redacted
  `OperationFailed` events. Event ids, room ids, and user
  ids may exist in app snapshots as visible Matrix UI data but must not appear
  in ordinary logs, Debug output, QA stdout, screenshots, or issue evidence.

### Room-Scoped Typing Lane

Typing notices are the one outbound live signal that performs third-party HTTP
from Core, so a bounded session-scoped lane owns them instead of a
`TimelineActor` mailbox handler (#1481). The lane is keyed by room id; the room,
thread, and focused timelines of one room share one ordered sequence.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> InFlight: SetTyping (admit one task)
    InFlight --> InFlightQueued: SetTyping (queue below bound)
    InFlight --> InFlight: SetTyping (queue full, QueueOverflow)
    InFlightQueued --> InFlightQueued: SetTyping (queue below bound)
    InFlightQueued --> InFlightQueued: SetTyping (queue full, QueueOverflow)
    InFlight --> Idle: completion settled (TypingSet or OperationFailed)
    InFlightQueued --> InFlight: completion settled, queue now empty
    InFlightQueued --> InFlightQueued: completion settled, queue non-empty
    InFlight --> Idle: owner shutdown (cancel and settle)
    InFlightQueued --> Idle: owner shutdown (cancel and settle all)
```

- Admission is bounded FIFO per room: at most one in-flight request and at most
  `TYPING_LANE_QUEUE_CAPACITY` queued requests, with the session-wide set of
  rooms holding unsettled notices bounded by `TYPING_LANE_MAX_ROOMS`. Submission
  order equals admission order, so an older `true` can never be submitted after
  a newer `false`. A request beyond a bound settles immediately with
  `TimelineFailureKind::QueueOverflow`; a key for another account settles with
  `NotSubscribed`. Rooms progress independently.
- Each admitted request settles exactly once: `TypingSet { request_id, key,
  is_typing }` on success, otherwise a correlated `OperationFailed`. Completion
  for a request retired by shutdown is inert.
- One absolute `TYPING_LANE_TIMEOUT` bounds each network request. The SDK typing
  throttle and HTTP retry remain authoritative; the lane is not a second
  debounce or retry state machine and does not treat cancellation as proof that
  the homeserver did not apply a notice.
- Owner teardown (manager shutdown, account switch, logout, session clear)
  cancels the lane's in-flight tasks and settles every admitted request, so the
  lane holds no detached work after its owner is gone.
- The local core `live_signals` QA scenario is the Phase A proof:
  `read_receipt=ok fully_read=ok typing=ok presence=ok live_signals=ok`. Its
  output must remain private-data-free and must not print Matrix room IDs, user
  IDs, event IDs, raw SDK errors, or message bodies. On local SyncService
  homeserver legs, the typing assertion may perform one bounded debug/test
  `SyncOnce` on the observer account after the sender's typing command is
  acknowledged; this is a QA delivery nudge, not React-owned or product
  polling logic.

## Cold Room History Release

Committed Room selection makes the previous Room eligible for cleanup. An
ordinary actor mailbox fence precedes the Ready message on the same manager
mailbox as earlier read observations. Delivery order does not turn an invalid
position proof into a valid one. Manager read and mutation work, actor-bound
commands still settling, a new admission serial, and a newer foreground
selection can each prevent retirement. A previously blocked candidate is
reconsidered after settlement.

Ready captures the actor's confirmed and viewed event identities without
retaining its position index. The manager preserves this evidence for re-entry
and merges the SDK's initial marker using the new actor's position evidence.
Retirement invalidates the old generation, discards its authoritative Activity
window, releases its actor resource lease, and cancels and awaits its tasks.
The SDK room subscription and persisted events remain available. The foreground
Room, Thread actors, and Focused actors retain their respective lifetimes.

Retirement drops the actor's SDK subscriber. When the room is not retained by
the app-wide inactive room-history budget (#2614), that drop unloads the
room's resident history in the SDK, last chunk included; a retained room keeps
its last chunk. Budget admission happens only for a committed, user-initiated
selection whose actor was installed; see the
[overview](overview.md#inactive-room-history-budget-2614).

## Focused Context

A focused context is the Rust-owned result-context timeline used when the
product opens a specific event from search or another contextual entry point.
It is separate from the selected room timeline and from the thread pane.

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Opening: OpenFocusedContext
    Opening --> Opening: OpenFocusedContext [replacement]
    Open --> Opening: OpenFocusedContext [replacement]
    Opening --> Open: FocusedContextSubscribed
    Opening --> Closed: FocusedContextSubscriptionFailed
    Opening --> Closed: CloseFocusedContext
    Open --> Closed: CloseFocusedContext
```

- `OpenFocusedContext { room_id, event_id }` is accepted only for a ready session
  whose selected timeline room equals `room_id`; otherwise it is ignored. The
  selected timeline room guard prevents search/result UI from owning Matrix
  operation semantics.
- On accepted open, the reducer enters `Opening` and emits
  `OpenFocusedTimeline { room_id, event_id }`. Production runtime subscribes
  `TimelineKind::Focused { room_id, event_id }` through that effect.
- `FocusedContextSubscribed { room_id, event_id }` moves `Opening` to `Open`
  only when both fields match the currently opening context; stale subscription signals are ignored.
  Matching `FocusedContextSubscriptionFailed` closes the opening context and
  records a private-data-free recoverable error; stale failures are ignored.
- `CloseFocusedContext` closes an `Opening` or `Open` context for a ready
  session. close from `Closed`, or any close without a ready session, is a no-op.
- Focused context replacement is core-owned: when opening a different focused
  context while another focused context is `Opening` or `Open`, production
  runtime unsubscribes the previous focused timeline before subscribing the new
  key. Reopening the same focused key is idempotent as far as runtime
  subscription ownership allows.
- The retained navigation-projection ingress carries the desired main-pane
  foreground (#1060): the latest committed room projection plus the one
  `TimelineKind::Focused` key AppActor still wants (an in-flight focused
  navigation, else the open focused context). TimelineManager retires every
  other focused actor with the full unsubscribe bookkeeping (generation
  invalidation/quiescence, local-read correlation, retained send-completion
  cleanup, actor lease); thread actors and session residency retain their own
  lifetimes. The outgoing Room follows cold-history cleanup.
  AppActor admits a new desired focused key, together with the pending event
  navigation's projection request id for that key, before that key's
  `Subscribe` enters the mailbox, so coalesced Focused A → None → A or Focused A → Room B
  can never let an old release retire the newer owner, and a focused-only update
  carries the retained room projection forward without replaying it. Event
  navigation supersession, failure, and room/Space/Home switches release focused
  timelines this way and never wait for AccountActor admission. Every focused
  subscription is issued by AppActor after that admission, including the
  server-resolved date-jump target: the AccountActor only replies with the
  `OpenFocusedContext` + `EnterAnchoredTimeline` pair, and AppActor subscribes
  the key when it reduces that pair (a fenced reply is never subscribed).
  Explicit focused-context commands still release a replaced key with the
  mailbox `Unsubscribe`, which stays ordered before the replacement's
  `Subscribe`.
- Focused timeline release is core-owned for every reducer transition, not only
  the explicit `CloseFocusedContext` command (#1037, #1046). Whenever a reduce
  within the same account leaves `focused_context` without its previous
  `Opening`/`Open` key (accepted main send from anchored history, room switch,
  subscription failure, replacement, live fallback), AppActor releases
  that `TimelineKind::Focused` key through the desired foreground above, which
  drops its actor and room lease, and
  drops a pending main-pane navigation for the same key; one without an
  event-navigation owner (date jump, `OpenAnchoredTimeline`) settles
  `Superseded`, an owned one is settled by its owner. Release is
  idempotent, so paths that also unsubscribe explicitly stay correct. Account
  teardown (logout, account switch) is excluded because it drops the whole
  timeline manager. `ReturnMainTimelineToLive` leaves `focused_context`, and so
  its subscription, untouched.
- focused timelines do not own composer/send state. The selected room composer
  and the thread composer are separate Rust state machines; focused timelines do
  not submit sends, clear drafts, repair reply mode, or settle pending
  transactions.

## Thread Composer Reply Mode

The open thread pane's composer tracks draft and pending reply state separately
from the selected room's main composer:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Editing: ThreadComposerDraftChanged [matching open thread]
    Editing --> Editing: ThreadComposerDraftChanged [matching open thread]
    Idle --> Pending: ThreadReplySubmitted [matching open thread]
    Editing --> Pending: ThreadReplySubmitted [matching open thread]
    Pending --> Idle: ThreadReplyFinished [matching transaction]
    Pending --> Idle: ThreadReplyFailed [matching transaction]
```

Independently of the draft/pending lifecycle above, the open thread composer
carries a reply mode (`ComposerMode`) with the same shape as the main composer:

```mermaid
stateDiagram-v2
    [*] --> Plain
    Plain --> Reply: ThreadComposerReplyTargetSelected [matching open thread]
    Reply --> Reply: ThreadComposerReplyTargetSelected [matching open thread]
    Reply --> Plain: ThreadComposerReplyCancelled [matching open thread]
    Reply --> Plain: ComposerSubmissionQueued/Settled or ThreadReplyFinished [matching pending reply send]
    Reply --> Plain: thread switched, closed, or composer restored from stored draft
```

- `ThreadComposerDraftChanged { room_id, root_event_id, draft }` applies only
  when a ready session has that exact thread open. Stale room/root signals and
  closed/opening thread states are ignored. Accepted changes update both the
  open thread composer and the Rust-owned `(room_id, root_event_id)` draft
  entry.
- `ThreadComposerReplyTargetSelected { room_id, root_event_id, event_id }`
  enters (or retargets) `Reply` only when a ready session has that exact thread
  open; stale room/root signals and closed/opening thread states are ignored.
  `ThreadComposerReplyCancelled { room_id, root_event_id }` returns that open
  thread's composer to `Plain` and is a no-op when already `Plain` or stale.
  Neither touches the selected room's main composer mode. The relation belongs
  to the thread's stored draft (#1906): it is written to the draft store beside
  the text, `composer_for_thread` restores it, so reopening that thread starts
  in `Reply` and cancelling drops only the relation. A thread draft without
  content keeps none, so opening another thread, closing the pane, or
  rebuilding a composer from an empty stored draft starts in `Plain`.
- `ThreadReplySubmitted { room_id, root_event_id, transaction_id, body }` and
  `ThreadSubmissionAccepted` apply only when a ready session has that exact
  thread open and the thread composer has no pending transaction. They record
  the pending send kind from the composer mode at submission time (`Plain`, or
  `Reply` with the captured target), clear the thread draft and stored thread
  draft, and emit `ThreadChanged`. They do not mutate the selected room's main
  composer. Core sends a `Plain` submission as an ordinary falling-back thread
  message and a `Reply` submission as a reply within the thread.
- The matching `ComposerSubmissionQueued` (when the draft was cleared), a
  successful `ComposerSubmissionSettled`, or a matching `ThreadReplyFinished`
  returns the thread composer to `Plain`
  only when the pending send was a reply and the current reply target still
  equals the captured target, exactly as for the main composer. A failed
  settlement preserves the reply mode.
- The renderer reads the reply target from the snapshot when it submits and
  passes it with the send; the reducer derives the pending kind from the mode
  current at acceptance. As with the main composer, a target changed in the
  narrow window between those two points only affects which mode completion
  clears, never the relation Core sends.
- `ThreadReplyFinished { room_id, root_event_id, transaction_id }` clears only
  the matching thread composer pending transaction and emits `ThreadChanged`.
  Stale room/root/transaction signals are ignored.
- `ThreadReplyFailed { room_id, root_event_id, transaction_id, message }`
  clears only the matching thread composer pending transaction, records the same
  recoverable `send_text_failed` error pattern as main composer failures, and
  emits `ThreadChanged` plus `ErrorChanged`. Stale room/root/transaction signals
  are ignored.

## Composer Reply Mode

The selected room's composer carries a reply mode (`ComposerMode`) alongside its
pending-transaction tracking:

```mermaid
stateDiagram-v2
    [*] --> Plain
    Plain --> Reply: ComposerReplyTargetSelected
    Reply --> Reply: ComposerReplyTargetSelected
    Reply --> Plain: ComposerReplyCancelled / drop stored reply target, keep text
    Reply --> Plain: ComposerDraftChanged [empty] / drop drafted content and reply target
    Reply --> Plain: SendTextFinished [matching pending reply send]
```

- `ComposerReplyTargetSelected { room_id, event_id }` enters `Reply` only when the
  session is `Ready` and `room_id` is the selected timeline room; otherwise it is
  ignored. Re-selecting while already in `Reply` replaces the target (idempotent).
- `ComposerReplyCancelled` returns to `Plain`; it is a no-op when already `Plain`
  or when no room is selected. It drops the stored relation and keeps the draft
  text and its revision.
- The relation belongs to the stored draft (#1906): `ComposerReplyTargetSelected`
  writes it beside the text in the Rust draft store, except for a composer with
  no content, and `composer_for_room` derives the mode from it. Opening that
  room's composer after a switch or a restart therefore starts in `Reply`, and a
  draft changed to empty drops the relation, so the composer returns to `Plain`.
  Clearing or sending the draft drops both.
- `SendTextSubmitted { room_id, transaction_id, body }` records one pending
  transaction only when no send is already pending. The pending state records the
  submitted composer kind: plain send, or reply send with the reply target that
  was current at submission time. It also clears the selected room's stored
  draft so switching away and back cannot resurrect a submitted message.
- `SetComposerDraft` crosses the Tauri boundary as an `AppCommand` and reduces
  to `ComposerDraftChanged`; React must not keep a cross-room draft map or
  hydrate composers locally. The only snapshot data React receives is
  `timeline.composer` for the active room.
- `SendTextFinished { room_id, transaction_id }` clears only the matching pending
  transaction. It returns the composer to `Plain` only when the matched pending
  send was submitted as a reply and the current reply target still equals the
  captured target. A plain send completion must not clear a reply target selected
  after submission, and a reply send completion must not clear a newer reply
  target selected before completion.
- `SendTextFailed { room_id, transaction_id, message }` clears the pending
  transaction and records a recoverable error. It preserves the current
  `Reply` mode so the user can retry or cancel explicitly.
- The reply target is Rust-owned `AppState`, not React-local, so the send path,
  snapshots, and QA can read which event a draft replies to.

## Outbound Send Queue

Outbound timeline send presentation and retry/cancel handles are Rust-owned.
Before composer acceptance, the session-scoped `TimelineManager` installs a
bounded display projection keyed by the client transaction ID in its send
coordinator and asks the current generation-fenced `TimelineActor` to publish
it. Publication is presentation only and never gates admission: the manager
does not wait for the actor's acknowledgement, and a busy, full-mailbox, or
replaced actor reconciles the coordinator-owned projection when it next
processes a refresh or starts from the coordinator snapshot (#1064). A slow
actor handler therefore delays only the pending row, never SDK enqueue. SDK
enqueue then binds the SDK transaction ID and
`SendHandle`; terminal success binds the event ID. If the pending projection
refresh is deferred past that terminal, Core can publish the retained fallback
row directly under the terminal event ID (`apply_terminal` in `outbound_send.rs`)
instead of a Transaction ID. The actor combines these pending projections with
canonical SDK slots without changing canonical SDK indexes. A session-scoped `TimelineManager`
also owns supervised text/reply/media enqueue workers, the sole client-global
terminal observer, and
the composite `(room_id, sdk_transaction_id)` correlation back to the original
`TimelineKey`, `RequestId`, and `SubmissionId`. React may render
`TimelineItem.send_state` and dispatch typed commands, but it must not derive
identity, convergence, or retry/cancel legality from local component state.

A rendered send state is not stored in a row. Every publish projection derives it
from the row's own report and one room-wide authority, the actor-owned
`send_statuses` table (fed by `RoomSendQueueUpdate`):

1. The row's own report wins: a sent echo, or one the SDK reports as failed, is
   what the queue itself acts on. For a manager-owned row the SDK has not bound
   yet, that report is the coordinator's pending base (`sending`).
2. While the SDK has not attempted the request (`NotSentYet`), the actor's record
   answers, for example the failure the SDK reports per room rather than per
   request.
3. A request with no attempt in a room whose table holds an unresolved
   `NotSent { recoverable }` is not `sending`: it renders `notSent { recoverable }`.
   The SDK keeps FIFO order, so every unattempted request in a stopped room is
   behind that failure. Only the table decides whether the room is stopped; a row
   or the set of rows a window happens to hold is never blocking evidence, so a
   window rebuild, eviction or replay cannot change what a surviving row means.
4. `RetrySend` judges that same derivation on the same row, so a rendered
   `notSent` is what the command accepts, including a manager-owned row the SDK
   has not bound yet. An admitted retry resumes the room send queue; it unwedges
   a request only when the SDK bound one. Cancel and the delayed recoverable
   re-enable resume through the same helper.

Because the state is derived per projection, no publisher (a relay batch commit,
the pending fallback, a bounded-window rebuild, a replay, or a recovery reset) can
roll a resolved state back by copying an older row: the next projection reads the
current table, and rows keep only the report they were projected from.

Two conditions follow from the described authority and are not stronger than it:

- The projection that startup emits is built after `RoomSendQueue::subscribe()` has
  replayed the restored local echoes into the table, so a request whose row lost its
  report at startup still renders from the actor's record. That call carries the
  unrecoverable wedge flag but not a recoverable failure, so after such a rebuild
  the failing row still renders `notSent` from its own report while its successors
  render `sending` until the queue reports that failure again through
  `RoomSendQueueUpdate`.
- A projected display row is never read back as input: its `send_state` is the
  derivation's own output. Admission reads the un-derived canonical or
  manager-owned pending row, so a resolved state cannot become sticky.
Visible timeline sends still go through the SDK UI `Timeline::send` path; a
missing local-echo diff no longer creates a visibility gap.

```mermaid
stateDiagram-v2
    [*] --> PendingProjection: accepted payload / coordinator projection registered
    PendingProjection --> Sending: SDK transaction + SendHandle bound
    PendingProjection --> SentAwaitingRemote: SentEvent before local echo
    Sending --> NotSent: SendError
    Sending --> SentAwaitingRemote: SentEvent
    Sending --> Cancelled: CancelSend / CancelledLocalEvent
    NotSent --> Sending: RetrySend / RetryEvent
    NotSent --> Cancelled: CancelSend / CancelledLocalEvent
    SentAwaitingRemote --> Sent: canonical event or exact-event hydration
    Cancelled --> [*]
    Sent --> [*]
```

| Command / update | Accepted states | Rejected states | Notes |
| --- | --- | --- | --- |
| accepted text/reply | below the bounded pending cap with an active account and joined room enqueue context | cap full, missing session, account mismatch, missing/nonjoined/leaving room, registration activation or reducer acceptance delivery failed | Direct `SendText`/`SendReply` never submit or settle a GUI composer. The draft lifecycle below applies only to GUI `SubmitText`/`SubmitReply`. Actor publication is best-effort and never waited on; the row appears when the actor catches up. Publishes one client-transaction `sending` row, retaining the persisted draft until SDK enqueue succeeds. Replies construct their relation from known event IDs, and plain thread sends use the known root as fallback, without a network fetch before enqueue. `ComposerSubmissionQueued` then clears the submitted draft revision and releases only that composer while the submission registry retains its remote terminal. A failed pre-enqueue attempt leaves the draft intact. |
| `NewLocalEvent` | any | none | Exact SDK binding merges the canonical local echo into the pending row and stores the SDK `SendHandle`; it never inserts a duplicate. Restored local echoes from `RoomSendQueue::subscribe()` initialize the same actor table before commands. The send-queue update is not a rendered row: only a canonical Timeline transaction row lets a later `SentEvent` retire the fallback. |
| `SendError` | `sending` | none | Records `not_sent { reason }` in the actor's table using only the SDK recoverable flag; the rows are reprojected from that table, so the failing row and the requests queued behind it change together. Release diagnostics may record a closed app-owned failure class plus that recoverable flag, but raw SDK errors stay out of DTOs, logs, QA tokens, and React state. The matching composer pending state is failed once if enqueue never succeeded. A recoverable SDK failure after enqueue schedules room-queue re-enablement with bounded backoff and server Retry-After; later success can still emit `SendCompleted`. |
| `RetrySend { room_id, transaction_id }` | the row derives `not_sent` (a failed row, or a row with no attempt queued behind a recoverable failure), with or without a bound `SendHandle` | derived `sending`, `sent`, `cancelled`, unknown row | Re-enables the SDK room queue with `room.send_queue().set_enabled(true)`, then calls `SendHandle::unwedge()` when the SDK bound the request. FIFO order remains the SDK send queue's responsibility; React never reorders or manually marks successors sent. |
| `CancelSend { room_id, transaction_id }` | `sending`, `not_sent` with a stored `SendHandle` | `sent`, `cancelled`, unknown transaction | Calls `SendHandle::abort()`. A successful cancel records `cancelled`, drops the handle, re-enables the SDK room queue so successors are not stranded, and clears matching composer pending state without creating a send-failure error. |
| `SentEvent` | any | none | The manager-owned observer records `sent`, maps the composite SDK correlation to the original request, reliably enqueues the matching reducer action, then emits `SendCompleted`. Without a local echo, the same row changes atomically to the event ID and remains visible until canonical remote convergence or exact-event hydration. Settled correlations are bounded tombstones so duplicate SDK terminals cannot complete twice. A delivered send's SDK transaction row is hidden only once its remote event has a canonical row, so the hand-off never leaves the message without a row. |

An explicit timeline `Unsubscribe`, room switch, resubscribe, or actor crash
removes only the presentation actor; active send correlation remains at
session scope. Unknown room-wide terminal updates are retained only during an
explicit pre-bind registration window and are purged when that room has no
active Koushi registration. SDK broadcast lag is an observation-loss terminal:
every affected active or in-flight request receives one private-data-safe
`QueueOverflow` failure instead of waiting for a deadline, while its composite
mapping remains available for a later exact `SentEvent` or cancellation.

Ordered shutdown gives the complete manager-owned enqueue-worker set one
absolute, count-independent five-second graceful deadline while the global SDK
terminal observer can still admit their results. Enqueue futures and the global
observer are boxed futures directly polled by the manager; enqueue panic is
caught at a fail-closed boundary. Because the manager is their only poller, every inline
manager await that can block on an SDK lock (live timeline build, actor
spawn, initial thread hydration) keeps polling all manager-owned worker sets
(enqueue, focused-build, read, observer) and applies their completions
afterwards; a parked worker can otherwise own the lock permit the inline
await is queued behind. Graceful drain polls both worker and observer,
then gives the observer one final non-blocking poll after worker quiescence or
deadline cancellation so a queued exact terminal can be admitted. At the
deadline the manager synchronously drops remaining cooperative enqueue futures,
then drops the observer, stops
presentation actors, records remaining observation
loss, closes and drains manager terminal ingress, and only then acknowledges
shutdown. Unexpected manager drop closes terminal admission, synchronously
drops every worker future, then drops the global observer, so no send-lifecycle
task detaches. Enqueue futures must obey the async contract that each poll
returns rather than blocking a runtime thread.
This makes terminal
admission linear with teardown. Process restart is a separate boundary:
SDK-persisted local echoes converge after restore, but completion for the old
connection's `RequestId` is not replayed.

`TimelineItem.send_state` is a coarse webview DTO: `sending`, `notSent`
(`recoverable` / `unrecoverable`), `cancelled`, or `sent`. The SDK
`RoomSendQueue` remains responsible for local echo persistence, offline retry,
strict FIFO ordering, and retry-after-reconnect. The Rust runtime only projects
that state and exposes guarded commands.

Headless core QA covers this with the `send_queue` scenario against disposable
local homeservers. The Rust QA binary inserts a local TCP proxy to inject
offline send failures and reports only private-data-free tokens:
`send_fail=ok`, `resend=ok`, `cancel_send=ok`, `fifo=ok`, and
`unsent_restart=ok`.

## Basic Operations (Room / Space Creation, Space Linking, Direct Message Start)

Room creation, space creation, space-child linking, and direct-message start
(#1518) share one in-flight slot,
`AppState.basic_operation`, modeled as a guarded, request-correlated state
machine — the same shape as the composer's pending transaction and search's
`request_id` correlation:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> CreatingRoom: BasicOperationRequested(CreateRoom)
    Idle --> CreatingSpace: BasicOperationRequested(CreateSpace)
    Idle --> LinkingSpaceChild: BasicOperationRequested(LinkSpaceChild)
    Idle --> StartingDirectMessage: BasicOperationRequested(StartDirectMessage)
    CreatingRoom --> Idle: BasicOperationSucceeded / BasicOperationFailed
    CreatingSpace --> Idle: BasicOperationSucceeded / BasicOperationFailed
    LinkingSpaceChild --> Idle: BasicOperationSucceeded / BasicOperationFailed
    StartingDirectMessage --> Idle: BasicOperationSucceeded / BasicOperationFailed
```

- Start guard: `BasicOperationRequested { request_id, request }` is accepted only
  from `Idle` with a `Ready` session. A request arriving while an operation is in
  flight is ignored, so the in-flight operation is never clobbered (mirrors "a
  second send is ignored until the pending transaction completes").
- Correlation: the pending state carries the request's `request_id`.
- Settle guard: `BasicOperationSucceeded { request_id }` and
  `BasicOperationFailed { request_id, message }` apply only when `request_id`
  matches the in-flight operation; stale, duplicate, or idle-state completions are
  ignored (mirrors search's `request_id` check). Failure also records a
  recoverable `basic_operation_failed` error.
- Event vs. state: `BasicOperationRequest` describes intent; the reducer derives
  the resulting `BasicOperationState`. An action never carries the target state.
- Producer: in production `koushi-core`'s `RoomActor` dispatches these
  events around the `CreateRoom` / `CreateSpace` / `SetSpaceChild` /
  `StartDirectMessage` SDK calls, using the command's `request_id` (its
  `sequence`) as the correlation id.
- Direct-message start (#1518): `StartingDirectMessage { request_id, user_id }`
  is the pending state the profile's Send message action renders (disabled,
  `aria-busy`) for that `user_id`; the renderer has no busy flag of its own for
  it. The Room actor settles the slot on every exit before emitting the
  request's outcome: `BasicOperationSucceeded` before `DirectMessageStarted` or
  `DirectMessageMissing`, `BasicOperationFailed` before `OperationFailed`. Its
  `Debug` output redacts `user_id`. Because the slot is shared, a start that
  arrives while another basic operation is in flight is not shown as pending;
  the Room actor still runs it, one command at a time, so a repeated press
  reuses the same direct chat.

### Space child linking settlements (#1007)

Parent-side Space linking runs inside the slot above: as its own
`LinkingSpaceChild` operation (`SetSpaceChild`, the Add existing room action)
or as the parent-Space step of `CreatingRoom`. Its result is recorded in
`AppState.space_child_links`, the latest settlement per `(Space, room)` pair:

```mermaid
stateDiagram-v2
    [*] --> Unsettled
    Unsettled --> Linked: SpaceChildLinkSettled(Linked) [request_id in flight]
    Unsettled --> Failed: SpaceChildLinkSettled(Failed) [request_id in flight]
    Failed --> Linked: SpaceChildLinkSettled(Linked) [retry in flight]
    Failed --> Failed: SpaceChildLinkSettled(Failed) [retry in flight]
    Linked --> Linked: SpaceChildLinkSettled(Linked) [duplicate add in flight]
    Linked --> Unsettled: session views cleared
    Failed --> Unsettled: session views cleared
```

- Settle guard: `SpaceChildLinkSettled { request_id, space_id, child_room_id,
  outcome }` applies only while `request_id` is the in-flight basic operation,
  so an idle-state, stale, or non-admitted duplicate completion is ignored. The
  Room actor dispatches it before `BasicOperationSucceeded` /
  `BasicOperationFailed` (or, for creation, before `BasicOperationSucceeded`),
  so every settled snapshot carries the result.
- `Linked` means the homeserver accepted the parent-side `m.space.child`. The
  reducer also adds the room to that `SpaceSummary.child_room_ids`, because the
  SDK room cache can lag a just-sent state event; the next room-list snapshot
  replaces the list, and the recorded `Linked` keeps the room from reappearing
  as addable in the meantime.
- Creation is not failed by its linking step: the room exists. A failed link
  records `Failed` without an `OperationFailed` for the create request; the
  Tauri `create_room` settlement reports it as `spaceLinkFailure` so the GUI can
  offer Add existing room. An explicit add that fails also emits
  `OperationFailed(RoomOperationFailed { kind })` and records the recoverable
  `basic_operation_failed` error.
- Routing: Core never parses `via` from a room ID (room version 12 IDs have no
  server name). `koushi-sdk::set_space_child` mirrors
  `SpaceService::add_child_to_space`: `Room::route()` for the child, falling back
  to the session's own homeserver when no joined members are loaded yet (a new
  room), then the inverse `m.space.parent` when the account may send it and none
  exists. An inverse failure is a diagnostic token, not an operation failure:
  the parent-side child is the relationship other clients list. A Space whose
  power levels deny `m.space.child` fails `Forbidden` before any request.
- Projection: `SidebarModel.space_add_rooms` (`space_add_rooms_for_state`)
  lists the account's joined, non-DM rooms for the active Space with status
  `available`, `adding` (the in-flight pair), `added` (a parent-side child or a
  recorded `Linked`), or `failed { reason }` (retryable). A child-side
  `m.space.parent` alone never makes a room `added`. React renders these rows
  and may text-filter them; it does not classify rooms or derive status.
- Background repair of parent-only relationships (`missing_space_child_links`)
  uses the same routing but has no request to settle; its failures are
  diagnostic only, and a pair that failed is not retried automatically again in
  that session (Add existing room is the explicit retry).
- A parent-side `m.space.child` with an empty `via` cannot route and is how a
  child is removed, so it does not count as a child: the room is offered as
  `available` and can be repaired or added again.

### Create-room defaults and optional names (#1023)

- Initial access choice: `create_room_defaults_for_state` projects
  `SidebarModel.create_room_defaults` from the active Space. A Space whose synced
  `join_rule` is `public` selects a public room; a private or restricted Space, a
  Space whose rule is not yet known (`None`), and Home select private. This is a
  Koushi product choice, not Element's. The private option keeps its encrypted
  default, so switching from public to private restores it; a public room is
  always requested unencrypted.
- Display name: optional for rooms, required for Spaces. An empty or blank name
  omits `m.room.name`, and the room shows the SDK-calculated display name:
  canonical alias (its localpart) before a member-derived name, then the SDK's
  `Empty Room` fallback. Setting a name later replaces the calculated name.
- Address (#1416): a public room is always created with an address; there is
  no unnamed-public-without-address path, and the address is never derived
  from the room name, so the name stays the human label and the address stays
  the link. Opening a create session gives the Rust create draft a random,
  per-session address suffix (Core generates it and passes it in
  `RoomAccessDraftOpened`, so the reducer stays deterministic). The default
  local part is `default_room_alias_localpart(space, suffix)`: the ASCII slug
  of the attachment Space's Matrix name (at most 24 bytes), or `room` at Home
  or when the name has no ASCII letters or digits, then `-` and six lowercase
  hex characters. `preview_room_address(alias, create_session_id)` resolves an
  unedited address (`alias == None`) to that default for the matching create
  session, and an edited address to itself; an edited empty address is
  `empty`. The dialog shows the full alias read-only with a Change action and
  opens the editor (with `#` and `:server` fixed outside the input) for a
  change or a conflict. The join rule (`public` via the `public_chat` preset)
  and the directory listing do not depend on the alias; Create rejects a
  public room whose address does not resolve with `InvalidRoomAlias`.

### Advisory room address availability (#1006)

The create-room dialog's address check is `AppState.room_address_availability`
(Tauri `ui.room_address_availability`). It is advisory: one homeserver lookup
through the SDK's `Client::is_room_alias_available`, never a reservation.
`CreateRoom` stays authoritative and still reports `AliasInUse`.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Checking: RoomAddressAvailabilityRequested [Ready]
    Checking --> Checking: RoomAddressAvailabilityRequested (newer draft)
    Checked --> Checking: RoomAddressAvailabilityRequested
    Checking --> Checked: RoomAddressAvailabilitySettled [same request_id and full_alias]
    Checking --> Idle: RoomAddressAvailabilityCleared / session views cleared
    Checked --> Idle: RoomAddressAvailabilityCleared / session views cleared
```

- Start: `RoomCommand::CheckRoomAddressAvailability { alias_localpart }`. Core
  resolves the full alias on the account's server with `preview_room_address`;
  an empty or invalid draft dispatches `Cleared` and no lookup. The Room actor
  aborts and joins the previous lookup task before starting the next, and on
  `ClearRoomAddressAvailability`, session clear, and shutdown.
- Settle guard: `Settled` applies only while `Checking` carries the same
  `request_id` and `full_alias`; stale, duplicate, and idle completions are
  ignored.
- Outcomes: `available` (404 `M_NOT_FOUND`), `inUse` (the alias resolved), or
  `unknown` (any other failure, or the 8-second bound). An error is never
  reported as available.
- Suggestion: only `inUse` carries one, from
  `suggest_alternative_room_alias_localpart` (increment a trailing `-N`, else
  append `-2`), validated on the same server. It has not been checked; using it
  changes the draft, and the new address gets its own check.
- The renderer chooses when to ask (400 ms after the shown address stops
  changing) and shows a result only when its `full_alias` is the address shown.
  Create of a public room is enabled only once the shown address has a
  `checked` result that is not `inUse` (#1416): `inUse` shows an inline error
  with the suggestion and opens the address editor, `checking` or a result for
  another address keeps Create disabled, and `unknown` allows Create because
  the check is advisory and Create still reports `AliasInUse`.

## Room Management

Room settings and moderation are Rust-owned state in
`AppState.room_management`. React may render the loaded settings snapshot and
permission facts, but it must not decide whether a setting change or moderation
action is allowed. GUI code dispatches typed room-management commands and waits
for Rust-owned state/events to settle.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Idle: RoomSettingsSnapshotLoaded
    Idle --> PendingSettings: RoomSettingUpdateRequested [Ready + can_edit_settings]
    Idle --> FailedSettings: RoomSettingUpdateRequested [raw pre-send access rejection]
    Idle --> PendingModeration: RoomModerationRequested [Ready + matching permission fact]
    Idle --> PendingRoles: RoomMemberRoleUpdateRequested [Ready + can_edit_roles]
    Idle --> FailedPermissions: RoomSettingUpdateRequested [permission denied]
    Idle --> FailedPermissions: RoomModerationRequested [permission denied]
    Idle --> FailedPermissions: RoomMemberRoleUpdateRequested [permission denied]
    Idle --> Idle: RoomAccessUpdated [advancing property]
    Idle --> Idle: RoomAccessDraftOpened/Reset/TargetMutation [admitted lifetime+scope]
    Idle --> Idle: RoomDirectoryVisibilityObserved [selected room]
    PendingSettings --> PendingSettings: RoomSettingsSnapshotLoaded [same room, preserve accepted-vs-observed]
    PendingSettings --> FailedSettings: RoomSettingUpdateRequested [raw pre-send access rejection]
    PendingSettings --> FailedSettings: RoomSettingUpdateFailed [pre-send rejection settles]
    PendingModeration --> PendingModeration: RoomSettingsSnapshotLoaded [same room]
    PendingRoles --> PendingRoles: RoomSettingsSnapshotLoaded [same room]
    PendingSettings --> Idle: RoomSettingUpdateSucceeded [matching request_id]
    PendingSettings --> FailedSettings: RoomSettingUpdateFailed [matching request_id]
    PendingModeration --> Idle: RoomModerationSucceeded [matching request_id]
    PendingModeration --> FailedModeration: RoomModerationFailed [matching request_id]
    PendingRoles --> Idle: RoomMemberRoleUpdateSucceeded [matching request_id]
    PendingRoles --> FailedRoles: RoomMemberRoleUpdateFailed [matching request_id]
    FailedSettings --> PendingSettings: RoomSettingUpdateRequested
    FailedModeration --> PendingModeration: RoomModerationRequested
    FailedRoles --> PendingRoles: RoomMemberRoleUpdateRequested
    FailedPermissions --> PendingSettings: RoomSettingUpdateRequested [permission now allowed]
    FailedPermissions --> PendingModeration: RoomModerationRequested [permission now allowed]
    FailedPermissions --> PendingRoles: RoomMemberRoleUpdateRequested [permission now allowed]
    PendingSettings --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    PendingModeration --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    PendingRoles --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    FailedSettings --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    FailedModeration --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    FailedRoles --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    FailedPermissions --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
```

- `RoomSettingsSnapshot` carries the selected room id, name, topic, avatar URL,
  join rule, history visibility, `RoomPermissionFacts`, and the room-scoped
  `members` projection. Each member summary includes the Rust-projected
  `display_label`
  (`local alias ?? nonblank room-scoped display_name ?? profile cache/own profile ?? MXID`),
  power level, and role label (`creator`, `administrator`, `moderator`,
  `user`). `display_name` remains the upstream/original name for context. It is
  app-owned DTO data mapped from the SDK before crossing the command/event
  boundary, then refreshed from `AppState.profile` on profile/alias changes.
  GUI member actions must render this room-scoped member snapshot, not the
  global profile cache, and must not derive label or role semantics in React.
- The command surface is `RoomCommand::LoadRoomSettings`,
  `RoomCommand::UpdateRoomSetting`, `RoomCommand::ModerateRoomMember`, and
  `RoomCommand::UpdateRoomMemberRole`.
  Tauri handlers are transport adapters: they allocate a request id, submit the
  typed command, wait for the correlated `RoomEvent`, and do not call SDK
  wrappers directly.
- Setting updates are accepted only with a `Ready` session and the permission
  fact `RoomPermissionFacts::allows_setting_change` names for the change:
  `can_change_join_rule` (send `m.room.join_rules`) for a join-rule change,
  `can_edit_settings` for every other setting. Core's pre-send guard and the
  reducer's admission guard call that one helper, so they cannot disagree
  (#935). Moderation is accepted only
  when the matching permission fact allows the action:
  `can_kick`, `can_ban`, or `can_unban`. Role edits are accepted only when
  `can_edit_roles=true`; success updates the target member's `power_level` and
  `role` in the Rust snapshot.
- Permission-denied requests settle as a failed `permissions` operation before
  SDK mutation. A GUI control may be disabled from the snapshot, but Rust still
  enforces the guard for direct commands and tests.
- A `RoomSettingsSnapshotLoaded` projection for the same room refreshes the
  visible snapshot while preserving any pending settings, moderation, or role
  operation. Loading a different room settings view replaces the selected
  settings state and clears the prior selected-room operation.
- `RoomSettingsLoaded` is an idempotent read terminal. After its correlated event
  progress is observed, an already-matching settings snapshot may settle at the
  baseline generation because RoomActor reliably reduces that snapshot before
  emitting the event. No-event timeouts and mutation operations, including
  `RoomSettingUpdated`, still require their normal terminal/generation evidence.
  The People pane opens from renderer intent before this read settles and never
  changes pane mode from the late completion; a later Threads/panel intent wins.
- Settings and moderation completions are request-correlated. Stale successes,
  stale failures, duplicate completions, and completions for a room that is no
  longer selected are ignored.
- Successful kick/ban completions remove the target from
  `RoomSettingsSnapshot.members` in the Rust reducer when the operation matches
  the selected room. React must wait for this snapshot change and must not
  locally filter member rows after dispatching a moderation command. Unban does
  not synthesize a member row; a later settings/member refresh projects any
  active membership.
- Join rules are projected as the server holds them: `knockRestricted` and
  rules the client does not model (`unknown`) are distinct values, never folded
  into `restricted` or `invite`. The ordinary scalar `RoomSettingChange::JoinRule`
  can carry `public`, `invite`, `knock`, and `private` (`RoomJoinRule::is_settable`);
  the others fail as an invalid setting. A `restricted` rule is settable only
  through `RoomSettingChange::AccessPolicy(RoomAccessPolicy { rule, allow_targets })`
  (#1177): the allow list is canonical (sorted, deduplicated), must hold at
  least one target for `restricted`, must be empty for a non-restricted rule,
  and `knock_restricted`/`private`/`unknown` are not produced by that path.
  `private` stays reserved and is never presented as the Space route.
- Each joined room's own access condition (#1166, #1220) is projected from its
  `m.room.join_rules` as `RoomAccessCondition { join_rule, restricted,
  allow_targets }`. `join_rule` is `None` when the rule content is unavailable,
  so an unsynced rule is never defaulted to `invite` and reported as inspected;
  the room-settings snapshot keeps the SDK's own `invite` default. `restricted`
  is the five-way completeness (not inspected / confirmed empty / membership
  only / membership plus unsupported / unsupported only) and must be carried to
  the pre-send settings read before a restricted rule is written. `allow_targets`
  keeps every distinct target with the kind its local `m.room.create` proves
  (`Space` / `Room` / `Unknown`); only an available, unredacted create event
  with no other type proves an ordinary room, because a redacted pre-v11 create
  event keeps its defaulted fields. The target id stays inside Rust. The sidebar
  resolves ids to display labels and derives `access_space_members_route`, the
  one fact that admits the specific "Space members can join" sentence: exactly
  one distinct target, verified a Space, with a resolvable non-id name. `private`
  is never that route and no raw room id reaches a renderer.
- The access observation (`RoomAccessUpdated`, #1177) reconciles the open
  settings snapshot through one owner, `AppState.room_access_observed`.
  `room_access` is the immediately displayed value (it may hold a local accepted
  change); the observed tuple is the last authoritative/provisional read. Access
  and history advance **independently**: a new observation is compared
  property-by-property against the ledger, and only the property whose own
  observed value moved may overwrite a locally accepted value for that property.
  So an access echo carrying an unchanged old history does not roll back an
  accepted history save, and a history echo carrying an unchanged old access does
  not roll back an accepted access save, in either order. A property that did not
  advance is dropped, and a metadata/order-only access advance (a target-kind or
  completeness change at the same editable policy) never releases an unrelated
  old history value. When the access property advances, the change test uses the
  full canonical policy (rule plus sorted, deduplicated allow targets): an equal
  editable policy advances the authoritative metadata in place instead of
  replacing the locally held order, while a genuine policy change replaces the
  condition. Ordinary rooms reconcile too, not only Spaces. This observation is
  the single installer of the open settings join-rule fact; `SpaceSummary.join_rule`
  is only a room-list carrier (sidebar and address fallbacks) and never installs
  it on its own.
- The pre-send settings read is presentation-preserving but admission is not
  (#1177). `RoomSettingsSnapshotLoaded` keeps a locally accepted access/history
  value that its own observation has not yet advanced, while
  `AppState.room_access_pre_send` records the RAW access condition that read
  actually found. A requested access-policy edit is admitted against the raw
  facts, never the presentation-preserved value, so the reducer's guard agrees
  with Core's own pre-send verdict. When Core rejects a pre-send access policy it
  emits `RoomSettingUpdateRequested` followed by `RoomSettingUpdateFailed`, so the
  operation settles rather than staying pending behind a preserved snapshot.
- A confirmed room's directory publication is read with the SDK
  `get_room_visibility` and installed as `RoomDirectoryVisibilityObserved`
  (#1177) for the open room only: confirmed `Public`/`Private`, and `Failed`
  when the read cannot make a confirmed claim. `Unavailable` is claimed only
  when no room is loaded, and `Loading` is the state before the read lands. The
  field enters `Loading` when the open room changes, while a same-room pre-send
  `RoomSettingsSnapshotLoaded` preserves the publication already read instead
  of resetting it, so the panel does not flicker back to "checking" while a
  setting change re-reads the snapshot. A join-rule write never changes it
  implicitly.
- The create-room access is an explicit optional contract (#1177).
  `CreateRoomOptions.access_policy` (rule plus selected allow Space ids) and
  `history` are optional; omitting both reproduces the legacy presets
  byte-for-byte, including the private-in-Space restricted rule naming the
  attached Space, the V9 room-version pin and the `invited` history default. An
  explicit policy controls the join content and its selected allow Spaces
  independently of the attachment: a selected allow Space need not be the
  attachment, requires no permission on it, and never writes `m.space.child`
  (the separate link command owns that and keeps its own failure report). A
  `public` create with an explicit restricted policy, an explicit policy with
  `invitedOnly`, and an explicitly empty restricted allow list are each rejected
  with a typed `RoomFailureKind` (`PublicRoomWithRestrictedAccess`,
  `ExplicitAccessPolicyWithInvitedOnly`, `EmptyAccessPolicyTargets`) before any
  request is sent. A restricted policy pins a room version that supports it
  (>= 8, today V9). Supplying `history` sends exactly one initial-state event;
  omitting it keeps the legacy default. The private option keeps its
  encryption/invitation draft while public is selected; only the effective
  submitted values are stripped. Membership selection is offered only when the
  room is created in a Space (#1416); a room created at Home is outside every
  Space and chooses between invite-only and public. This is a product choice,
  not a Matrix restriction. Selecting membership in a create draft whose
  target set is empty selects the attachment Space, so the choice labelled with
  that Space's name always names it; the picker still lists the viewer's other
  joined Spaces. The create dialog offers two history choices, `shared`
  (members can read earlier messages) and `invited` (only from when they were
  invited), plus a world-readable checkbox shown only for a public room;
  leaving public drops a world-readable choice back to `shared`.
- A successful local settings change installs its accepted value as a delta, not
  a level copy (#1177). The pre-send read may still lag the SDK echo of the other
  locally editable property, so an access change keeps the locally held history
  value and a history change keeps the locally held access value until the shared
  observation agrees with the read. A successful access change (restricted policy
  or scalar join rule) also reaches `room_access` immediately, so the sidebar and
  header badges update without waiting for the echo; the next authoritative
  observation replaces it.
- SDK state-event mutation calls can return before the SDK room cache reflects
  the sent state event. The SDK adapter must project the submitted setting
  change or member power-level change into the success snapshot or otherwise
  wait for a refreshed cache before emitting `RoomSettingUpdated` /
  `RoomMemberRoleUpdated`; React must not patch the visible settings or role
  state locally.
- The access/history editor owns its selection in Rust, not React (#1177).
  `RoomManagementState.draft` is a serializable `RoomAccessDraft { scope,
  revision, rule, history, touched }`. The complete selected allow set stays in
  an internal, serde-skipped `allow_targets`; only its renderable subset, the
  joined Spaces the picker offers, is serialized as `allowTargets`, so an
  ordinary-room, unknown or unnamed confirmed target never reaches the
  renderer. `revision` increments on every accepted mutation and `touched`
  records a real user choice (the seeded legacy create preset is not touched).
  Typed `RoomAccessDraftRuleSet`, `RoomAccessDraftAllowTargetsSet`,
  `RoomAccessDraftToggleAllowTarget`, `RoomAccessDraftHistorySet`,
  `RoomAccessDraftReset`, and `RoomAccessDraftOpened` actions mutate it. A
  target edit is applied against the draft's CURRENT set, so two rapid edits
  cannot drop one another. `RoomAccessDraftOpened` admits an editor lifetime: a
  room scope only for the loaded room (and another room's load invalidates the
  previous draft synchronously), and a create scope only for a distinct,
  monotonic per-open session id — a retired session's mutation or reset, and a
  stale `Open` at or below the process watermark, are ignored rather than
  recreating or replacing a draft. Outcome notes are derived for the current
  draft by the pure `resolve_room_access_outcome`, never stored in the draft. An
  unchanged draft resolves from the confirmed completeness and target facts, so
  a membership-only guess never replaces an uneditable confirmed condition; a
  proposed membership policy does not erase those facts either. `RoomAccessPreview`
  carries Rust's opaque `canonical_policy_key`, a stable token over the full
  canonical policy that carries no room id, so React attributes a save to that
  policy without re-implementing canonicalization or exposing a preserved
  target identity.
- The renderer requests the access and create previews and caches them per
  selection identity: the scope, the editor context, and a selection key built
  from the draft revision and the confirmed settings it previews (#1417). An
  unrelated `state_generation` change re-requests the preview but keeps the
  preview for the same identity on screen until the newer response lands, so
  typing or sync traffic never collapses the editor and shifts its scroll
  position. A selection change hides the previous identity's preview
  immediately, and only the latest request for the current identity is
  admitted, so an older selection's outcome is never shown.
- An access-policy edit is re-validated against the pre-send settings read
  (#1177). `RoomSettingsSnapshot.access` carries the verified facts and is
  serde-skipped from the IPC wire shape. `RoomAccessCondition::access_policy_rejection`
  admits the edit only when the current restricted allow content is
  `MembershipOnly`/`ConfirmedEmpty` (or the rule is not restricted). It rejects a
  mixed or unsupported-only current condition with
  `RoomFailureKind::UnsupportedPolicyCondition` and an unavailable/uninspected
  condition with `RoomFailureKind::PolicyNotVerified`, mapped to the matching
  `OperationFailureKind`; either rejection writes no state event. Every newly
  selected allow target must additionally be a joined, verified Space
  (`RoomAccessCondition::access_target_rejection`); an existing non-Space
  condition is preserved or its removal is rejected explicitly.
- Failure state stores only coarse `RoomFailureKind` values. Room IDs, user IDs,
  room names/topics, avatar URLs, moderation reasons, raw SDK errors, and event
  identifiers must not appear in `Debug` output or QA stdout.
- Logout, account switch, and session clearing reset `room_management` to its
  default idle state and drop selected-room settings.
- Headless core QA covers this with the `room_management` scenario and
  private-data-free tokens `room_settings=ok`, `permission_guard=ok`,
  `moderation=ok`, `space_access=ok`, `space_add_existing=ok`,
  `space_leave_children=ok`, `knock_room_created=ok`, and
  `knock_join_request=ok`. The lane uses a disposable management
  room so timeline and room/space stages are not disrupted. `space_access=ok`
  proves a disposable Space's join rule switches invite ↔ public for its
  creator, reaches a second member's open settings through sync, is refused for
  that member, and leaves the child room's join rule unchanged; its #1177
  extensions prove an explicit membership create whose target Space the creator
  cannot edit, exactly one server-side `m.room.history_visibility` initial-state
  event, the exact canonical allow set and all four history values read back
  independently, a second client's OPEN settings reconciling to that exact
  target set and to a history change without reload, a restricted restore, and a
  second parent attachment both projected and persisted on the homeserver.
  `space_add_existing=ok` proves a room version 12 (domainless) room with only a
  child-side `m.space.parent` is offered, added through `SetSpaceChild`, and
  projected as added, and that the homeserver then holds a routed
  `m.space.child` for it and for a room created inside the Space (#1007).
  `space_leave_children=ok` proves `LeaveSpace` leaves only the admitted
  children of a disposable Space (a room outside the Space named in the
  command stays joined), then the Space, while an unselected child stays joined.
  `knock_room_created=ok` and `knock_join_request=ok` prove a create with the
  explicit `knock` access policy writes its own `m.room.join_rules` initial
  state (an explicit policy never carries the legacy `private_chat` preset,
  which would win over it) and that a second, SDK-only account's knock request is
  accepted. A create-only `knock_restricted` policy carries a membership allow
  list and pins room version V10; it is not offered to the existing-room editor.
  A pending knock is projected as room member membership `Knocked`, and Room
  Info resolves it with the existing commands: accept invites the requester
  (`InviteUser`), decline kicks the pending membership (`ModerateRoomMember`,
  kick).

## Suggested Space rooms (#1410)

A Space's `m.space.child` events may mark a child `suggested`. Koushi uses the
flag in three Rust-owned places: the Not joined lane, an administrator toggle,
and a one-time opt-in offer to join the suggested rooms after joining a Space.

### Projection

`SpaceChildSummary.suggested` comes from the Space's own synced
`m.space.child` (fresher than `/hierarchy` right after this account changes
it), falling back to the hierarchy's `children_state`.
`SpaceChildrenState.can_edit_suggested` is the account's permission to send
`m.space.child` in the selected Space, loaded with the children under the same
generation. The sidebar's Not joined section orders suggested rooms first
(then by name, then room ID) and carries `RoomListItem.suggested`; React
renders the mark and never sorts.

### Suggested toggle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Saving: SpaceChildSuggestedUpdateRequested [Ready + selected Space + loaded child + can_edit_suggested]
    Failed --> Saving: SpaceChildSuggestedUpdateRequested [same guards]
    Saving --> Idle: SpaceChildSuggestedUpdateSettled(ok) [matching request_id] / child.suggested = requested
    Saving --> Failed: SpaceChildSuggestedUpdateSettled(failure) [matching request_id]
    Saving --> Idle: Space selection changed / session cleared
    Failed --> Idle: Space selection changed / session cleared
```

- One edit at a time per selected Space (`SpaceChildrenState.suggested_edit`);
  a request while `Saving` is ignored. A settlement for another request, or
  after the selection changed (which resets the slice), is inert.
- The write is `koushi-sdk::set_space_child_suggested`: the existing
  `m.space.child` content is re-sent with only `suggested` changed, so `via`,
  `order` and unmodelled fields survive (Element Web's "Mark as suggested").
  A pair with no routed child event is `WrongRoomState` — the toggle never
  links a room — and a Space whose power levels deny `m.space.child` fails
  `Forbidden` before any request.

### Suggested rooms offer

```mermaid
stateDiagram-v2
    [*] --> None
    None --> Offered: SpaceChildrenLoaded [Space recently joined here + >=1 eligible child]
    Offered --> Joining: SuggestedRoomsJoinRequested [same Space + Ready]
    Offered --> None: SuggestedRoomsOfferDismissed [same Space]
    Joining --> None: SuggestedRoomsJoinSettled [matching request_id, every room joined]
    Joining --> Completed: SuggestedRoomsJoinSettled [matching request_id, a room failed]
    Completed --> None: SuggestedRoomsOfferDismissed [same Space]
    Offered --> None: account left the Space / session cleared
    Completed --> None: account left the Space / session cleared
```

- Trigger: `RoomJoinedLocally` and `DirectoryJoinSucceeded` record the joined
  room ID in a bounded recent-join list (`recently_joined_room_ids`, newest 16).
  The first admitted `SpaceChildrenLoaded` for a Space in that list consumes the
  entry, so the offer is made at most once per join and never on later visits
  or after a restart.
- Eligible children: `suggested`, `can_join`, not a Space, membership
  `NotJoined` (never `Left`, `Invited`, `Knocked`, `Banned` or `Unknown`), at
  least one joined member, and not already in the joined room list. Zero
  eligible children makes no offer. Invite-only and knock rooms are therefore
  never offered, and no join rule or invitation is changed.
- `SuggestedRoomsJoinRequested` carries no room list: Core joins exactly the
  offered rooms, in order, one request at a time, each through the same
  residency-guarded join as **Join** (`RoomJoinedLocally` per success). Every
  room settles independently; `SuggestedRoomsJoinSettled` carries one outcome
  per room and a failed room is reported, not retried. While `Joining`, a
  dismissal is ignored.
- Upstream: Element Web shows a "Suggested" label and offers mark/unmark in the
  Space hierarchy; Element X uses suggestions only when adding rooms. Neither
  offers a bulk join after joining a Space; this offer is a deliberate Koushi
  addition and joins nothing without the user's choice.

## Space Members

Space-member membership, role options, and role-update settlement are a
Space-local Rust-owned projection. The selected Space and member generation
fence every load, invite, cancellation, background refresh, and role result;
React owns only the confirmation dialog's visibility and transient focus.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loading: Load [Ready + selected Space]
    Failed --> Loading: Retry load [exact selected Space + generation]
    RoleUpdateFailed --> Loading: Reload [exact selected Space + generation]
    Loading --> Idle: Loaded [matching request + Space + generation]
    Loading --> Failed: Load failed [matching request + Space + generation]
    Idle --> Inviting: Invite [exact generation + child-only target]
    Idle --> CancellingInvite: Cancel invite [exact invited target]
    Idle --> UpdatingRole: Update role [exact revision/current option + confirmation]
    Inviting --> Idle: Settled + authoritative projection
    CancellingInvite --> Idle: Settled + authoritative projection
    Inviting --> Failed: Failure
    CancellingInvite --> Failed: Failure
    UpdatingRole --> Idle: Sent revision + requested target + untouched unrelated fields
    UpdatingRole --> RoleUpdateFailed: Forbidden/Stale/Network/Timeout/Invalid/SDK
    RoleUpdateFailed --> UpdatingRole: Exact retry [same Space/user/generation/requested power + current revision/current target power]
    RoleUpdateFailed --> Idle: Background projection proves requested level [any revision]
    Failed --> Idle: Matching authoritative refresh
    Loading --> Idle: Selection/session cleanup / clear projection
    Idle --> Idle: Selection/session cleanup / clear projection
    Inviting --> Idle: Selection/session cleanup / clear projection
    CancellingInvite --> Idle: Selection/session cleanup / clear projection
    UpdatingRole --> Idle: Selection/session cleanup / clear projection
    RoleUpdateFailed --> Idle: Selection/session cleanup / clear projection
    Failed --> Idle: Selection/session cleanup / clear projection
```

- `Load` is admitted only for a Ready session with the exact selected Space and
  generation. Matching request, Space, and generation are required for every
  load, invite, cancellation, and role settlement; late or duplicate results
  are inert. Selection, lock, logout, account replacement, and session cleanup
  clear the projection and return the operation to `Idle`.
- Invite and load admission reject `UpdatingRole`; invite also rejects
  `RoleUpdateFailed`, while an explicit **Reload roles** action admits the
  documented `RoleUpdateFailed → Loading` recovery for the same Space and
  generation. These guards prevent either command from replacing a correlated
  role settlement.
- A role command is admitted only from `Idle` or its exact retryable
  `RoleUpdateFailed` state, for the same Space/user/generation/requested power
  identity as the failed attempt. The retry's expected revision and current
  target power come from the current Rust projection, whose revision, target
  power, and Rust-projected option must still match the command; SDK preflight
  remains authoritative. The confirmation bit is required for an
  administrator grant or removal. Generic invite/cancel/load `Failed` states
  do not admit a role command.
- `role_options` and `can_edit_roles` are derived from direct Space power-level
  state in Rust. Child-room completion is not an authorization input: an
  incomplete child projection is reported only as Rust-owned completeness
  counts (no UI syncing notice) while an authorized role control remains
  enabled. Child-only and invited entries never receive role
  options.
- A matching authoritative success installs the full fresh Space Members
  projection before settling `Idle`; React must not patch the target role.
  Forbidden, stale, network, timeout, invalid, and SDK outcomes preserve the
  authoritative role/options and enter `RoleUpdateFailed`. The failed
  attempt's original expected revision/current power are not retry fences: a
  retry must use the current projected revision and target power, while
  preserving the same Space/user/generation/requested-power identity. A
  background projection may settle that failure
  to `Idle` when the requested level is proven at the sent revision or any
  later authoritative revision; while `UpdatingRole`, background refresh may
  replace member data but keeps the correlated operation pending.

## Public Directory

Public room directory state is Rust-owned and split into three independent
submachines so a query result can stay visible while a preview is open or a
join is pending or failed:

```mermaid
stateDiagram-v2
    [*] --> QueryClosed
    QueryClosed --> Querying: DirectoryQueryRequested
    Querying --> Results: DirectoryQuerySucceeded [matching request_id]
    Querying --> Failed: DirectoryQueryFailed [matching request_id]
    Results --> Querying: DirectoryQueryRequested
    Failed --> Querying: DirectoryQueryRequested
    Querying --> QueryClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
    Results --> QueryClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
    Failed --> QueryClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
```

```mermaid
stateDiagram-v2
    [*] --> PreviewClosed
    PreviewClosed --> Loading: DirectoryPreviewRequested
    Loading --> Ready: DirectoryPreviewLoaded [matching request_id]
    Loading --> PreviewFailed: DirectoryPreviewFailed [matching request_id, target, via_servers]
    Ready --> Loading: DirectoryPreviewRequested
    PreviewFailed --> Loading: DirectoryPreviewRequested
    Loading --> PreviewClosed: DirectoryPreviewDismissed/DirectoryJoinRequested
    Ready --> PreviewClosed: DirectoryPreviewDismissed/DirectoryJoinRequested
    PreviewFailed --> PreviewClosed: DirectoryPreviewDismissed/DirectoryJoinRequested
    Loading --> PreviewClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
    Ready --> PreviewClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
    PreviewFailed --> PreviewClosed: LogoutRequested/SwitchAccountRequested/SessionCleared
```

```mermaid
stateDiagram-v2
    [*] --> JoinIdle
    JoinIdle --> Joining: DirectoryJoinRequested
    Joining --> JoinIdle: DirectoryJoinSucceeded [matching request_id]
    Joining --> JoinFailed: DirectoryJoinFailed [matching request_id, alias, via_server]
    JoinFailed --> Joining: DirectoryJoinRequested
    Joining --> JoinIdle: LogoutRequested/SwitchAccountRequested/SessionCleared
    JoinFailed --> JoinIdle: LogoutRequested/SwitchAccountRequested/SessionCleared
```

- `AppState.directory.query` carries `Closed`, `Querying`, `Results`, or
  `Failed`. Results include `DirectoryRoomSummary` rows, canonical alias when
  supplied by the homeserver, and an optional pagination token. React must not
  synthesize query completion, pagination, or failure state.
- `AppState.directory.preview` carries `Closed`, `Loading`, `Ready`, or
  `Failed`. Every stage keeps the `room_id_or_alias` and `via_servers` that
  were used, because the join that follows must reuse exactly what resolved
  the preview. `Ready` carries a `DirectoryRoomPreview` whose `joinability`
  and `membership` are coarse Rust-owned buckets; React renders them and must
  not derive join legality from a raw join rule.
- `AppState.directory.join` carries `Idle`, `Joining`, or `Failed`. The target
  is `#alias:server` or `!id:server` with an optional list of via servers; a
  public space frequently has no canonical alias, so GUI code falls back to
  the room id rather than leaving a result findable but unjoinable.
- Query, preview, and join actions are accepted only with a `Ready` session.
  Stale query completions are ignored unless their `request_id` matches the
  current `Querying` state. A preview load is accepted only when its
  `request_id` matches the current `Loading` state; a preview failure must
  additionally match the target and via servers. Join success is accepted only
  when its `request_id` matches the current `Joining` state; join failure is
  accepted only when its `request_id`, target, and via servers match.
- Requesting a join closes the preview: the decision has been made, so the
  dialog must not outlive it.
- `RoomActor` routes `RoomCommand::QueryDirectory` through the SDK public-room
  directory API and emits `RoomEvent::DirectoryQueryCompleted` on success.
  `RoomCommand::PreviewJoinTarget` routes through the SDK room-preview API and
  emits `RoomEvent::DirectoryPreviewLoaded`.
  `RoomCommand::JoinDirectoryRoom` routes through SDK join-by-id-or-alias
  APIs and emits `RoomEvent::RoomJoined` on success. Failures are coarse
  `RoomFailureKind` / `OperationFailureKind` values only; raw SDK errors,
  aliases, server names, query text, and page tokens must not appear in Debug
  output or QA stdout.
- Logout, account switch, or session clear resets all three submachines to
  `query=Closed`, `preview=Closed`, and `join=Idle`.
- Headless core QA covers query and join with the `directory` scenario and
  private-data-free tokens `directory_query=ok` and `directory_join=ok`.

## Package A Auth And Security

OIDC/MAS, device sessions, shared UIA, key-management, account management, and
QR login are Rust-owned state machines. Their reducer state contains only
request ids, coarse failure kinds, capability facts, counts, and operation
status. Tokens, passphrases, recovery keys, device ids, IP addresses, exported
room-key file contents, account-management secrets, and rendezvous secrets are
command-boundary values only.

Auth discovery and login-method projection:

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Discovering: LoginDiscoveryRequested
    Ready --> Discovering: LoginDiscoveryRequested
    Failed --> Discovering: LoginDiscoveryRequested
    Discovering --> Ready: LoginDiscoverySucceeded
    Discovering --> Failed: LoginDiscoveryFailed
```

- `LoginDiscoverySucceeded` stores login flow kinds, delegated OIDC
  compatibility, optional display labels, a delegated registration link, and
  whether the OAuth server lets an attempt start with creating an account
  (`can_create_account`, from `prompt_values_supported` in its metadata).
  It never owns the authenticated session's account-management destination and
  does not carry access tokens, refresh tokens, or OAuth authorization artifacts.
- `StartOidcLogin` carries the user's bounded `DelegatedAuthMethod` (`OAuth` or
  `Sso`) plus an optional chosen `device_display_name` (#2158) and creates the
  selected delegated flow through the SDK. It leaves the discovered login
  methods as they are, so the sign-in screen keeps them, and the way to cancel,
  while the browser is open; a failed start is a failed request. It also carries
  the redirect URI: each desktop app registers a scheme of its own, so that two
  apps on one computer never receive each other's callback. With
  `create_account` the OAuth server first shows its page for a new account
  (`prompt=create`); the attempt and its callback are otherwise the same, so
  the new account is signed in without a second step. The flow is an
  authorization-code flow with PKCE, or the legacy SSO redirect. The internal
  Tauri waiter receives the full authorization event and opens its exact HTTP(S),
  userinfo-free URL with the native opener; the WebView event projection
  contains only `request_id`, and the command response contains only settlement
  plus `launched`, `invalid_authorization_url`, or `browser_launch_failed`.
  `OAuth` falls back to the legacy SSO redirect **only** for the classified
  unsupported-method condition (the authorization-server metadata endpoint
  reports the endpoint is not implemented); transport, timeout,
  metadata-validation, client-registration, and server-response failures are
  surfaced as a typed, privacy-safe failure and never switch the method
  silently. A new start always replaces a retained attempt: it retires the old
  one with `BrowserCancellation` cleanup evidence and creates fresh SDK
  authorization state, so an expired URL is never replayed. `CancelOidcLogin`
  retires the pending attempt explicitly and idempotently, and a callback for a
  retired attempt is fenced to `AuthFailureKind::Cancelled`. Changing the typed
  Matrix ID, homeserver, or device name retires the pending attempt the same way.
  `CompleteOidcLogin` consumes the callback in `AccountActor`, applies the
  chosen device display name (or the platform default when none was chosen),
  persists the session in the credential store, restores it into the encrypted
  per-account SDK store, and then emits `LoginSucceeded`. Logout/change-homeserver
  retires the pending flow with `BrowserCancellation` cleanup evidence.
- `LoginDiscoveryFailed` stores only `AuthFailureKind`; raw discovery responses,
  homeserver error bodies, and SDK errors do not enter snapshots.
- Login failure classification (#1268): the SDK boundary classifies a password /
  OAuth / SSO failure into a bounded `AuthFailureDetail` (authentication method,
  stage, transport vs received response, optional HTTP status, optional
  allowlisted Matrix error kind, optional server retry hint in whole seconds,
  retryable) instead of matching error text.
  Core derives the coarse `LoginFailureKind`, the UI `AuthFailureKind`, the
  cleanup evidence, and the diagnostic fields from that value; no substring of
  an SDK error, response body, token, callback URL, account identifier, or server
  URL is ever inspected, stored, or recorded. Visible guidance comes from the
  bounded `reason` on the `login_failed` `AppError`, which React maps to
  localized copy. The diagnostic event reuses the #1265 bounded vocabulary
  (`method`, `stage`, `transport`, `httpStatus`, `matrixErrorKind`,
  `retryAfterSecs`, `retryable`).
- Discovery completion actions are accepted only while the reducer is still
  `Discovering` the same homeserver. Late completions from older discovery
  requests are ignored.
- The sign-in target is a server name or homeserver URL, mirroring the SDK's
  `ServerNameOrHomeserverUrl`. A bare server name (no URL path) is resolved
  through `/.well-known/matrix/client` and falls back to the input when the
  document is missing or invalid; a URL with a path is used as-is. Discovery,
  password login, and OIDC start all resolve the same way in `koushi-sdk`, so
  `@alice:example.org` signs in on the delegated homeserver (#1101). The
  renderer derives that target from the Matrix ID's server name unless the user
  explicitly chooses a server, and only offers single sign-on from a discovery
  result for its current target.

Active-session account management:

```mermaid
stateDiagram-v2
    [*] --> Unavailable
    Unavailable --> Available: DestinationResolved [exact active SessionInfo, HTTP(S)]
    Available --> Unavailable: auth lock/trust quarantine/logout/account switch/session replacement/session cleanup
    Unavailable --> Unavailable: absent/failure/stale completion
```

- `AppState.account_management_url` is the sole UI-facing destination. The
  AccountActor owns one bounded task after promotion and accepts completion only
  for its current task generation and exact `SessionInfo`.
- Every active session first resolves public upstream SDK server metadata and
  its devices-list account action, including password and SSO sessions on
  servers that delegate account management to an authentication service.
  The metadata request uses the client well-known timeout. If metadata has no
  usable destination, non-OAuth sessions narrowly fetch the active homeserver's
  well-known client document, accepting finalized `m.authentication` and legacy
  `org.matrix.msc2965.authentication`. OAuth sessions do not use that fallback.
  Only credential-free HTTP(S) account URLs are admitted.
- Missing, malformed, unsafe, or unreachable metadata leaves the capability
  unavailable and never fails login, restore, verification, or normal runtime.
- Account Settings renders **Manage account & devices** only while available,
  in Account management and in the current Session action row above Other
  sessions. Both open the same server-owned destination in the system browser.
  Koushi has no remote-device rename state machine. Signing out other sessions
  belongs to the server destination whenever one is available; only a native
  Matrix session without a destination signs them out in Koushi (see
  **Sign out other sessions** below, #2304). Current-device diagnostics/name
  repair and explicit rejected-provisional-device cleanup remain local.
- Own-session check (#1505) is a read-only inventory, not a management surface.
  After promotion and proven sync connectivity, the AccountActor loads the
  encrypted per-account last-check time and arms one timer: due at once when the
  account was never checked, otherwise 24 hours after the last successful check.
  Device-list changes never trigger a check; restarts and new logins inside the
  24-hour window stay suppressed. A due check reads the account's own devices
  through public SDK APIs, persists the check time, re-arms for 24 hours, and
  reduces `OwnSessionsChecked`; a failed check retries after 30 minutes without
  persisting. Trust-gate demotion stops the normal runtime children and retires
  the check (timer, task, and cached other-session inventory); re-promotion
  with proven sync connectivity re-arms it from the persisted last-check time.
  A due notification while the session is not promoted retires the schedule
  instead of leaving it unarmed, and a schedule whose timer and task are both
  gone is re-armed on the next promotion or connectivity edge. Completions are
  accepted only for the current timer generation, and logout, switch, or
  runtime stop retire the timer, task, and cached inventory.
- `OwnSessionsChecked` replaces `E2eeTrustState.devices` (display name, last
  seen, current flag, trust level) only while the session is `Ready`. It sets
  `unverified_own_sessions_alert` (total and non-current unverified counts) only
  when the current session is verified and at least one other session is not
  verified; otherwise it clears the alert. `UnverifiedOwnSessionsAlertDismissed`
  clears only the alert. The popup names the account and points to Settings →
  Sessions, and to **Manage account & devices** only while that destination is
  available; it never signs sessions out itself.

Shared UIA and local account operations:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Working: AccountManagementRequested [Ready]
    Succeeded --> Working: AccountManagementRequested [Ready]
    Failed --> Working: AccountManagementRequested [Ready]
    Working --> AwaitingUia: AccountManagementUiaRequired [matching request_id]
    Working --> Succeeded: AccountManagementSucceeded [matching request_id]
    AwaitingUia --> Succeeded: AccountManagementSucceeded [matching request_id]
    AwaitingUia --> Working: AccountManagementAuthSubmitted [matching request_id, flow_id]
    Working --> Failed: AccountManagementFailed [matching request_id]
    AwaitingUia --> Failed: AccountManagementFailed [matching request_id]
```

- UIA continuation state carries only a local `flow_id`, request id, operation
  enum, and coarse failure kind. Passwords, auth sessions, and identity-server
  secrets remain in the account actor or native adapter.
- `AccountManagementRequested` is accepted only from `Idle`, `Succeeded`, or
  `Failed` while the session is `Ready`; `Working` and `AwaitingUia` refuse
  every new start. Runtime requires reducer acceptance for `ChangePassword`,
  `DeactivateAccount`, `SignOutOtherSessions`, and
  `SubmitAccountManagementUia`: a refused projection emits exactly one
  correlated `OperationFailed` (`AccountOperationFailed` with `Unsupported`
  in a `Ready` session, `SessionRequired` without one) and never reaches the
  AccountActor. The actor also refuses a new start while a UIA continuation
  is pending, and the GUI disables its account-management controls while
  `Working` or `AwaitingUia`, keeping only the matching UIA form available.
- `AccountManagementAuthSubmitted` is accepted only from `AwaitingUia` when both
  `request_id` and `flow_id` match the pending UIA state. It transitions back to
  `Working` with the original password-change or deactivation operation so the
  account actor can retry with supplied auth.
- Deactivation (#1503) carries an optional password on
  `AccountCommand::DeactivateAccount`; the reducer never sees it. The account
  actor first sends the request without auth (Element X order). If the server
  answers with a UIA challenge and a password was supplied, the actor retries
  once with `m.login.password` auth and the challenge session, staying in
  `Working`. A second challenge ends in `Failed` with `Forbidden` (wrong
  password) instead of `AwaitingUia`. Without a password the existing
  `AwaitingUia` path applies.
- `AccountManagementCapabilities.deactivate_account` is `Enabled` only for
  native Matrix (password/UIA) sessions, as in Element X. OAuth/MAS accounts
  deactivate through the server's account-management page, so the GUI hides
  its deactivation entry point.
- Sign out other sessions (#2304) is the shared-UIA operation
  `SignOutOtherSessions`. Koushi deliberately goes beyond Element X here (it
  has no native device sign-out) for servers such as Tuwunel that offer no
  account-management page, following Element Web's `/delete_devices` flow but
  answering only the password stage.
- Availability and auth capability are Rust-owned (#2304 / #2307). Destination
  discovery settles as `Present`, `Absent`, or `Unresolved`; `Absent` requires
  the authorization-server metadata request to report the endpoint unimplemented
  and the well-known client document to be missing (404) or to name no
  authentication service. Every failure, timeout, or unusable named service is
  `Unresolved`. With the destination, the account actor reduces
  `OtherSessionsSignOutAvailabilityResolved { info, auth }`, where `auth` is
  `Some(OtherSessionsSignOutAuth::Password)` for `Absent` on a native Matrix
  session with password capability (password login or legacy unknown native
  session), `Some(OtherSessionsSignOutAuth::NoPassword)` for `Absent` on a
  native Matrix session created without a password (SSO or token login), and
  `None` otherwise (server destination present/unresolved or delegated OAuth).
  The reducer accepts it only for the exact `Ready` session and stores it as
  `AccountManagementCapabilities.sign_out_other_sessions` (`Unknown`,
  `Enabled { auth }`, or `Disabled`); capability reloads keep it and session
  teardown clears it. Settings → Sessions renders per-session **Sign out** and
  **Sign out all unverified sessions** only while it is `Enabled`, and collects
  a password up front when `auth` is `Password` (the session has a password
  capability), or after the server asks for one. Until then a `NoPassword`
  session is told that no password is needed. A challenge without an
  `m.login.password` flow fails as `Unsupported` and never adds a password
  field (#2634).
  The popup and hint name Settings →
  Sessions, the server destination, or another Matrix client according to the
  same facts.
- `AccountCommand::SignOutOtherSessions` carries Device IDs from the
  Rust-projected list and the optional password collected by the confirmation
  dialog; neither enters reducer state, and its `Debug` shows only the ID count.
  Before any request the actor re-checks the settled auth capability for the
  current session and rejects with `Failed`/`Unsupported` an empty list, the
  active session's own Device ID, or any ID outside the last settled own-session
  inventory, then deduplicates. It calls `/delete_devices` without auth. On a
  UIA challenge whose flows include exactly `[m.login.password]`, a supplied
  password is used for one retry with the challenge session, as deactivation
  does; a challenge without that flow ends in `Failed`/`Unsupported` without
  sending the password; a second challenge ends in `Failed`/`Forbidden`. A
  `NoPassword` (SSO/token) session without a password ends a password challenge
  in `Failed`/`Forbidden` without emitting `AwaitingUia` or keeping pending
  state; the dialog then collects the password and submits a new command
  (#2634). Without a password on a `Password`-capable session
  the `AwaitingUia` path applies and the validated IDs stay in the actor's
  pending UIA entry, which logout and account switch clear. Rate limiting maps
  to `RateLimited` and transport failure to `Network`. The endpoint is one
  request, so there is no partial success.
- Success reduces `AccountManagementSucceeded` and makes the own-session check
  due at once, aborting any in-flight check first, so the device list and alert
  are replaced only by a fresh server inventory, never edited optimistically.

Soft-logout re-authentication (MSC2697):

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Authenticating: SoftLogoutReauthRequested [Ready]
    Authenticating --> Succeeded: SoftLogoutReauthSucceeded [matching request_id]
    Authenticating --> Failed: SoftLogoutReauthFailed [matching request_id]
    Authenticating --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
    Succeeded --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
    Failed --> Idle: LogoutRequested/SessionLocked/SwitchAccountRequested/SessionCleared
```

- Soft-logout re-auth is accepted only for a `Ready` session and only while no
  re-auth is already in flight. The reducer state carries only a request id and a
  coarse `AuthFailureKind` on failure.
- Passwords and session secrets stay inside `CoreCommand::Account` /
  `AccountActor`; `SoftLogoutReauthState` never stores credentials, access
  tokens, or raw SDK errors.
- `SoftLogoutReauthSucceeded` leaves the session `Ready` and restores sync once
  the account actor has persisted the refreshed session into the existing
  per-account store.
- Logout, lock, account switch, and session clearing reset soft-logout re-auth
  to `Idle` and emit `SoftLogoutReauthChanged` only when non-default state was
  present.

E2EE key management:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Exporting: RoomKeyExportRequested [Ready]
    Exported --> Exporting: RoomKeyExportRequested [Ready]
    Failed --> Exporting: RoomKeyExportRequested [Ready]
    Exporting --> Exported: RoomKeyExported [matching request_id]
    Exporting --> Failed: RoomKeyExportFailed [matching request_id]
```

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Importing: RoomKeyImportRequested [Ready]
    Imported --> Importing: RoomKeyImportRequested [Ready]
    Failed --> Importing: RoomKeyImportRequested [Ready]
    Importing --> Imported: RoomKeyImported [matching request_id]
    Importing --> Failed: RoomKeyImportFailed [matching request_id]
```

`RoomKeyImportRequested` has two producers: `AccountCommand::ImportRoomKeys` (an Element-format
file the user picked) and `AccountCommand::ImportMigratedRoomKeys` (keys the desktop adapter staged
from another local Matrix app, #1871). Both settle through the same transitions; see
[element-key-import.md](element-key-import.md).

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> SettingUp: SecureBackupSetupRequested [Ready, no passphrase change Changing/Changed]
    Enabled --> SettingUp: SecureBackupSetupRequested [Ready, no passphrase change Changing/Changed]
    Failed --> SettingUp: SecureBackupSetupRequested [Ready, no passphrase change Changing/Changed]
    SettingUp --> RecoveryKeyReady: SecureBackupRecoveryKeyReady [matching request_id]
    SettingUp --> Failed: SecureBackupSetupFailed [matching request_id]
    RecoveryKeyReady --> Enabled: SecureBackupRecoveryKeyConfirmed [matching reveal id]
    Enabled --> RecoveryKeyReady: SecureBackupRecoveryKeyConfirmFailed [matching reveal id, no other key flow]
```

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Changing: SecureBackupPassphraseChangeRequested [Ready, no setup SettingUp/RecoveryKeyReady]
    Failed --> Changing: SecureBackupPassphraseChangeRequested [Ready, no setup SettingUp/RecoveryKeyReady]
    Changed --> Idle: SecureBackupRecoveryKeyConfirmed [matching reveal id]
    Changing --> Changed: SecureBackupPassphraseChanged [matching request_id]
    Changing --> Failed: SecureBackupPassphraseChangeFailed [matching request_id]
```

- Room-key export/import state carries only request ids, available counts, and
  coarse `TrustOperationFailureKind`. `exported_sessions` may be unknown when
  the public SDK export API does not return a count. File paths, passphrases,
  and file contents are native/Tauri/account-actor boundary values.
- Manual room-key file transfer uses the Matrix key-export file format that
  Element clients use. Koushi must not wrap the encrypted Megolm session data
  in a custom JSON/archive format, and must not parse/decrypt the export file
  only to derive UI metadata.
- Secure-backup setup and passphrase-change state report recovery-key
  delivery status. Recovery-key material reaches reducer state and the live DTO
  snapshot only in the reveal states (`RecoveryKeyReady`/`Changed`, #927; the
  identity bootstrap reuses `RecoveryKeyReady`, #1049);
  it never reaches React component state, logs, QA tokens, or issue comments.

QR login:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> CheckingCapability: QrLoginCapabilityCheckRequested
    Unavailable --> CheckingCapability: QrLoginCapabilityCheckRequested
    Failed --> CheckingCapability: QrLoginCapabilityCheckRequested
    Verified --> CheckingCapability: QrLoginCapabilityCheckRequested
    CheckingCapability --> Unavailable: QrLoginUnavailable [matching request_id]
    Idle --> Displaying: QrLoginDisplayRequested
    CheckingCapability --> Displaying: QrLoginDisplayRequested
    Unavailable --> Displaying: QrLoginDisplayRequested
    Failed --> Displaying: QrLoginDisplayRequested
    Verified --> Displaying: QrLoginDisplayRequested
    Displaying --> Scanning: QrLoginScanStarted [matching request_id]
    Displaying --> Verified: QrLoginVerified [matching request_id]
    Scanning --> Verified: QrLoginVerified [matching request_id]
    CheckingCapability --> Failed: QrLoginFailed [matching request_id]
    Displaying --> Failed: QrLoginFailed [matching request_id]
    Scanning --> Failed: QrLoginFailed [matching request_id]
```

- QR login state contains no rendezvous secret, QR payload, scanned code, or
  device id. Those values stay in the auth actor/native adapter until a later
  typed non-secret capability DTO is approved.
- Logout, account switch, lock, or session clear resets Package A session-bound
  submachines and emits the matching UI events only when non-default state was
  present.

## E2EE Trust, Verification, And Key Backup

Account-level E2EE trust UX is Rust-owned state in `AppState.e2ee_trust`.
React may render verification, cross-signing, key-backup, device-trust, and
identity-reset state, but it must not decide completion, retry, failure, or
trust semantics locally.

Verification flow:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Requested: VerificationRequested [initiator them] / VerificationRequestSent [initiator us]
    Done --> Requested: VerificationRequested / VerificationRequestSent
    Failed --> Requested: VerificationRequested / VerificationRequestSent
    Requested --> Accepted: VerificationAccepted [matching request_id]
    Requested --> SasPresented: VerificationSasPresented [matching request_id]
    Accepted --> SasPresented: VerificationSasPresented [matching request_id]
    SasPresented --> SasPresented: VerificationSasPresented [matching request_id]
    SasPresented --> Confirming: VerificationConfirmed [matching request_id]
    Requested --> Idle: VerificationCancelled(User) [matching request_id]
    Accepted --> Idle: VerificationCancelled(User) [matching request_id]
    SasPresented --> Idle: VerificationCancelled(User) [matching request_id]
    Confirming --> Idle: VerificationCancelled(User) [matching request_id]
    SasPresented --> Failed: VerificationCancelled(Mismatch) [matching request_id]
    Confirming --> Failed: VerificationCancelled(Mismatch) [matching request_id]
    Requested --> Done: VerificationCompleted [matching request_id]
    Accepted --> Done: VerificationCompleted [matching request_id]
    SasPresented --> Done: VerificationCompleted [matching request_id]
    Confirming --> Done: VerificationCompleted [matching request_id]
    Requested --> Failed: VerificationFailed [matching request_id]
    Accepted --> Failed: VerificationFailed [matching request_id]
    SasPresented --> Failed: VerificationFailed [matching request_id]
    Confirming --> Failed: VerificationFailed [matching request_id]
```

- `Requested` and `Accepted` record the `initiator` (#1024). An incoming
  request (`VerificationRequested`, initiator `them`) offers Accept/Decline;
  our own request (`VerificationRequestSent`, initiator `us`: a device request
  or **Verify user**) only waits for the other side and can be cancelled.
  For our own request, `VerificationAccepted` is the actor's projection of the
  other side's acceptance. All `VerificationRequested*` actions require a
  Ready session and an idle/settled flow, so a session still at the
  verification gate (`SessionState::Verifying`) keeps its own-device SAS flow
  unchanged, and a request the reducer refuses is not routed to the actor.

Cross-signing status:

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Bootstrapping: BootstrapCrossSigningRequested
    Missing --> Bootstrapping: BootstrapCrossSigningRequested
    NotTrusted --> Bootstrapping: BootstrapCrossSigningRequested
    Failed --> Bootstrapping: BootstrapCrossSigningRequested
    Trusted --> Bootstrapping: BootstrapCrossSigningRequested
    Bootstrapping --> Failed: BootstrapCrossSigningFailed [matching request_id]
    Unknown --> Missing: CrossSigningStatusChanged
    Unknown --> Trusted: CrossSigningStatusChanged
    Unknown --> NotTrusted: CrossSigningStatusChanged
    Bootstrapping --> Trusted: CrossSigningStatusChanged
```

- While cross-signing bootstrap is pending, non-success
  `CrossSigningStatusChanged` projections are ignored so a later correlated
  `BootstrapCrossSigningFailed` can still settle the operation. `Trusted`
  remains the uncorrelated success projection produced by the bootstrap result
  path.

Key-backup status:

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Enabling: EnableKeyBackupRequested
    Disabled --> Enabling: EnableKeyBackupRequested
    Failed --> Enabling: EnableKeyBackupRequested
    Enabled --> Enabling: EnableKeyBackupRequested
    Enabling --> Enabled: KeyBackupEnabled [matching request_id]
    Enabling --> Failed: KeyBackupFailed [matching request_id]
    Unknown --> Restoring: RestoreKeyBackupRequested
    Disabled --> Restoring: RestoreKeyBackupRequested
    Enabled --> Restoring: RestoreKeyBackupRequested
    Failed --> Restoring: RestoreKeyBackupRequested
    Restoring --> Restoring: KeyBackupRestoreProgress [matching request_id]
    Restoring --> Enabled: KeyBackupRestored(Some(version)) [matching request_id]
    Restoring --> Unknown: KeyBackupRestored(None) [matching request_id]
    Restoring --> Failed: KeyBackupFailed [matching request_id]
```

Identity reset:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Resetting: ResetIdentityRequested
    Failed --> Resetting: ResetIdentityRequested
    Resetting --> AwaitingAuth: ResetIdentityAuthRequired [matching request_id]
    AwaitingAuth --> Resetting: ResetIdentityAuthSubmitted [matching request_id]
    AwaitingAuth --> Failed: ResetIdentityCancelled [matching request_id]
    AwaitingAuth --> Failed: ResetIdentityTimedOut [matching request_id]
    Resetting --> Idle: ResetIdentityCompleted [matching request_id]
    AwaitingAuth --> Idle: ResetIdentityCompleted [matching request_id]
    Resetting --> Failed: ResetIdentityFailed [matching request_id]
    AwaitingAuth --> Failed: ResetIdentityFailed [matching request_id]
```

- Every transition requires a Ready session, or for the identity reset
  `AwaitingVerification` of an existing identity, unless it is a stale settle signal
  ignored from an already-reset state. Signed-out, restoring, locked, and
  logging-out states ignore E2EE trust actions.
- Session-view clearing transitions (`LogoutRequested`, `SessionLocked`,
  `SwitchAccountRequested`, provisional rejection, and recovery-required entry)
  reset `AppState.e2ee_trust` to its default private-data-free unknowns and emit
  `E2eeTrustChanged` when trust state was non-default. The same atomic cleanup
  emits `InviteWorkflowChanged` and `FocusedContextChanged` only when those
  projections were non-default. Verification targets from one account must not
  remain visible in snapshots for another account or a signed-out/locked surface.
- Verification start is accepted only when no verification is active
  (`Idle`, `Done`, or `Failed`). A second request while `Requested`,
  `Accepted`, `SasPresented`, or `Confirming` is ignored.
- Identity reset auth waits expose a Rust-owned `CancelIdentityReset` command
  and actor-owned timeout. Both settle the matching `AwaitingAuth` flow to
  `Failed` with `Cancelled` or `Timeout`; stale flow ids are ignored and must
  not cancel a newer SDK continuation.
- All settle/progress actions are request-correlated. Stale request ids are
  ignored and must not clobber an active verification, cross-signing bootstrap,
  backup enable/restore, or identity reset.
- Verification cancellation carries a Rust-owned reason. User decline/cancel
  returns the flow to `Idle`; SAS mismatch sends the SDK's mismatched-SAS
  cancellation and settles the reducer as `Failed { kind: Mismatch }`.
- Verification follow-up commands carry both a command `request_id` and a
  verification `flow_id`. The reducer state's `request_id` field is the flow
  id used for stale-flow guards; command `request_id` remains only for command
  submission/failure correlation. Incoming SDK-originated verification requests
  use a reserved Rust-owned flow-id namespace, so React never synthesizes or
  owns verification discovery state.
- `AccountActor` records private-safe wait-state diagnostics for each
  device-verification `flow_id`. The `core.sas_verification` stream may expose
  only closed tokens and counts such as `waiting_for=recipient_devices`,
  `to_device_delivery`, `remote_accept`, `sas_start`, `mac`,
  `cross_signing_settlement`, or `normal_sync_resume`; terminal diagnostics
  include the last known `waiting_for` token when available. Recovery-key flows
  use a distinct private-safe `core.recovery_verification` diagnostic source
  with `flow_type=recovery_key`.
- Incoming SDK-originated verification observations are idempotent by the full
  `VerificationTarget` (peer and device) plus SDK flow id. `AccountActor`
  ignores only an exact target-and-flow replay; a different target or flow,
  including the same opaque flow id from another peer or device, is explicitly
  cancelled as a conflict while another verification is active. A pre-SAS
  own-user verification also counts as active and owns the shared request
  observer/continuation slots; because it exposes no incoming replay identity,
  every incoming request conflicts and is cancelled before adoption.
- Incoming SDK-originated verification request admission is fenced by session
  identity, not by observer-instance generation. A request is admitted exactly
  while it was observed for the current session; restarting that session's
  verification observer does not retire a request already observed for the same
  session. A request observed for a session that is no longer current, or
  observed with no current session, is discarded and never adopted. A discard
  records a token-only diagnostic (event `core.verification`, action
  `incoming_request_dropped`) with a bounded reason token and a `has_session`
  boolean; it records no room, user, device, event, target, or handle value.
- A valid to-device verification request whose sender device is not yet in the
  crypto store is not terminally discarded. The crypto machine retains it in a
  bounded FIFO pending set, deduplicated by sender and flow and governed by the
  normal request timestamp window. It marks the sender through the existing
  key-query owner, then retries only after the corresponding key response has
  committed. Replay re-runs timestamp, self-device, and device-data validation;
  it materializes at most one request and keeps a still-missing device pending
  for a later matching response. Expired entries are dropped, but capacity does
  not evict an existing obligation: the newest unknown-device request is not
  retained and does not schedule a key query.
  Pending entries retain their original FIFO position across a still-missing
  response or fallible replay. A failed initial key-query schedule stays
  explicitly unscheduled so an exact duplicate can retry that schedule; after
  scheduling succeeds, duplicates do not create another query.
  Every generated query records the exact `request_id -> covered users`
  mapping, sequence, and request until all outer response-associated
  verification recovery succeeds. Cancellation or recovery failure preserves
  the original mapping and request ID for retry. Repeated, concurrent, and
  cancelled collectors preserve and reuse existing mappings, and create new
  requests only for uncovered dirty users. A collector revalidates and registers
  its final dirty-state snapshot under the dirty-query owner, so cleanup cannot
  leave stale unreachable metadata. A stable per-entry async gate serializes
  complete response-associated processing for the same request ID while
  different IDs remain concurrent. Each handler awaits the gate without a
  registry or store guard, revalidates the entry, and only then snapshots
  coverage and claims recovery. Success consumes the pointer-matched entry;
  failure or cancellation preserves it so the next waiter can settle it, while
  a waiter after successful consumption has no metadata obligation. The
  pending-response scope is exactly the union of response `device_keys` users
  and the matching request's covered users; this includes failure-only responses
  whose `device_keys` map is empty without admitting users from another request.
  This recovery may not create a second sync owner, poll, blindly resend the
  request, or expose sender, device, flow, or raw error data in diagnostics.
- Normal and recovered to-device request materialization feed one typed lease
  stream. One owner lock contains unknown pending entries, stable publications,
  subscriber generation, and the active head claim, with a combined maximum of
  32. Pending-to-publication replay is an in-lock slot transition. Active lease
  acquisition retains the head slot; commit pops it and drop releases it in
  place. Generation check and claim are the same linearization point: a claim
  that wins first remains valid through commit/drop, while a replacement that
  wins first prevents the stale generation from claiming. No owner lock is held
  across fallible or async work, and it is never nested with the request-cache
  lock. Capacity is strict FIFO and never evicts an existing pending entry,
  publication, or active lease to admit a newcomer. At capacity a new
  materialized request is terminally cancelled with an outgoing protocol cancel
  rather than silently discarded.
- Deferred replay, concurrent key responses, and normal materialization share
  stable sender/flow identity and atomic cache insertion. A same-flow collision
  with unrelated cached provenance is not relabelled or published. Post-key-
  query replay/cache/reschedule failures are best-effort after committed device
  changes: the applied key response is returned and pending retry state remains
  schedulable. Pending query ownership is an explicit state machine:
  `NeedsQuery`, `QueryInFlight`, `WaitingForExternalUpdate`, response-claimed,
  and replay-claimed. The response claim is acquired before identity-manager
  response processing and therefore spans durable commit plus later awaits.
  Cancellation/error anywhere in that window returns only that response token's
  entries to `NeedsQuery`; it must not reset or steal a newer same-sender
  response/replay claim. Successful still-missing replay explicitly enters
  `WaitingForExternalUpdate` so a duplicate does not schedule another query.
  Each pending entry also carries a committed-update generation. If an
  overlapping response commits while another token owns replay, the owner must
  replay that deferred generation before transitioning to
  `WaitingForExternalUpdate`; an in-progress stale lookup cannot consume the
  later response observation.
  Koushi consumes only the typed lease stream for to-device product discovery;
  it has no raw to-device handler. Actionable leases commit after product-channel
  send, while terminal heads commit immediately so they cannot starve the FIFO.
  Generic SDK raw handlers are independent compatibility fanout and are
  at-least-once: cancelling a partially completed handler set may cause a
  completed handler to run again on redelivery. `AccountActor` deduplicates by
  stable target-and-flow identity, treats only an exact replay as a no-op, and
  explicitly cancels a different peer, device, or flow as a conflict. A
  replayed SAS handle is likewise a no-op; a distinct conflicting SAS handle is
  explicitly cancelled with private-data-safe failure reporting.
- Replacing an authenticated SDK session requires ordered observer teardown.
  The old Account forwarder and SDK typed-lease worker are signalled and joined
  before the new session subscribes to typed incoming handles. The old room
  handler is removed to prevent new dispatch. Any handler future already
  dispatched remains owned and awaited by the SDK sync dispatcher; stopping and
  joining the old `SyncActor` is that callback's settlement barrier.
  Observer-to-actor messages are fenced before adoption, by a dedicated session
  generation or, for incoming verification requests, by the observed session
  identity, and are ignored when stale or when no session is active. A blocked
  actor-mailbox send is stop-aware with stop priority, and join uses a bounded
  timeout followed by abort and owned settlement. Eventual task exit after
  dropping the owner is insufficient because it permits stale old-client
  delivery to overlap the new owner. Typed delivery `Debug` output is redacted
  at both crypto and client wrapper layers.
- A verification request adopts at most one SAS continuation for a flow. After
  a remote SAS start has been adopted, a replayed start from the same peer,
  device, and flow is a no-op in the SDK, and `AccountActor` must not replace
  the adopted handle, observer, or timeout or accept it twice. Locally started
  simultaneous-SAS negotiation and QR-to-SAS transitions retain their protocol
  tie-break paths; replay idempotency must not collapse those distinct origins.
- SAS peer acceptance is decided from the SDK SAS state mapped into Rust, not
  from React state or SDK direction flags. `MatrixSasState::Started` is the
  peer side that must call the SDK SAS accept path; `Created` is the local side
  after `start_sas` and must not be auto-accepted.
- Same-user two-device SAS verification should keep the request direction
  A2 -> A and start SAS from the requester after the accepting device reaches
  `Accepted`. The accepting-device-start sequence reproduced Tuwunel
  `m.key_mismatch` cancellation before SAS presentation in local QA.
- The local proof keeps one Koushi actor owner for each sync cursor/connection
  lane and never overlaps Koushi's manual `SyncOnce` path with a restricted or
  continuous owner for the same SDK client. This does not prohibit the Matrix
  SDK from running distinct, internally coordinated encryption and room-list
  protocol lanes. The already-ready primary keeps its normal sync owner for
  incoming to-device delivery, while the provisional second device keeps its
  actor-owned restricted verification sync until authoritative promotion.
  Event/state conditions, not manual `SyncOnce` nudges or fixed sleeps, prove
  progress. Overlapping Koushi cursor owners can replay verification traffic
  and previously exposed pre-SAS key-mismatch failures. This is an actor
  admission invariant, not only a QA convention: `AccountActor` rejects
  one-shot sync before routing when it owns restricted sync, and `SyncActor`
  rejects it before the SDK call whenever a continuous lifecycle/backend/task/
  service/stop owner is still active.
  Where QA must prove that a newly logged-in peer device is known before an
  encrypted send or a fresh-device verification request, use the `qa-bin`-only
  exact-target device-key refresh and receiver acknowledgement before the
  sender acts. Do not send/cancel a verification request as a readiness probe.
  Paired verification progress waits consume either participant's event stream
  against one absolute deadline; fixed-interval snapshot polling is not causal
  evidence.
- A QA participant becomes owned before its login command is submitted. The
  owner advances through runtime-only, login-submitted, and keyed-logged-in
  phases so every early return can attempt the strongest valid cleanup:
  shutdown only before submission, keyless signed-out confirmation after a
  provisional submission, and keyed logout confirmation after the account key
  is known. Connection drop and ordered runtime shutdown follow the barrier.
  Cleanup attempts every owned participant even when an earlier cleanup fails;
  borrowed participants remain the outer caller's responsibility. Logout
  events only wake the waiter, and timeout, lag, or stream closure requires one
  final authoritative `SignedOut` snapshot read within the same absolute
  deadline before failure is reported.
- A verification-only `/sync` uses `NoToken` plus
  `SyncSettings::save_sync_token(false)`. Its crypto/device/to-device state and
  handlers still commit, but the filter-scoped `next_batch` is never written as
  the global room cursor. A fresh store remains tokenless, while a restored
  canonical cursor survives restricted sync, actor/runtime teardown, account
  switching, and SQLite reopen. The normal Simplified Sliding Sync owner reuses
  that canonical cursor directly; there is no separate cursor-taint state
  machine or repair baseline.
- Identity reset is a typed Rust-owned state machine
  (`Idle`, `Resetting`, `AwaitingAuth`, `Failed`), not a nullable pending flag.
  `AwaitingAuth` carries only a request id and coarse auth type
  (`uiaa`, `oauth`, or `unknown`). The SDK continuation handle remains private
  to `AccountActor` and is cancelled when the active account runtime is logged
  out, switched, or shut down. Auth continuation submission is also a
  `CoreCommand::Account` path projected through the reducer before actor
  routing. It carries a command `request_id` for submission/failure correlation
  and a Rust-owned identity-reset `flow_id` for stale-flow guards. React must
  read that `flow_id` from `AppState.e2ee_trust.identity_reset`; it must not
  call SDK/UIAA/OAuth continuation logic directly or synthesize local flow ids.
- Failure state carries only `TrustOperationFailureKind` (`cancelled`,
  `mismatch`, `network`, `forbidden`, `timeout`, `sdk`). Raw SDK errors,
  private keys, recovery secrets, room keys, and key-backup secrets never enter
  `AppState`, `CoreEvent`, `Debug`, or QA output.
- `CoreCommand::Account` owns the typed command surface:
  `RequestVerification`, `AcceptVerification`, `ConfirmSasVerification`,
  `CancelVerification`, `BootstrapCrossSigning`, `EnableKeyBackup`,
  `RestoreKeyBackup`, `ResetIdentity`, and `SubmitIdentityResetAuth`. These
  commands redact verification targets, backup versions, and auth secrets in
  `Debug`. Ordinary trust-management commands are Ready-session gated. During
  admission, only the verification/recovery/bootstrap commands, and for an
  existing identity the reset with its approval and cancellation, explicitly
  offered by the current `AwaitingVerification` or `Verifying` gate state are
  accepted; the `AccountActor` still enforces the matching opaque flow handle
  and a keyed store-backed provisional Matrix session.
- Phase B GUI controls are thin transport clients for that command surface.
  Tauri handlers allocate a fresh command `request_id`, pass the Rust-owned
  verification/identity-reset `flow_id` from the snapshot when required, and
  submit `CoreCommand::Account`; they must not call SDK wrappers directly or
  repair trust state in the adapter. Browser preview and Playwright harnesses
  may provide deterministic Rust-shaped `e2ee_trust` snapshots, but those
  fixtures must mirror the DTO shape rather than inventing React-only trust
  state.
- React trust UI must render `AppState.e2ee_trust` and dispatch typed
  commands only. Verification target user/device ids are not display labels;
  device rows should use private-data-free ordinal/status labels unless a
  later product decision explicitly introduces a redacted display model in
  Rust. SAS comparison UI may render the emoji symbols from Rust, but visible
  labels/status text must come from the i18n catalog.
- `RestoreKeyBackup` carries the secret-bearing recovery request only inside
  `CoreCommand::Account`; the projected `AppAction::RestoreKeyBackupRequested`,
  reducer effects, `CoreEvent`, and snapshots carry only request id, optional
  private-data-free backup version, and progress counters. React never receives
  or interprets the recovery secret.
- `EnableKeyBackup` may carry an optional passphrase `AuthSecret` only inside
  `CoreCommand::Account`; reducer actions, effects, events, snapshots, and logs
  must not expose the passphrase or the recovery key returned by the SDK.
- `BootstrapCrossSigning` may carry a UIAA password `AuthSecret` only inside
  `CoreCommand::Account`; reducer actions, effects, events, snapshots, and
  logs remain secret-free.
- Production `CoreCommand::Account` trust commands are projected through the
  reducer before actor routing. This is required even though the SDK work
  happens in `AccountActor`: pending state such as `Bootstrapping`,
  `Enabling`, and `Resetting` must be Rust-owned `AppState`, not React-local
  state inferred after button clicks.
- `CoreEvent::E2eeTrust` owns the typed event surface for verification
  progress, cross-signing status, key-backup status, and identity reset. The
  event payload is structured for UI consumption; event `Debug` redacts account
  keys and verification targets so QA output remains private-data-free.
- Device verification SDK handles are not reducer state. `AccountActor` owns
  the opaque `koushi-sdk` verification-request and SAS handles, observes
  their SDK state streams, and projects only reducer actions / typed
  `CoreEvent::E2eeTrust` updates. The frontend receives SAS emoji DTOs only
  after Rust observes `KeysExchanged`; React must not decide SAS readiness,
  completion, cancellation, or mismatch semantics locally.
- `AccountActor` SDK results settle the reducer with kind-only actions and emit
  typed `CoreEvent::E2eeTrust` updates. The SDK wrapper maps Matrix SDK
  cross-signing and backup states to app DTOs before they cross the
  core/state boundary. Until a public SDK backup-version accessor is used, an
  enabled backup may be surfaced as a private-data-free `available` version
  sentinel; local-homeserver proof must tighten this before issue closure.
- Current Phase A key-backup restore uses public SDK APIs only: import recovery
  secrets, then hydrate currently joined rooms through
  `Backups::download_room_keys_for_room`. `restored_rooms` / `total_rooms`
  describe that joined-room hydration set. The SDK's true backup-wide
  all-session one-shot download remains behind private internals, so the app
  must not claim exhaustive backup-wide restore until a public SDK API or
  reviewed vendored patch exists.
- Actor-side unavailable paths must also settle any already-projected pending
  trust state with the matching reducer failure action. `OperationFailed`
  alone is a transport error signal; it is not a state-machine transition.
- The local core QA `e2ee_trust` scenario is the Phase A proof for this
  contract on disposable Tuwunel and Synapse homeservers. It exercises
  Rust-owned cross-signing bootstrap, encrypted seed-room backup upload,
  passphrase-backed key-backup enable, wrong-secret restore failure, successful
  passphrase restore on a second same-user device, two-device SAS verification,
  and identity reset before any GUI controls are considered complete. The
  runner keeps each synthetic account/device graph isolated and exercises the
  sole Simplified Sliding Sync engine.

## Local Encryption Health

Local encryption and credential-store health are Rust-owned state in
`AppState.local_encryption`. React may render status and dispatch typed reset or
retry commands, but it must not inspect OS/keyring errors, decide fail-open
fallbacks, or recreate local keys.

```mermaid
stateDiagram-v2
    [*] --> Unknown
    Unknown --> Probing: LocalEncryptionProbeRequested
    Probing --> Healthy: LocalEncryptionHealthChanged(healthy) [matching request_id]
    Probing --> Unavailable: LocalEncryptionHealthChanged(unavailable) [matching request_id]
    Probing --> LockedOrInaccessible: LocalEncryptionHealthChanged(locked_or_inaccessible) [matching request_id]
    Probing --> MissingCredential: LocalEncryptionHealthChanged(missing_credential) [matching request_id]
    Probing --> ResetRequired: LocalEncryptionHealthChanged(reset_required) [matching request_id]
    Unavailable --> Probing: LocalEncryptionProbeRequested
    LockedOrInaccessible --> Probing: LocalEncryptionProbeRequested
    MissingCredential --> Probing: LocalEncryptionProbeRequested
    ResetRequired --> Resetting: ResetLocalDataRequested
    MissingCredential --> Resetting: ResetLocalDataRequested
    Resetting --> Resetting: LocalEncryptionProbeRequested [ignored]
    Resetting --> Unknown: ResetLocalDataCompleted [matching request_id]
    Resetting --> ResetRequired: ResetLocalDataFailed [matching request_id]
    Healthy --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    Unavailable --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    LockedOrInaccessible --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    MissingCredential --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    ResetRequired --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    Probing --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
    Resetting --> Unknown: LogoutRequested/SwitchAccountRequested/SessionCleared
```

- The coarse health states are exactly `unknown`, `healthy`, `unavailable`,
  `locked_or_inaccessible`, `missing_credential`, and `reset_required`.
- Probes are accepted after the account runtime is ready and on explicit retry.
  GUI code requests a probe through the typed `probe_local_encryption_health`
  command; it never reads OS/keyring errors directly.
- Probes are ignored while local-data reset is in flight. Only the matching
  reset completion or failure can leave `Resetting`, or session cleanup can
  clear it to `Unknown`.
- Commands that open encrypted SDK/search storage fail closed inside the
  StoreActor/credential backend path. `AppState.local_encryption` is the
  public coarse status projection for UI and QA, not a React-side authorization
  switch.
- Health and reset completions carry a request id owned by Rust. Stale
  completions and duplicate completions are ignored; logout, lock, and account
  switch clear any account-specific health state before another account can
  observe it.
- `reset_local_data` is a typed Rust command. `AccountActor` stops
  session-owned children, drops the current SDK session handle inside the Tokio
  runtime context, asks `StoreActor` to clear the current account's session
  JSON, saved-session index entry, last-session pointer, unlock secret, and
  local store/search directories, then projects `ResetLocalDataCompleted` plus
  a local signed-out snapshot. React never maps this action to a UI-only logout
  or store cleanup path.
- Failure behavior is fail-closed. Public state stores only kind-only failure
  data; raw OS/keyring errors, local paths, keys, and recovery material never
  enter `AppState`, `CoreEvent`, `Debug`, or QA tokens.
- Logout, lock, account switch, and local-data removal clear account-scoped
  health to `Unknown` and cancel pending probe/reset correlation. Platform
  capability facts may be recomputed after the next startup/login probe.

## Account Activity

Account-wide Recent/Unread Activity is a Rust-owned state machine. It may be
rendered by React as tabs or a rail, but the list membership, ordering,
low-priority exclusion, unread clearing, and focused-context references are
computed before the GUI layer.

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Opening: OpenActivity
    Opening --> Open: ActivitySnapshotLoaded [matching request_id]
    Opening --> Closed: CloseActivity
    Open --> Open: SetActivityTab
    Open --> Open: ActivityRowsUpdated
    Open --> Resolving: unattempted RoomUnread rows (open, live update, or settlement)
    Resolving --> Open: ActivityResolutionSucceeded [matching generation]
    Resolving --> ResolutionFailed: ActivityResolutionFailed [matching generation]
    ResolutionFailed --> Resolving: RetryActivityResolution or newer unattempted RoomUnread [new generation]
    Resolving --> Closed: close/session clear cancels task
    Open --> Open: PaginateActivity/ActivitySnapshotLoaded
    Open --> MarkReadPending: MarkActivityRead(room|all)
    MarkReadPending --> Open: ActivityMarkReadSucceeded [matching request_id]
    MarkReadPending --> Open: ActivityMarkReadFailed [matching request_id]
    Open --> Closed: CloseActivity
```

- Accepted inputs are `ActivityRowsObserved` from room `TimelineActor`s, room
  unread/highlight counts, room tag facts, explicit Activity commands, and
  request-correlated Activity completions. Thread and focused timelines do not
  duplicate account-wide Activity rows; the room live timeline is the source.
- `AppActor` owns the Activity projection cache. It fills safe room labels,
  unread/highlight flags, and low-priority exclusions from `AppState`; React
  must not infer Activity rows from timeline DOM, browser-local state, or IPC
  mock convenience data.
- While Activity is open, `AppActor` derives both streams from a per-room
  profile table whose entries carry revisions (#1915). After each action it
  refreshes only rooms whose inputs changed, rebuilds the streams only when a
  profile, the cached rows, the session user, or a shown avatar changed, and
  emits `Open --> Open: ActivityRowsUpdated` only when the rebuilt rows differ
  from `AppState.activity`. An action that touches no Activity input emits
  nothing.
- Activity Unread presents one room-level summary for every non-muted,
  non-low-priority room with a positive SDK-local
  `unread_count + thread_unread_count`. It never labels a particular event,
  sender, preview, or mention as unread from a room count. Server-only
  notification/highlight counters and manual unread markers add no summary.
  The summary carries no event ID and opens the room; the room and Threads
  views show the same count's main/thread breakdown. Recent is a separate
  observed-history stream and its event rows carry no unread claim.
- The resolver may hydrate Recent from SDK timeline history after a fully-read
  marker, but its rows never become event-specific Unread items. Fully-read and
  private read receipts can differ, so no count-to-event matching is assumed.
  Request markers are captured before dispatch; an old result is discarded if
  that marker changes. The resolver is bounded to 50-event pages, 32 pages per
  room and 16 rooms per generation, with generation guards and retryable
  failures. A room summary remaining after hydration is expected, not failure.
- Activity's room summaries are navigational only. Activity does not expose
  per-event or all-room mark-read controls and does not send guessed event IDs
  as read receipts. Main-room context actions require a current known event;
  thread receipts come from visible replies in their own timelines.
- `ActivityRow.kind` distinguishes historical `Event` rows from `RoomUnread`
  summaries. React displays only `RoomUnread` in Unread and only history in
  Recent. Viewing either tab does not mark messages read.
- QA tokens and logs must not print room IDs, event IDs, sender IDs, message
  previews, pagination tokens, or raw SDK errors.
- Logout, lock, account switch, and session clearing close Activity and discard
  account-derived rows. Non-secret UI preferences such as the last selected tab
  may be remembered only if they are not coupled to room or event identity.

## Native Attention

Native notifications, badges, title hints, sounds, tray state, and activation
requests are Rust-owned attention decisions in `AppState.native_attention`.
React may render settings and visible affordances, but it must not decide
whether a Matrix event should notify, badge, suppress, dedupe, or clear.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Candidate: AttentionCandidateRaised
    Candidate --> Candidate: AttentionCandidateUpdated
    Candidate --> Suppressed: AttentionSuppressed
    Candidate --> Dispatching: NativeAttentionDispatchRequested
    Dispatching --> Delivered: NativeAttentionDelivered [matching request_id]
    Dispatching --> Failed: NativeAttentionFailed [matching request_id]
    Delivered --> Idle: AttentionCleared/RoomMarkedRead/NativeWindowFocusChanged
    Suppressed --> Idle: AttentionCleared/RoomMarkedRead/NativeWindowFocusChanged
    Failed --> Idle: AttentionCleared/RoomMarkedRead/NativeWindowFocusChanged
    Candidate --> Idle: AttentionCleared/RoomMarkedRead/NativeWindowFocusChanged
    Dispatching --> Idle: AttentionCleared/RoomMarkedRead/NativeWindowFocusChanged
```

- Room notification modes are hydrated from cached server `m.push_rules` in the
  same generation-fenced room-list projection, before new room counts are applied.
  Missing or malformed account data is unavailable, not an unmute. A valid
  ruleset without a per-room override restores the default (`All` in the current
  UI); legacy app-owned mentions-only rules remain recognized. Pending local
  writes keep their optimistic mode through HTTP completion. A bounded direct
  server read reconciles the effective policy after settlement, request-ID fenced;
  stale cached snapshots cannot undo that policy. Fresh generation-fenced push
  sync releases completed-write fences, even when a different client supersedes
  the requested mode. Failed writes release the fence. If confirmation fetch
  fails, retain the local policy until the next push sync. Completion/failure also
  requests a room projection for observations skipped while pending. Settings-only
  observations recompute badges/sidebar without creating transient candidates.
  The live observer listens for push-rule changes as well as room changes and
  reprojects without replacing its ordered VectorDiff accumulator.
- Accepted inputs are Rust-owned room/timeline activity observations,
  notification settings changes, room muted/low-priority state changes, window
  focus changes, mark-read/read-receipt actions, platform capability updates,
  and dispatch completion/failure events from the Tauri adapter.
- The main Tauri window maps native `Focused(bool)` events to the typed
  `ObserveNativeWindowFocus` core command and
  `NativeWindowFocusChanged` reducer action. Tauri assigns a strictly
  increasing observation generation before asynchronous submission, and the
  reducer rejects any generation that is not newer than the last accepted
  value, so spawned submissions cannot regress focus state when they complete
  out of order. Generation exhaustion stops further observations instead of
  wrapping. The resulting
  `NativeAttentionContext.window_focused` fact is process-local Rust state,
  defaults conservatively to focused until first observation, and is skipped by
  AppState/WebView serialization. React does not observe or infer native focus.
- A focus transition recomputes persistent unread and badge totals but never
  creates or replays a transient candidate. A later live room-list update uses
  the stored focus fact: activity in the active room is suppressed only while
  the native window is focused; the same activity may produce a candidate while
  unfocused.
- Notification policy enters this machine through Rust-owned
  `SettingsValues.notifications`, persisted by the settings store with legacy
  JSON backfill to the default policy. React settings panels may dispatch typed
  `SettingsPatch.notifications` updates, but they must not keep separate
  notification policy state. Disabling badges immediately projects
  `badge_count = 0` in the Rust reducer and emits the updated attention state;
  React must not mask a nonzero badge locally.
- Platform capability updates use the shared Rust `DisplayPlatform` model.
  React receives the resulting `NativeAttentionCapabilities` DTO and must not
  branch on macOS/Linux/Windows notification semantics locally.
- Windows taskbar overlay icon routing is represented by the
  `overlay_icon` capability, separate from generic badge count capability.
- The Phase A core projection is `native_attention_state_from_rooms`. Its
  persistent Dock badge uses `room_activity_unread_count`, shared with Home,
  Space and account-tab conversation totals: the sum of client-observed main
  and threaded unread messages. Server-only notification/highlight counters and
  manual unread markers do not invent numeric badges. Each unique non-muted,
  non-low-priority room contributes once.
  Low-priority rooms are excluded from persistent badges, transient candidates
  and notification/highlight attention totals, matching "Sidebar Sections And
  Low Priority". Ignored-user DMs keep their persistent badge contribution and
  are excluded from candidates and notification attention totals only. Muted
  rooms are excluded from both persistent and transient native attention.
  Mention-only rooms keep the shared persistent contribution but do not raise
  a transient alert without event-specific mention proof. A room-list update
  may produce a transient candidate only for the room whose SDK-local main
  unread count increased. The alert states that verified room count and opens
  the room; it never uses an unverified latest-event preview, event target, or
  server-derived mention count. With `message_previews` ON (#994, OFF by
  default) the banner body is the triggering event's text only when it is
  verified: the observation is live and not a self event, the room is the one
  whose main unread count rose in this observation, its latest event is not
  redacted and not an `m.replace` edit, and it carries decrypted plain text.
  Thread replies qualify; an edit, a redaction, an undecrypted or non-text
  event, or any other room falls back to the count body. The text is flattened
  to one line, bounded at 120 characters, never logged, and lives only in the
  `serde(skip)` payload. Missing room history or a server-only count
  cannot produce a banner or sound. Thread-cache observations update persistent
  badges without raising transient alerts. Native settings/capabilities and the
  invitation scope distinction described under Accounts remain output gates;
  they never select a different room counter.
  The projection prefers `dm` over `message` candidates,
  suppresses initial sync/backfill/self/focused-room observations, suppresses
  duplicate candidates, and clears badge/candidate state when eligible unread
  attention reaches zero. A room-list observation that raises no attention event
  of its own neither erases the published candidate and its payload nor replays
  them; a newer live candidate replaces them, and suppression and the canonical
  clears still end them (#1799).
- A raised alert has an identity (`NativeAttentionSummary.alert_id`, #1802): a
  monotonically increasing number minted in Rust where the candidate is raised,
  kept through `AttentionCandidateUpdated` (a relabel, or a candidate that
  survives an observation that raises nothing), and cleared with the candidate.
  The identity belongs to the room that holds the attention, not to the
  observation that recomputed it: a newer live candidate for the room the
  published payload already targets is a relabel that keeps the identity, and
  only a candidate for another room, or a raise after a canonical clear, mints a
  new one (#1816). Minting always resumes above every identity already published,
  so a restored snapshot cannot re-issue one. A restored snapshot relabels too: the
  summary carries, next to the identity, the opaque handle of the room that alert
  targets (`NativeAttentionSummary.alert_room`, #1818), so the room-identity rule
  above is the same before and after a restore, and a second message in the same
  conversation after a restart moves the label and the count without minting a
  second identity. The same handle also feeds the display-label refresh, so a
  profile or local-alias change after a restore still relabels the published
  candidate rather than only the sidebar row. The handle is a fixed-constant FNV-1a digest of the room id —
  stable across processes and builds, which `DefaultHasher` is not — and it is
  compared only with another handle: never rendered, never logged, never placed in
  a candidate or a diagnostic, and it cannot be turned back into a room id. The
  identity itself stays an opaque private-data-free token, never time-derived and
  never a room, event, or user identifier, and the webview scopes transient banner
  and sound effects on it alone instead of on candidate contents. The limit that
  remains is #1799's revival path, which reads the process-local payload: an
  observation that raises nothing after a restore still ends the published alert,
  so a restored alert is stable against the next message, not against an
  observation that raises nothing.
- Candidates carry only private-data-minimized fields allowed by the security
  rules: safe room display label, attention kind (`mention`, `dm`, `message`),
  aggregate unread/highlight counts, and coarse capability tokens. They must not
  carry message bodies, sender identifiers, room IDs, event IDs, transaction IDs,
  raw SDK errors, or secrets.
- The safe room display label comes from `RoomSummary.display_label`. When a
  profile or local-alias change relabels a room, the Rust reducer refreshes the
  current candidate label from `state.rooms`; React must not attach room IDs to
  candidates or recompute notification policy to repair labels.
- Candidate generation, dedupe, suppression while focused, badge count, sound
  eligibility, tray visibility, and activation behavior are reducer/core
  semantics. Platform adapters only map candidates to macOS, Windows, Linux, or
  no-op capabilities.
- Every real room-list recomputation emits a private-data-free Core diagnostic
  with source `native.attention` and stage `recomputed`. Its allowlisted fields
  are observation, unread/badge counts, candidate and suppression tokens,
  window focus, and active-room-match booleans. Room/event/user IDs, labels,
  message bodies, and raw errors are never retained by that diagnostic effect.
- Persistent adapter effects such as window title, badge count, Windows overlay,
  tray count, and zero-badge notification clearing follow the Rust-owned
  snapshot state. Transient sound and activation effects are scoped to a
  Rust-owned notification candidate; they must not fire again merely because a
  later snapshot still has unread or badge state.
- Notification sound policy is `SettingsValues.notifications.sound`. React may
  pass that Rust-owned setting into transient adapter routing to skip sound, but
  must not keep a separate notification preference or alter
  `NativeAttentionState` locally.
- Sound playback crosses a typed Tauri command into a cfg-specific Rust native
  adapter (macOS AppKit NSSound, Windows User32; Linux explicitly unsupported).
  No WebView audio or external process fallback is allowed. The macOS adapter
  resolves the user's system alert-sound setting (NSGlobalDomain
  `com.apple.sound.beep.sound`) and reports a truthful outcome: `failed` when
  the alert is set to "None", when the sound source cannot be loaded, when
  playback cannot start, when the main-thread dispatch fails, or when the
  bounded dispatch timeout expires; `played` only when `NSSound` accepted
  playback. The accepted `NSSound` remains retained on the AppKit thread so
  asynchronous playback cannot be cut off by adapter return. Outcome tokens
  and the dispatch state machine are unchanged. A deterministic
  three-second dispatcher cooldown coalesces successfully played candidate
  bursts independently of Rust candidate dedupe. Playback is synchronously
  reserved before awaiting the native adapter, so concurrent React dispatches
  cannot start duplicate sounds. `Failed`, `Unsupported`, and thrown outcomes
  release that reservation without consuming the cooldown, so a later
  candidate can retry.
- Numeric badge, overlay, and tray APIs are called only for `Available`
  capabilities; `Unknown` and `Unavailable` never trigger substitute surfaces.
  Native failures are nonfatal but emit fixed `attention_*_failed` diagnostic
  tokens without raw errors, paths, or Matrix identifiers.
- Space attention for the workspace rail is projected by Rust
  `SidebarModel.space_rail`; React renders those unread/highlight counts without
  recomputing child-room state. Timeline thread summary chips render
  Rust-projected row `thread_summary` DTOs. Pane-level thread attention renders
  `AppState.thread_attention`, mirrored through the Tauri/TypeScript DTO; React
  must not synthesize it by scanning visible thread rows.
- Passive platform dispatch must not trigger native notification permission
  prompts. Adapters may check already-granted permission and no-op otherwise;
  prompts require an explicit user/onboarding action and a corresponding
  Rust-owned setting/permission transition.
- When Rust-owned attention state clears unread badge state to zero, the GUI may
  ask the native adapter to cancel/remove pending or active notifications as a
  best-effort side effect. Adapter clear failures do not feed back into Matrix
  state and cannot change read/focus semantics.
- Native sound dispatch starts and settles through typed core commands and the
  Rust reducer. Its opaque dispatch identity contains both runtime connection
  identity and sequence, preventing separately attached Tauri commands from
  colliding at the same sequence. Tauri waits for a typed matching Rust
  admission before invoking the native backend; an already-dispatching request
  is rejected and skipped. A process-local adapter lock is secondary protection.
  Attention projection updates replace summary/candidate/capabilities while
  preserving an active dispatch lifecycle. Completions are request-correlated; stale results are ignored,
  `Played` settles as delivered, and adapter failures settle as
  private-data-free `Failed(kind)` or `Unsupported` states that can be cleared
  by read/focus transitions. React diagnostics are secondary observability and
  are not the authoritative dispatch state.
- Logout, lock, account switch, and session clearing remove all account-derived
  summaries, candidates, and badge counts. Non-secret platform capability data
  may survive as a process-level profile, but it cannot carry account activity.

## Japanese/CJK Display And Search

Japanese catalog completeness, CJK normalization, CJK collation, search/display
matching, and IME send-vs-commit behavior are Rust-owned contracts. GUI code
may render the resolved locale/search policy and pass typed key facts, but it
must not choose catalog fallback, sort keys, normalization, highlight offsets, or
whether an IME composition keypress sends a message.

```mermaid
stateDiagram-v2
    [*] --> Unresolved
    Unresolved --> Resolved: LocaleProfileResolved/CjkPolicyResolved
    Resolved --> Resolved: SettingsLoaded/SettingsUpdateRequested/CjkPolicyResolved
    Resolved --> Failed: CjkPolicyFailed
    Failed --> Resolved: LocaleProfileResolved/CjkPolicyResolved
    Resolved --> Unresolved: SessionCleared
    Failed --> Unresolved: SessionCleared
```

- `ja-*` resolves to a Japanese catalog selector in Rust. A Japanese catalog may
  intentionally fall back to English only when the catalog registry records the
  missing IDs; silent component-local English strings are defects.
- Accepted inputs are settings/profile updates, catalog coverage results,
  CJK policy resolution results, search submissions/results, and typed composer
  key facts from any composer surface. Search queries and message bodies stay
  outside diagnostics even when they trigger policy failures.
- CJK normalization, collation keys for room/person ordering, and search
  comparison policy are produced by Rust-owned profile data. React receives sort
  order, display strings, snippets, and verified highlight spans; it does not
  tokenize Japanese text, generate search candidates, or compute collation.
- Composer key evaluation accepts typed key facts, including `is_composing`.
  When `is_composing` is true, Enter-like keys are treated as IME commit input
  and must not send, insert a product newline, accept autocomplete, or close a
  composer. React must not fall back to local send behavior if the Rust resolver
  fails. Because the resolver crosses async IPC, GUI handlers must not prevent
  the native browser default for `is_composing` key events; candidate commit is
  the platform/editor default, while Rust still owns the app-level action.
- Composer send intent is also Rust-owned. GUI code passes one normalized
  `ComposerDocument` plus typed selection facts; Rust derives readable text,
  safe identity-bearing `matrix.to` anchors, and Matrix `m.mentions` from the
  same immutable document. Supported markdown becomes a plain body plus safe
  HTML formatted body, `||spoiler||` becomes a Matrix
  spoiler span in `formatted_body`, `/me` becomes an emote message, and
  unsupported slash commands fail locally as `UnsupportedSlashCommand` before a
  submitted composer transaction clears draft state.
- Mention autocomplete candidates are Rust-owned room/surface DTOs from
  `AppState.mention_candidates`. React may show the popover, insert the selected
  candidate as one non-editable inline mention node, and render partial/loading
  state; it must not keep parallel mention pills/metadata, scan
  `ProfileState.users`, infer membership, normalize or rank candidates, append
  `@room`, synthesize Matrix mention content, or repair send
  behavior if the Rust resolver returns `noop`/failure.
- Timeline mention pills are presentation over Rust-owned timeline body text
  and Rust-owned `ProfileState.users`. They do not create, modify, or infer
  Matrix `m.mentions`; send semantics remain in the Rust composer path.
- CJK policy updates carry a generation or request id. Stale profile/search
  results for an older locale/settings generation are ignored.
- Failure behavior falls back to safe default display/search policy with a
  private-data-free error kind. Raw locale input, search query text, message
  bodies, snippets from real accounts, and raw normalization errors must not be
  logged or emitted as diagnostics.
- Logout and account switch clear account-scoped search and composer context.
  Device-local locale settings and non-secret resolved profile data may remain,
  but any pending search result, autocomplete, or composer resolution tied to the
  previous account is ignored.

## Backup Restore Scope

Key-backup restore progress is Rust-owned and request-correlated. The current
MVP scope is recovery secret import plus currently joined-room key hydration.
The app must not claim exhaustive backup-wide restore until the SDK exposes a
public API for that broader scope or a reviewed vendored patch lands.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> ImportingRecoverySecret: RestoreKeyBackupRequested
    ImportingRecoverySecret --> HydratingJoinedRooms: RecoverySecretImported [matching request_id]
    HydratingJoinedRooms --> HydratingJoinedRooms: JoinedRoomHydrationProgress [matching request_id]
    HydratingJoinedRooms --> CompletedJoinedRooms: JoinedRoomHydrationCompleted [matching request_id]
    ImportingRecoverySecret --> Failed: KeyBackupRestoreFailed [matching request_id]
    HydratingJoinedRooms --> Failed: KeyBackupRestoreFailed [matching request_id]
    CompletedJoinedRooms --> ImportingRecoverySecret: RestoreKeyBackupRequested
    Failed --> ImportingRecoverySecret: RestoreKeyBackupRequested
    ImportingRecoverySecret --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    HydratingJoinedRooms --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    CompletedJoinedRooms --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
    Failed --> Idle: LogoutRequested/SwitchAccountRequested/SessionCleared
```

- `RestoreKeyBackupRequested` is accepted for a Ready session or when recovery
  is the explicitly selected method of the current `AwaitingVerification` or
  `Verifying` admission flow, with a keyed store-backed SDK client and matching
  opaque flow handle. The recovery secret stays inside `CoreCommand::Account` /
  `AccountActor` and never enters reducer state or snapshots.
- Progress counters describe the joined-room hydration set only:
  `restored_rooms` / `total_rooms` are not backup-wide counts. Product copy,
  issue evidence, and QA tokens must use "joined-room restore" language unless
  a later implementation proves broader semantics. The SDK adapter summary
  exposes this as `KeyBackupRestoreSummary.scope = JoinedRooms`; any broader
  scope needs a new explicit enum value plus upstream/API rationale.
- Restore events are request-correlated. Stale progress, duplicate completions,
  and completions from an account that is no longer active are ignored.
- Failure behavior emits only `TrustOperationFailureKind` or a restore-specific
  kind-only failure. Raw backup versions, room keys, recovery secrets, room IDs,
  event IDs, and SDK errors remain private.
- Logout, lock, account switch, and account shutdown cancel in-flight restore
  handles, clear progress to `Idle`, and drop secret material inside the actor.
  React cannot repair or complete restore state after those transitions.

## Search

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Editing: SearchEdited
    Editing --> TooShort: SearchSubmitted below minimum length
    Editing --> Searching: SearchSubmitted
    TooShort --> Editing: SearchEdited
    Searching --> Results: SearchSucceeded
    Searching --> Failed: SearchFailed
    Results --> Editing: SearchEdited
    Failed --> Editing: SearchEdited
    Searching --> Editing: SearchEdited
```

- Search has editing, too-short, searching, results, and failed states.
- The reducer owns the minimum query length policy. Non-empty ASCII queries
  shorter than three characters and CJK queries shorter than two characters
  enter `TooShort`, emit `SearchChanged`, and do not emit a backend search
  effect.
- Search responses carry the submitted `request_id`, `query`, and `scope`.
- Responses whose `request_id`, `query`, or `scope` does not match the active
  searching/results state are ignored. This prevents results from a previous
  transient command connection from settling the current search if
  connection-local sequence numbers collide. A matching response replaces the
  searching state exactly once; there is no local-first snapshot to supplement.
- If the user edits the query while a search is in flight, the in-flight response
  is ignored because the state is no longer the matching `Searching`/`Results`
  state.
- A change to the account's content-indexing policy closes the search view: the
  results it showed were verified under the old policy, and an in-flight query
  may still be verifying under it.
- Submitting a valid search emits both the backend search request and
  `SearchChanged` so the UI can display the loading state immediately. The
  reducer resolves `SearchScope` into the authoritative room filter before the
  backend effect is emitted; React must not derive space, DM, or current-room
  membership for product search behavior.
- Snippet text and highlight ranges are DTO fields produced by a future search
  adapter, not by the reducer.
- Search result context labels are Rust-owned projections. They may include a
  space label plus room label for disambiguation, but the frontend only renders
  the DTO and must not recompute cross-space context.
- Search is index-first: the persistent encrypted ngram index is the only
  candidate source, and a query emits exactly one `Results` (or a typed failure).
  A newer query preempts an older one: the actor aborts the in-flight SDK work and
  the superseded request is settled with `IntentLifecycle` `BenignNoOp`/`Superseded`
  at the transition that replaced it, so its caller stops waiting.
- A query verifies candidates with the account's content policy captured when it
  started. A policy change invalidates a result verified under the previous policy,
  and the actor re-verifies the same query under the current one.

The ngram index is a candidate generator, not the source of display truth. Before
returning a result, the search adapter must run a second-pass verification over
the resolved visible body or snippet. Only verified exact spans are returned as
highlight ranges. Ngram candidates without a verified span are dropped from the
default search result set.

Highlight ranges are half-open UTF-16 code unit offsets relative to the returned
snippet so the frontend can apply them without re-tokenizing Japanese text or
emoji. Future fuzzy or related-message search must use a different
`SearchMatchKind` and a different visual treatment from exact highlights.

Attachment filenames are searchable, but they are not treated as message-body
matches. The search adapter indexes the resolved visible filename for file-like
events and returns `SearchMatchField::AttachmentFileName` when the verified span
is in that filename. In that case, `snippet` is the filename, highlight ranges
are relative to the filename, and the UI should render the result as a file
match with a file affordance. The click target remains the Matrix event that
contains the attachment.

Redacted attachments are not searchable. If a file event is edited or replaced,
the adapter indexes only the resolved visible filename. File contents are out of
scope for this search contract; only filenames participate.

Edited, redacted, or replaced Matrix events must be resolved before producing a
search result. The reducer stores only the search adapter's result snapshot; it
does not decide whether an older event body, an edited body, or a redaction tombstone
is visible.

Matrix edit events may be downloaded before the event they replace. The search
adapter must store such edits as pending relations keyed by the target event ID,
not as standalone searchable messages. If a search runs before the target event
has been downloaded, the adapter may either omit that pending edit from results
or synchronously repair the gap by fetching the target event first. It must not
return the edit event as if it were an independent room message.

When the missing target event later arrives, the adapter applies the pending edit
and indexes the resolved visible body for the target event. This can create a
temporary false negative for edited text, but avoids showing duplicated,
misordered, or non-visible edit events. Search results that depend on an
incomplete local index should be treated as partial until the indexer catches up.

Search timeline display must be treated as a focused result view, not as a normal
room timeline. It should avoid implying that search results are a complete
chronological timeline unless the backend explicitly provides enough surrounding
context and replacement/redaction state to render that context safely.

## Local Message Indexing Policy (#2780)

Local message indexing can be disabled per account for a room/DM or for a
Space. Preferences live in `AppState.room_preferences.rooms[id].local_indexing`
(`LocalIndexingOverride::Allow | Disable`, `None` inherits); the file is the
existing per-account encrypted room-preferences store, so account switching
and restart restore the same values. Existing installations have no field and
inherit the enabled default.

Rust resolves the effective policy from the joined Space graph
(`AppState.spaces[].child_room_ids` / `parent_side_child_room_ids` and
`RoomSummary.parent_space_ids`). Resolution is authoritative in
`koushi_state::effective_room_indexing_policy`:

- an explicit room/DM `Allow` or `Disable` wins over every Space rule;
- otherwise any joined ancestor Space with `Disable` stops the room, even when
  the room is also reachable through another Space (nested Spaces included);
- traversal is cycle-safe and deduplicates overlapping paths; a Space clears
  its override by removing the field (`None`);
- a Space only accepts `Disable` or no override; `Allow` on a Space is refused;
- `disabled_indexing_rooms(state)` is the authoritative disabled-room set
  carried with the ordered crawler notification, and the same set is applied
  to the SDK live worker. When the room list or Space graph changes, the
  reducer recomputes the set and emits a fresh notification.

```mermaid
stateDiagram-v2
    [*] --> Inherited
    Inherited --> ExplicitAllow : room Allow
    Inherited --> ExplicitDisable : room Disable
    ExplicitAllow --> Inherited : clear
    ExplicitDisable --> Inherited : clear
    Inherited --> SpaceDisabled : joined disabled ancestor Space
    SpaceDisabled --> Inherited : Space override cleared / membership changed
```

### Load and hold

- The policy is known only when the account's room preferences have loaded. A
  failed load is not an empty policy: the AppActor marks every crawler
  notification unresolved, and the AccountActor then holds all index writers and
  hands the SearchActor the settings only, so nothing is crawled. A later
  room-list update or settings command retries the load. Until it succeeds, the
  settings command fails with `StoreUnavailable`, and no room preference is
  written over the file that could not be read.
- A client over an existing account store starts held when a preference may
  exclude a room or the preferences cannot be read. Restore, re-login on a saved
  device and soft-logout reauthentication share that store configuration. The
  hold ends with the first resolved, non-empty room list, which carries the
  joined Space graph; a settings fence does not end it. The hold belongs to the
  session and is reset when its search actor stops.
- The hold returns while the reread owed by a new exclusion cannot be saved (see
  the next section). A held SDK worker indexes nothing in any room and keeps its
  durable deferred queue.

```mermaid
stateDiagram-v2
    [*] --> Held : override stored / load failed
    [*] --> Resolved : no override stored
    Held --> Resolved : preferences loaded and non-empty room list
    Resolved --> Held : preferences of the current session unavailable
    Resolved --> Held : owed reread not saved
    Held --> Resolved : later room list, owed reread saved
```

### Fence and catch-up

- `AppCommand::SetRoomIndexingOverride` needs a Ready session. The AppActor
  never waits for its fence inside the command, because it is the only consumer
  of the queue the other actors send their actions to. It keeps the command
  waiting, sends the policy through the ordered crawler lane, and commits the
  command (reduce, publish, persist) when the answer arrives as a branch of its
  run loop. Waiting commands commit in order, one fence each. A lost fence fails
  its command and changes nothing. Shutdown commits the waiting commands without
  their fence, since every index writer stops with the runtime.
- While commands wait, every policy sent is the union of the rooms disabled now
  and after each waiting command
  (`koushi_state::disabled_indexing_rooms_while_pending`). A room is therefore
  excluded no later, and included no earlier, than the published state says.
- The fence applies the disabled set to the SearchActor, which saves the rereads
  it owes, then to the SDK policy, whose worker then drops deferred live roots,
  and then takes the search-index writer lock once so that commits that started
  before have ended. A room list that newly excludes a room, such as one inside a
  newly disabled Space, applies its set in the same order; it waits a bounded time
  for the SearchActor, and one that excludes no further room does not wait.
- The SearchActor's answer says whether the rereads are on disk. If the save
  failed, or no answer came, the SDK is held instead of getting the set: the
  excluded room still gets no new content, and no deferred root is dropped. The
  settings command commits, and every later resolved room list retries. A crawl
  record that could not be read at session start is replaced by an empty one, since
  its positions would miss what this session drops.
- A save counts only when the replaced or removed record and then its directory
  have been synced; a retry syncs the directory again even when the file is already
  gone. On macOS and Linux a crash therefore cannot bring back a record older than
  the drop it allowed. Windows offers no directory sync, so there the order rests on
  the NTFS journal and is not confirmed. A file system that refuses to sync a
  directory keeps the SDK held.
- The SDK policy is one state: the hold and the disabled rooms change together, and
  a room is held, excluded or allowed in one read. The worker removes deferred roots
  only while the policy is pinned: it classifies the room a last time, and every
  policy change waits until the removal has ended. It never removes them for a held
  room, nor for a re-enabled room unless it committed them to the index. Once a hold
  is in effect every queue is therefore kept; a drop that ended before the hold is
  covered by the reread saved for that exclusion.
- `SearchActor::apply_indexing_policy_work`
  removes disabled rooms from the crawl queue and body-free queues, aborts and
  awaits an active page for a newly disabled room, and settles the room row with
  `HistoryCrawlStopped`. Manual `StartHistoryCrawl` for a disabled room is
  rejected and settles the same way.
- A crawl page checks the policy before it pins, reads the store or requests
  `/messages`, and again before each further page. A page the policy rejects, at
  a check or at the index write, returns `HistoryCrawlPageResult::Rejected` with
  the last committed checkpoint; it never counts as progress. The room is queued
  again at once when the policy allows it already, and otherwise when a
  notification enables it.
- Every index writer re-checks the policy under the writer lock. While a room
  is disabled, new roots are dropped, edits are reduced to removals of their
  target (so obsolete content is removed without adding the replacement), and
  redactions still commit. The durable deferred-live queue acknowledges and
  drops disabled rooms' pending roots so pending state stays bounded.
- Dropped live work may lie on either side of an unfinished crawl's position, so
  no recorded position is trusted across a disable: a newly disabled room with a
  durable record owes a durable reread (`needs_reread`), whether its crawl had
  completed or not. Enabling it, also after a restart, reads the room again from
  its newest event; writes are idempotent. When a disable and the following
  enable collapse into one undelivered notification, `reopened_room_ids` keeps
  the obligation. A late decryption while disabled only records it.
- A Files query reads no persisted history for a disabled room, and such a room
  has no pending on-demand rebuild; its rows come back with the reread.
- Aggregate content-free counters (`excluded_rooms`, `rejected_crawl_pages`,
  `skipped_live_batches`, `skipped_live_events`) are exposed through the
  retention diagnostics boundary and `core.search_retention` summary fields.

## Search History Crawler

The crawler maintains a per-room state machine inside
`AppState.search_crawler.rooms: BTreeMap<room_id, SearchCrawlerRoomState>`.
Each room progresses independently; rooms absent from the map are implicitly
`Idle`.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Queued : HistoryCrawlStarted\n(actor auto-start or explicit StartHistoryCrawl)
    Queued --> Running : HistoryCrawlProgress\n(first processed page)
    Running --> Running : HistoryCrawlProgress\n(processed / indexed updated)
    Queued --> Idle : HistoryCrawlStopped\n(stop / pause / prune)
    Running --> Idle : HistoryCrawlStopped\n(stop / pause / prune)
    Running --> WaitingForLiveSearch : HistoryCrawlWaitingForLiveSearch\n(history scan done, deferred\nlive-search queue still pending, #2844)
    Running --> Completed : HistoryCrawlCompleted
    Running --> Failed : HistoryCrawlFailed
    WaitingForLiveSearch --> Completed : HistoryCrawlCompleted\n(deferred live-search queue drained)
    WaitingForLiveSearch --> Idle : HistoryCrawlStopped\n(pause / prune / disable)
    WaitingForLiveSearch --> Queued : HistoryCrawlStarted\n(catch-up or manual recrawl supersedes)
    WaitingForLiveSearch --> Idle : content-setting toggle\n(include_media_captions or\ninclude_filenames changed)
    Completed --> Idle : content-setting toggle\n(include_media_captions or\ninclude_filenames changed)
    Completed --> Idle : HistoryCrawlStopped\n(room pruned)
    Failed --> Queued : HistoryCrawlStarted\n(retry)
    Completed --> Queued : HistoryCrawlStarted\n(explicit StartHistoryCrawl: index again, #996)
    Completed --> Queued : HistoryCrawlStarted\n(catch-up: latest event changed since completion, #996)
    Running --> Queued : HistoryCrawlStarted\n(follow-up scan: a change arrived\nwhile the page ran, #1781)
```

### Guards and lifecycle

- **First page (#996)**: a crawl's first page also indexes the events the
  room's event cache already holds before paging backwards (at least the
  newest event, which sync delivered and backward pagination never returns).
  Events are deduplicated by id; the index upserts, so repeats are harmless.
  A completed room can be crawled again with an explicit `StartHistoryCrawl`
  (the room row's **Index again** action).
- **Catch-up of completed rooms (#996)**: the SDK's durable live search queue
  covers events delivered to the cache. A catch-up crawl covers the interval
  between the latest event and the last indexed history boundary, including
  gaps the live delivery did not contain.
  `NotifySearchCrawlerRoomsAvailable` therefore carries each room's latest
  event id from the room list (`latest_event_ids`, a snapshot like
  `room_ids`). When a crawl completes, the actor records the latest event id it
  knew when the crawl's first page started. A later notification whose latest
  event id for that room differs, and whose latest event is not already in the
  document store, re-queues an automatic catch-up checkpoint
  (`HistoryCrawlStarted`: `Completed --> Queued`, so the pending-indexing hint
  shows while the index is known stale). The catch-up indexes the room's events
  newer than the recorded event, reading them from the room's persisted event
  chunks; a catch-up ignores the resident window, because that window flattens
  the linked chunk and cannot show a gap between resident chunks. It asks the
  server about the gap when the persisted walk meets one before the recorded
  event, and it stops as soon as a *continuous* page contains it: a
  boundary reached only across a gap is not proof that the range is indexed. It does not re-walk the whole
  room, except when no boundary was recorded (the room had no latest event
  when its crawl started), where the only safe catch-up is a fresh crawl.
  When durable live batching is enabled, automatic catch-up uses the same
  room-priority durations measured from the last completed history pass.
  The actor retains a wake only while a candidate is waiting, then refreshes
  room tags and picks up due work. A history pass leaves roots owned by the
  live queue to that worker, and the queue acknowledges each bounded page only
  after its index commit. A room whose history pass finishes while that queue
  still holds its roots enters `WaitingForLiveSearch { processed }` (never
  `Running`, so the UI claims no indexed count and offers no Stop action) and
  `HistoryCrawlCompleted` is published only once the queue drains, so
  `Complete (N indexed)` matches what is searchable (#2844). The wait rechecks
  at the earliest due time capped at `CATCH_UP_POLICY_RECHECK` (60 s), with
  backoff up to that cap when a due room has not drained; pausing stops the
  wait and clears the timer, and an active `RoomsAvailable` republishes and
  re-arms any still-pending completion whose timer is missing (including after
  active settings were adopted earlier by a held notification or a query or
  attachments content policy), and any disable, leave, reread, cache
  invalidation, manual recrawl, or superseding catch-up clears the pending
  completion. Editing and redacting previously searchable content
  still runs immediately.
  A page preempted by timeline pagination keeps its checkpoint, including the
  persisted cursor, its history source and its first-page work. Preemption
  cancels a request at a gap that has no answer yet. An answer that is being
  stored is stored completely, and the crawl reads it from there later.
  It carries the room's previous processed/indexed counts forward. Completion
  re-checks the newest known latest event id so an event that arrived during
  the catch-up is not missed.

- **Auto-start (idempotent)**: every authoritative room list emits
  `AppEffect::NotifySearchCrawlerRoomsAvailable` with all current joined rooms and
  the account's content policy, whatever `speed` is and even when the room list is
  empty: the notification is also how the actor learns the content policy (which
  governs queries while crawling is paused) and how commitments for rooms that are
  gone are pruned. Rooms whose effective local indexing policy is disabled are
  excluded from auto and manual crawls and their queued/active pages are
  stopped; re-enabling catches up from the durable checkpoint. Paused settings
  only mean the actor starts no crawls. The `SearchActor` owns an Element-style
  checkpoint queue: it skips rooms already queued, actively paging, or
  completed (unless a catch-up is due, above), fetches one bounded `/messages` page at a time, and pushes an
  unfinished checkpoint to the back of the queue. This round-robin shape avoids
  one room monopolizing historical backfill. Every crawler page also holds the
  account-wide crawler work permit shared with `TimelineActor` pagination, and
  timeline pagination has priority over background crawler work. Only a page
  that starts at a gap issues a `/messages` request; the
  account-wide `/messages` backpressure gate allows one such fetch
  per account at a time.
- **History source**: A crawl reads the room's persisted event chunks, newest
  chunk first, through `koushi_sdk::persisted_room_event_page`. That read holds
  the event-cache store lock only while one page is loaded, returns a stable
  resumable chunk cursor, and does not insert what it reads into the shared
  room-timeline linked chunk: search indexing must not leave a room's whole
  history resident. Pages are newest first, which the redaction handling below
  depends on. A page reports the gap its walk stopped at, and the next turn
  asks the server about that gap once (`koushi_sdk::resolve_persisted_gap`),
  which is the crawler's only path to `/messages`. The SDK stores the answer in
  the gap's place; nothing above the gap is loaded, and nothing is pinned
  between turns (#2724).
- **Progress at a gap (#2724)**: an answer is no coverage. What counts is the
  gap itself and what is then read and committed:

  | Result at the gap | Next |
  | --- | --- |
  | closed, or advanced to an older position (with or without events) | read on from the committed cursor; the next gap gets its own turn |
  | not in the store anymore (repaired by a timeline, or the room was reset) | read on, or start over when the cursor is invalid too |
  | unchanged: no new event and no older position | the attempt fails: `HistoryCrawlFailed`, then the catch-up back-off |
  | no answer | the attempt fails the same way |

  An answer that holds only known events closes the gap only when one of them
  is stored below it. A retry checks the committed cursor locally, then asks
  once. No failure drops a gap, skips the interval behind it or completes the
  room.
- **History diagnostics (#2900)**: the actor keeps one row per room, bounded to
  the 64 rooms that crawled last, for as long as the account runs; a row
  outlives the back-off and the trace records of its attempts. The SDK keeps
  rows of the same kind for timelines and threads. The export writes at most 24
  rooms per account as `core.history_catch_up` records (`stage=summary`, then
  `stage=room` with `scope` `search_crawler`, `room_timeline` or
  `thread_timeline`). `local_*` and `loaded_*` counts are reads of the store;
  `server_*` counts are requests and answers. `local_cursor_moves` says nothing
  about `server_token_moved`. `gap_state` is `unknown` after an attempt without
  an answer. `coverage` is `complete` only after a continuous walk to the start
  or to the recorded boundary; empty answers and known events never make it so.
  A sync can select a thread for an own receipt only, while the room's timeline
  has a token. Such an update refreshes the thread's receipts and stores no gap
  (#2901). The `thread_timeline` row counts `receipt_only_updates`,
  `receipt_only_refreshed` and `receipt_only_gaps_created`, the last one where a
  gap is stored, so it is not zero by definition. At most 24 threads per account
  get a `stage=thread_receipts` row of their own; the SDK counts the first 32
  threads of a room apart and all of them in the room's totals. These counts
  begin with the process: gaps stored by earlier versions are not in them.
  Rooms appear under the per-process alias only, threads under their order of
  appearance; there are no event ids, tokens, or text.
- **Pump scheduling and pending-index ownership (#1276)**: The `SearchActor`
  starts the next checkpoint only at explicit pump points: a crawl page result,
  the startup-delay timer, the internal completed-page index queue drain, an
  index message received from the timeline, an explicit `StartHistoryCrawl`, and
  a `RoomsAvailable` notification. The pump holds on the crawler's own work
  only: at most one page in flight, and no next page while the completed page's
  body-free index queue (`queued_crawl_index`) is unapplied. Pending body-free
  Files-admission retries (`attachment_retries`) are a separate concern: they
  are bounded by the mutation queue and settled by a Files query, so they hold
  the Files read, never the background crawl. An unresolved retry must not leave
  every queued room `Queued` with no page running. Whenever the pump is
  consulted and the backlog changed, the actor records a token-only
  `core.search` / `crawl_pump_held` diagnostic with `queued_index`,
  `pending_retries`, and `queued_rooms` counts only (never room, event, user,
  body, or query data); the headless crawl waiter reports it in its
  `crawl_backfill_timeout` token.
- **Late-decryption reopen coalescing (#1781)**: A resolved UTD rewrites a
  stored event in place, and a lag report cannot say which rooms were affected,
  so the actor reopens the room (or every joined room). One signal must not cost
  the joined-room count in scheduling and state publication:
  - A queued checkpoint that has read nothing yet reads the room from its newest
    event, so it covers a change that arrived after it was queued; the signal is
    absorbed and publishes nothing.
  - A queued continuation, a queued catch-up, or a page already in flight
    starts from a position it reached earlier and cannot cover what it passed.
    The queued checkpoint is replaced in place by a fresh full reread; the
    running page is never cancelled for it.
  - A change that arrives while a page runs is kept as at most one pending
    follow-up per room (`pending_reread`), recorded even while the crawler is
    paused. The running scan keeps its position and keeps making progress, but
    the pending entry — not the page's own completion — decides its end: the
    last page's progress is recorded, the room is **not** settled, and one fresh
    scan is queued (`Running --> Queued`). A stale completion therefore never
    clears a newer obligation, and a burst cannot postpone progress by
    discarding each page's position. A failed page leaves the entry set, so the
    next scan that starts after the change serves it; a paused crawler queues
    no follow-up and the durable flag carries it to the resuming room list.
  - One lag report records the durable `needs_reread` flag for every joined room
    and writes the record once; a repeat over rooms that already owe a reread
    writes nothing and publishes nothing. The work admitted per report is one
    entry per distinct affected room — the queue is indexed by room id, so the
    sweep does not scan it once per room — and the bound does not grow with the
    number of notifications, so a continuous burst cannot postpone progress.
  - The durable `needs_reread` flag is what survives a restart: such a room is
    not seeded as settled and is crawled again, and a record write that failed
    is retried by the next reopen instead of leaving the older settled record in
    place. Pause clears the in-flight coalescing state and starts nothing (the
    flag keeps the obligation, and the resuming
    `NotifySearchCrawlerRoomsAvailable` queues it); a departed room's obligation
    is dropped with its crawl set.
- **Paused → active**: When `SettingsUpdateRequested` changes speed from
  `Paused` to any active value, the reducer emits
  `NotifySearchCrawlerRoomsAvailable` with all known rooms so previously-paused
  rooms are enqueued. This is the only trigger that re-enqueues all rooms on a
  speed change.
- **Pause**: Changing speed from active to `Paused` emits
  `NotifySearchCrawlerRoomsAvailable` with `settings.speed = Paused` so the
  actor clears queued checkpoints and aborts the active page task. Completed
  markers are retained. The reducer must not predict `Running → Queued` on its
  own; the `SearchActor` settles queued/running rows through
  `HistoryCrawlStopped`, and stale `HistoryCrawlProgress` is ignored while the
  persisted speed is `Paused`.
- **Stop / prune settle**: Explicit `StopHistoryCrawl`, manual start while
  paused, and actor-side pruning of unavailable rooms emit
  `HistoryCrawlStopped`, which returns the room projection to `Idle`. This is a
  Rust-owned lifecycle projection; React must not synthesize stop state from
  settings or local queue mirrors.
- **Pure speed change**: Changing speed between two active values (e.g.
  `Standard → Slow`) does NOT invalidate `Completed` rooms and does NOT emit
  `NotifySearchCrawlerRoomsAvailable`. No `SearchCrawlerChanged` event is
  emitted for a pure speed change.
- **Content-setting toggle**: Changing `include_media_captions` or
  `include_filenames` does three things atomically: resets all `Completed` rooms
  to `Idle` in the reducer, emits `InvalidateSearchCrawlerCache` (actor bumps
  its `crawl_settings_generation` counter and clears `completed_rooms`), and
  emits `NotifySearchCrawlerRoomsAvailable` with all current joined rooms so
  fresh crawls start with the new settings. Stale captions/filenames must not
  remain searchable after the user opts out (privacy rule).
  Running rooms are not interrupted by the reducer. However, the actor records
  a `crawl_settings_generation` counter (u64, monotonically increasing) at the
  time each crawl is spawned. When a crawl sends `CrawlFinished`, the actor
  only adds the room to `completed_rooms` if the crawl's recorded generation
  matches the current counter. A crawl that started before the toggle (stale
  generation) is rejected: the room stays out of `completed_rooms` and is
  re-crawled by the next `RoomsAvailable` notification.
- **Room churn**: Every `RoomsAvailable` notification is authoritative for
  auto-crawled rooms. The actor prunes queued and completed auto checkpoints
  whose rooms disappeared, and aborts the active page if its room disappeared
  before the page result can reinsert stale state. Manual probe crawls are
  allowed outside the joined-room set so failure-path QA can target a synthetic
  absent room.
- **Index application**: The page task returns parsed `SearchIndexMessage`
  mutations to the actor. The actor first checks generation and room
  eligibility, then applies the messages to the canonical document store and
  emits progress/completion actions. Stale page results are discarded before
  they can update search state.
- **Reliable delivery**: `CrawlFinished` and `InvalidateSearchCrawlerCache`
  settle crawler state and are delivered via reliable actor sends.
  `NotifySearchCrawlerRoomsAvailable` is different: it carries an
  authoritative latest snapshot of joined rooms and crawler settings. It may be
  delivered through a latest-wins nonblocking path so room/timeline/user
  operations never wait behind crawler work, but the `AccountActor` must retain
  the newest pending payload and retry it until the `SearchActor` accepts it.
  Silent loss of the only pending room-availability update is prohibited
  (REPOSITORY_RULES State-Machine Discipline).
- **Restore gap**: A `NotifySearchCrawlerRoomsAvailable` that arrives before
  the `SearchActor` is spawned (e.g. `RoomListUpdated` fires between session
  establishment and `SearchActor` creation at restore time) is buffered in
  `AccountActor.pending_crawler_notification` and replayed immediately after
  the actor is created.
- **Failure kinds**: `Failed` carries only a coarse `SearchCrawlerFailureKind`
  (`RoomNotFound | Sdk | Decryption | IndexUnavailable`). Raw SDK error text,
  room IDs, event IDs, and message bodies never appear in the state machine,
  logs, or QA output.
- **Debug privacy**: `SearchCrawlerState` has a custom `Debug` implementation
  that emits only per-state counts (`idle`, `running`, `completed`, `failed`).
  Room ids (Matrix identifiers) must not appear in `Debug` output, logs,
  screenshots, or issue evidence.
- **No attachment bytes**: The crawler indexes body text, captions (if
  `include_media_captions`), and filenames (if `include_filenames`). It never
  downloads attachment binary content. Media events produce only
  `AttachmentDocument` metadata; blob bytes remain out of scope.
- **Redaction target**: In a backward crawl, the `m.room.redaction` event's
  `redacts` field names the TARGET event to remove from the index (not the
  redaction event itself). The crawler reads `redacts` (top-level or
  `content.redacts` per MSC2174) and records the target in a
  `pending_redactions` set so a later-crawled older original is not indexed
  after its redaction. That is why every page is ordered newest first, including
  a persisted page, whose chunks run newest first while the items inside one
  chunk run oldest first.
- **Shutdown**: On actor `Shutdown`, all per-room cancel flags are set
  (`Ordering::Relaxed`) and every `JoinHandle` is awaited before the actor loop
  exits. This prevents stale crawl tasks from emitting `HistoryCrawl*` actions
  into the next account's reducer (ordered-shutdown rule, overview.md Async
  rule 12).
  **Drain-while-await (deadlock prevention)**: Crawler tasks send
  `CrawlFinished` via `actor_tx.send(...).await` and index messages via
  `index_tx.send(...).await`. If the actor stopped draining its receivers
  before awaiting handles, those sends would block indefinitely. The Shutdown
  arm therefore uses a `tokio::select!` loop that drains both `msg_rx` and
  `index_rx` concurrently while awaiting each handle, so cancellation and
  completion can proceed without backpressure stalls.
  A room's committed *completion* IS persisted, and the document store is not:
  the actor keeps an in-memory `completed_rooms` map (room id to the recorded
  latest event id and counts) seeded from the account's encrypted progress record
  (`crate::store::search_progress`) instead of starting empty, so a restart
  crawls only rooms the record does not settle. The record is trusted only when
  it names the running index contract version, index-directory instance and
  content policy; a mismatch re-crawls. Messages that arrived while the app was
  closed are covered by the catch-up for a settled room and by the crawl for an
  unsettled one. An *interrupted* backfill is deliberately not resumable — its
  position would be a persisted chunk cursor, and events that arrived while the
  app was closed sit above that cursor behind a gap a resumed walk never crosses
  — so it is crawled again from its newest event.
  A settled room's attachment rows are rebuilt from its persisted chunks on the
  first Files query that names it, bounded per query, so skipping the crawl does
  not empty the Files view.

## Appearance / Theme Ownership

Theme *appearance* is split deliberately:

- **OS-follow theming is presentation-only.** The dark token set is applied by
  `@media (prefers-color-scheme: dark)` in `styles.css`. No React or Rust state
  participates; nothing is dispatched, nothing is stored.
- **An explicit user theme choice (`system | light | dark`) is product state**
  and is therefore Rust-owned in `SettingsState`. React applies it by setting
  `data-theme` / `color-scheme` on the root element; the CSS
  `:root[data-theme="dark"]` block exists for this. React must not store the
  chosen theme as its own product state.

Selection, unread, reply, thread, search, and right-panel modes remain
Rust-owned (`AppState.navigation`, `rooms[].unread_count`/`highlight_count`,
`timeline.composer.mode`, `thread`, `search`, right-panel mode).

## Settings

Settings are Rust-owned product state and are not gated by a Ready session.
They affect signed-out and signed-in UI surfaces such as language, text
direction, appearance/theme/density, font/emoji choice, composer send shortcut
and recent emoji, plus sidebar category/sort/collapse. React renders
`AppState.settings` and dispatches typed settings commands; it must not store
these preferences as product state in localStorage or component state.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Idle: SettingsLoaded
    Idle --> Idle: SettingsLoadFailed
    Idle --> Saving: SettingsUpdateRequested
    Saving --> Saving: SettingsUpdateRequested [replacement]
    Saving --> Idle: SettingsPersisted [matching request_id]
    Saving --> Idle: SettingsPersistFailed [matching request_id]
```

- Settings load failure keeps safe defaults and records a private-data-free
  recoverable error. The migration-only `ImportLegacySettings` command is
  eligible after `NotFound -> defaults`, but is rejected after a settings-load
  error so it cannot overwrite unreadable existing data. Admission prepares the
  same canonical settings update, saves it with a one-time marker, and projects
  the matching settings action only after save success; a marked replay
  cannot overwrite a later user edit. If the emoji vocabulary chunk is
  unavailable when the import runs (#1035), the legacy recent-emoji list is
  left out and its browser key is kept; a later launch with the vocabulary
  appends the valid entries after the current MRU through an ordinary
  `UpdateSettings` and removes the key only after Rust confirms them.
- Settings updates are optimistic: the reducer applies the typed patch before
  persistence completes, records the latest saving request id, and ignores stale
  persist completions. The app-wide inactive room-history limit (#2615) is the
  exception: it enters the snapshot only after its settings write succeeds, so a
  failed write never displays an uncommitted limit as effective.
- Composer send shortcut behavior is resolved by the pure Rust-owned
  `koushi-state` composer resolver for main, thread, and edit composer
  surfaces. GUI code may normalize DOM/native key input into the resolver's
  typed key facts; it must not reimplement Enter, Shift+Enter, Mod+Enter,
  autocomplete acceptance, or cancel semantics as product logic.
- Font and emoji display behavior is resolved by
  `koushi_state::resolve_typography_display_profile`. GUI code may
  apply the resulting `TypographyDisplayProfile` tokens to root attributes and
  CSS variables, but it must not choose Inter/Twemoji/system fallback semantics
  locally or branch per component/OS.
- Persist failures do not roll back the in-memory product state. They clear the
  pending save and record a recoverable error so the UI can surface retry/status
  later without inventing product semantics.
- Density defaults to Compact; sidebar category defaults to Rooms; collapse
  flags default open; recent emoji is a stable distinct MRU capped at 24. Legacy
  settings JSON backfills all four defaults before projection.
- `SidebarScopeSettings` holds the per-scope Rooms, DMs, and Low priority
  section preferences. An absent `low_priority` entry inherits the legacy
  device-global `SidebarCollapsedSections.low_priority` flag and the scope's
  Rooms sort, so an older persisted settings file keeps its collapse choice.
- `McpSettings.enabled` (app scope, default on) is the local MCP bridge switch.
  The desktop applies it only after the first settings load; an unreadable
  settings file keeps the bridge off. MCP grants are never settings values
  (they name accounts); see "MCP Assistant Approval".
- `WindowSettings.emoji_picker_size` is an optional device-wide width/height
  preference. Every emoji picker reads it on opening and submits an app-scoped
  `UpdateSettings` when a resize finishes. Drag measurements are transient React
  presentation state; the rectangle a resize pins (so the panel keeps its
  position instead of snapping back to the anchor when the gesture ends) is
  presentation state that lasts only while that picker is open, and viewport
  clamping never overwrites the saved preference.
- Settings values are non-secret by construction. They must never include
  access tokens, refresh tokens, passwords, recovery material, SDK store keys,
  search index keys, local unlock secrets, raw homeserver credentials, raw
  Matrix session JSON, message bodies, attachment filenames, room IDs, event
  IDs, user IDs, or raw SDK errors.

Account-private local presentation is a navigation preference, not general
settings. It is accepted only for a Ready account after its encrypted navigation
store has completed the current `SessionKeyId` load barrier.

```mermaid
stateDiagram-v2
    [*] --> Loaded
    Loaded --> Loaded: NavigationPreferenceUpdated(SetHomeSelection)
    Loaded --> Loaded: NavigationPreferenceUpdated(SetSpacePresentation)
    Loaded --> Loaded: NavigationPreferenceUpdated(ImportLegacy) [save marked clone before project]
    Loaded --> Loaded: stale/replaced account or invalid/oversized update ignored with typed failure
```

- Home `DirectMessage` identity and per-Space local name/icon overrides persist
  only in `navigation/navigation.v1.enc`; they never enter
  `settings/settings.json`.
- `ImportLegacy` is rejected after navigation load failure and cannot race a
  later startup load. It saves a marked clone before projecting; persistence
  failure leaves live state unchanged, and a marked replay never reapplies a
  retained stale key. Direct current-user edits may use the existing explicit
  preference recovery path.
- Unknown but bounded Space entries are retained until a later room-list
  projection can use them. Empty overrides are removed; an unavailable Home DM
  falls back to Activity without deleting the remembered encrypted preference.
- The complete `NavigationState` Debug representation exposes counts/booleans
  and coarse kinds only; it never exposes IDs, local names/icons or anchors.

## Account Notification Settings

Account notification settings (#981) are server-owned Matrix state shared by
every client on the account: standard push rules, validated email 3PIDs, and
`kind: email` pushers. They live in `AppState.account_notifications` and are
reset with the other session views on logout, lock, switch, and session clear.
The device-local app switch stays in `SettingsValues.notifications` (see
Settings) and never writes push rules or pushers.

Load (read-only):

```mermaid
stateDiagram-v2
    [*] --> NotLoaded
    NotLoaded --> Loading: AccountNotificationsLoadRequested [Ready]
    Loaded --> Loading: AccountNotificationsLoadRequested [Ready]
    Failed --> Loading: AccountNotificationsLoadRequested [Ready]
    Loading --> Loading: AccountNotificationsLoadRequested [Ready, replacement]
    Loading --> Loaded: AccountNotificationsLoaded [matching request_id]
    Loading --> Failed: AccountNotificationsLoadFailed [matching request_id]
    NotLoaded --> Loaded: AccountNotificationsOperationSucceeded/Failed [with snapshot]
    Loading --> Loaded: AccountNotificationsOperationSucceeded/Failed [with snapshot]
    Failed --> Loaded: AccountNotificationsOperationSucceeded/Failed [with snapshot]
    Loaded --> NotLoaded: logout/lock/switch/session clear
    Failed --> NotLoaded: logout/lock/switch/session clear
```

Operations (user-initiated writes and email verification):

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Working: AccountNotificationsOperationRequested [Ready]
    Succeeded --> Working: AccountNotificationsOperationRequested [Ready]
    Failed --> Working: AccountNotificationsOperationRequested [Ready]
    Working --> Working: AccountNotificationsOperationRequested [Ready, latest wins]
    Working --> Succeeded: AccountNotificationsOperationSucceeded [matching request_id, operation]
    Working --> Succeeded: AccountNotificationsEmailTokenSent [matching request_id, request/resend]
    Working --> Failed: AccountNotificationsOperationFailed [matching request_id, operation]
    Working --> AwaitingUia: AccountNotificationsUiaRequired [matching request_id, operation]
    AwaitingUia --> Working: AccountNotificationsUiaSubmitted [matching request_id, flow_id]
    AwaitingUia --> Working: AccountNotificationsOperationRequested [Ready, abandons UIA prompt]
    AwaitingUia --> Succeeded: AccountNotificationsOperationSucceeded [matching request_id]
    AwaitingUia --> Failed: AccountNotificationsOperationFailed [matching request_id]
    AwaitingUia --> Idle: AccountNotificationsPendingEmailCancelled
    Succeeded --> Idle: AccountNotificationsPendingEmailCancelled [request/resend]
    Failed --> Idle: AccountNotificationsPendingEmailCancelled [email operation]
```

Pending email (display fact only; secrets stay in the AccountActor):

```mermaid
stateDiagram-v2
    [*] --> None
    None --> Pending: AccountNotificationsEmailTokenSent
    Pending --> Pending: AccountNotificationsEmailTokenSent [resend or replacement address]
    Pending --> None: AccountNotificationsPendingEmailVerified [actor bound the address]
    Pending --> None: AccountNotificationsOperationSucceeded [ConfirmEmail]
    Pending --> None: snapshot lists the pending address as a validated 3PID
    Pending --> None: AccountNotificationsPendingEmailCancelled
    Pending --> None: logout/lock/switch/session clear
```

- **No write on open.** Opening Settings → Notifications dispatches only the
  read-only load. It performs GET requests (`/pushrules/`, `/account/3pid`,
  `/pushers`, capabilities) and never writes rules, sounds, or pushers, so
  mixed or custom states set by other clients are preserved until the user
  toggles a switch. Proven by `koushi-sdk` and AccountActor mock-homeserver
  tests that fail on any write request.
- **No optimistic ON.** `OperationRequested` never changes the snapshot. Every
  completion (success or failure) carries the actor's post-write server
  re-read, so a failed or partial write is shown as the server state it left.
  `OperationFailed` with a snapshot replaces the snapshot as well.
- Any operation completion that carries a server re-read also marks the load
  as `Loaded`; a newer load request replaces an in-flight one.
- A new operation request while `AwaitingUia` abandons the password prompt in
  the reducer; the actor keeps the pending email (and its UIA continuation,
  which is replaced on the next confirm), so the user can confirm again.
- **Latest wins.** A new request replaces an in-flight one; the AccountActor
  executes writes in order and the newest completion carries the newest
  server read. Stale request ids, mismatched operations, duplicate
  completions, and completions after reset are ignored.
- `ResendEmailToken` and `ConfirmEmail` are rejected without a pending email.
  A not-yet-opened link (`M_THREEPID_AUTH_FAILED`), rejected password, or
  failed resend keeps the pending address. A resubmitted password that the
  server challenges again settles `AuthRejected` and restarts UIA on the next
  confirm. The UIA flow id is the original confirm request id; the actor
  rejects a submit whose flow id does not match its continuation and settles
  that flow with `OperationFailed` (`Server`) so the reducer never stays
  `Working`.
- As soon as `/account/3pid/add` succeeds the actor drops its secret
  continuation and sends `AccountNotificationsPendingEmailVerified`, before any
  follow-up target change; a failing follow-up (even without a re-read)
  therefore cannot leave a pending address the actor no longer holds. Any
  server read that lists the pending address as a validated 3PID drops both
  the reducer display fact and the actor continuation.
- Failure kinds distinguish a rejected password (`AuthRejected`, only from the
  UIA step) from a plain server refusal (`Forbidden`, `M_FORBIDDEN`).
- Pending verification does not survive restart: the client secret and
  validation session id are never persisted. After restart `GET /account/3pid`
  is the truth and the user adds or resends again.

Category mapping (Element X / SDK compatible):

| Category | Push rules | OFF write | ON write |
| --- | --- | --- | --- |
| Direct messages | `.m.rule.room_one_to_one`, `.m.rule.encrypted_room_one_to_one` (+ poll-start 1:1 on write) | actions `[]` | enable, or restore `notify` + default sound only if the rule does not notify |
| Group messages | `.m.rule.message`, `.m.rule.encrypted` (+ poll-start on write) | actions `[]` | enable, or restore `notify` only if silent |
| Mentions and replies | `.m.rule.is_user_mention`, `.m.rule.is_room_mention` (legacy `contains_display_name`, `contains_user_name`, `roomnotif` when present) | disable | enable, or restore spec actions if silent |
| Room invites | `.m.rule.invite_for_me` | disable | enable, or restore `notify` + default sound if silent |

- A rule reads ON only when it exists, is enabled, and notifies. A category is
  `Mixed` when its read rules disagree (for example encrypted vs. unencrypted,
  or `@room` disabled while user mentions are enabled); it is shown as not ON
  and toggling it applies ON to every rule in the category. Missing rules are
  never created; a category with none of its rules on the server is
  `Unavailable`, its switch is disabled with an explanation, and a toggle
  request settles `Unsupported` instead of a no-op success.
- Rules that already match the requested state are not written, so re-applying
  the current value is a no-op for DMs, Group messages, and Invites. Mentions
  is the exception: its read uses the MSC3952 rules when present, but writing
  ON also enables any present legacy rule (`contains_display_name`,
  `contains_user_name`, `roomnotif`) that another client disabled, exactly as
  the SDK/Element X mention toggles do. Re-enabling a disabled rule that still has
  notifying actions keeps its custom sound tweak. Turning an underride
  category OFF writes `actions: []`, which does drop a custom tweak on those
  rules; turning it back ON restores the spec default actions. Toggling one
  category never touches another category's rules.
- **Overlap.** Standard push-rule precedence evaluates override rules before
  underride rules, so in **unencrypted** rooms Group OFF (or DM OFF) with
  Mentions ON still notifies a mention or reply that mentions the user, and
  Mentions OFF with Group ON still notifies the message as a group message.
  Replies notify through the MSC3952 mention the reply carries; there is no
  separate reply rule. Per-room exceptions stay in room notification mode
  (Room Management).
- **Encrypted rooms.** The homeserver evaluates push rules on the ciphertext
  and cannot see `m.mentions`, so `.m.rule.is_user_mention` never matches an
  `m.room.encrypted` event server-side. With Group OFF, `.m.rule.encrypted`
  has `actions: []` and a mention in an encrypted group room reaches **no
  pusher** (email digest or other devices). Koushi's own app notifications
  still evaluate the rules after decryption and notify the mention. Encrypted
  DMs follow the DM rule. The snapshot exposes MSC4028 as
  `encrypted_event_push` (Element X `can_push_encrypted_event_to_device`: the
  stable `.m.rule.encrypted_event` override when present, otherwise
  `.org.matrix.msc4028.encrypted_event`, enabled), and the UI shows a caveat
  whenever Group is not ON: without MSC4028 it warns that encrypted-group
  mentions reach only this app.
- **MSC4028 enabled.** That override pushes every encrypted event before the
  underride rules run, so Group reads OFF (its rules are silent) while
  encrypted messages are still pushed to devices and counted by the server;
  the caveat says Group OFF may not silence encrypted rooms elsewhere. This is
  inherited from Element's rule model; Koushi does not toggle the MSC4028
  rule.
- `.m.rule.master` enabled by another client is projected as
  `account_push_enabled = false` with an explicit "Turn on" action; Koushi never
  maps its app or email switch to the master rule.

Email notifications:

- Email is ON exactly when `GET /pushers` returns a `kind: email` pusher. The
  displayed target is the active pusher's validated 3PID address; pushers for
  addresses that are not validated 3PIDs are counted separately and keep the
  switch ON until removed.
- `EnableEmailNotifications { address }` requires `address` to be a validated
  3PID (re-read from the server). It adds the Element Web pusher shape
  (`kind: email`, `app_id: m.email`, `pushkey: <address>`, `append: true`,
  `data.brand: Koushi`) and then deletes every other email pusher, so a change
  never leaves the old target active and a failure never removes the old
  target first. `DisableEmailNotifications` deletes every email pusher.
- A confirmed new address takes over the target only if email notifications
  were active ("Change"); otherwise the user turns them on explicitly, after
  verification.
- OAuth/MAS sessions project `DelegatedToAccountManagement` and link to the
  account-management destination; `m.3pid_changes: false` projects
  `Unsupported`. Neither offers the add flow.
- A pusher only asks the homeserver to send mail; whether mail arrives depends
  on the homeserver's own mail sending, which Matrix exposes no capability for.
  The snapshot carries `server_email_delivery`: `KnownUnavailable` when a
  verified fact says the server does not send pusher mail (today only
  `matrix.org`, matched on the account's server name), otherwise `Unknown`. The
  UI always explains the dependency and adds a warning for `KnownUnavailable`;
  it never claims mail will arrive.

## Local Notification Delivery

Delivering a notification from this device (#1427, reshaped by #1460) is a separate
route from the server-owned pusher above and from this device's OS banners. It is
device-local product state. Each **destination** is one configured sink with its own
targets, content mode, timing, and outcome, so the channel is not tied to one
transport or to one country's infrastructure. The app must be running to send.

- **Sinks.** Three are implemented. A mail provider API, Resend; a generic SMTP
  relay, which covers the cheap relays (Amazon SES, Brevo, Mailjet, Elastic Email),
  the Chinese providers (Aliyun DirectMail, Tencent Cloud SES), and the mailbox
  presets (QQ Mail, whose own new-mail reminder can surface the message in WeChat);
  and **ServerChan Turbo** (Server酱·Turbo), which relays to the owner's WeChat
  through its service account. The ServerChan sink posts
  `application/x-www-form-urlencoded` `title` and `desp` to
  `{endpoint}/{SendKey}.send`, default endpoint `https://sctapi.ftqq.com`, which is
  overridable only under Advanced for a local stub. The SendKey must start with
  `SCT`; a ServerChan³ key (`sctp…`) uses a different API and is refused before it is
  stored. A JSON `code` of 0 means the service **accepted** the request, never that
  the message reached WeChat. The request URL contains the SendKey and is therefore
  never logged, traced, or projected. A WeCom group robot is not a personal inbox and
  WxPusher is not offered; either would be a new `NotificationSink` arm and a new
  configuration variant with no change to the decision engine.
- **Resend sender.** A Resend destination with no sender address uses Resend's
  shared `onboarding@resend.dev`, so notifying yourself needs no domain. Resend
  delivers from that sender only to the address registered on the Resend account; any
  other recipient needs a domain verified in Resend and a sender on it. The UI keeps the
  sender under Advanced, prefilled with that default (#1468).
  A mail destination (Resend or SMTP) with no sender name is named `Koushi`.
- **No enable switches.** There is no channel-wide and no per-destination on/off
  switch. A destination is *eligible* when its setup is complete - canonical
  non-secret fields present and a credential stored for the current binding - and at
  least one of its targets is set. The UI shows that setup state as **Configured** or
  **Not configured**; neither word claims a delivery. Removing a destination is the
  way to stop it.
- **Settings.** `SettingsValues.delivery` holds the destination list at account scope, a
  different group from `SettingsValues.notifications` (this device's banners). Each
  destination owns its non-secret configuration, its targets, its content mode and
  consent, and its timing. The Matrix homeserver is never asked to supply a destination,
  so the route works on a homeserver that supports neither email 3PIDs nor pushers.
  Each account runtime evaluates only its own rooms and its own destination list;
  a digest never mixes accounts. All notification preferences, including sound and
  badge participation, persist in that account's encrypted settings. App-scoped
  patches cannot change any notification preference or destination.
- **Account-scope migration (schema 4).** Preserve the original pre-v4 global JSON
  document in an inert archive on every rewrite. Never use its destinations or
  credentials for delivery. Existing encrypted account files upgrade atomically from
  version 1 to 2: preserve account preferences, seed only sound/badges once from the
  archived shared values (false if unavailable), and start with no destinations.
  New accounts use ordinary defaults. Existing destinations must be configured again
  for their intended account; credentials have no legacy fallback. Version 2 files
  are never reseeded. A failed read or migration cannot authorize sending or saving.
- **Migration.** A pre-#1460 settings file has one global switch, trigger set,
  timing, and prefix consent. A legacy destination is rebuilt on load: if the global
  switch or the destination's own switch was off, all its targets are off (it stays
  configured and sends nothing); otherwise it copies the legacy triggers, watch
  list, and timing. Only the one destination the legacy consent named, with its
  destination and endpoint still matching, keeps a start-of-message mode; every
  other destination is names only, and nothing migrates to the entire-message mode.
  The legacy fields are read once and never written back.
- **Secrets.** Every sink secret - a provider API key, an SMTP password, or a
  ServerChan SendKey - is held only by the credential store. Settings, React state,
  snapshots, diagnostics, and QA artifacts carry a `configured` flag and never a
  value; a secret input is write-only and is cleared from the UI on submit. A secret
  is read when the sink is configured or by the send itself, never on the settings or
  dispatch hot path. A binding names the identity the secret was stored for
  (`resend:{endpoint}`, `smtp:{host}:{port}:{username}`, `serverchan:{endpoint}`)
  plus a revision minted per save; a changed identity deletes the stored value. Only
  the core writes a binding: a settings patch from the renderer keeps the binding the
  core holds, so it can neither restore a replaced revision nor the consent tied to
  it. A save unbinds on disk before the store receives the new value, and binds only
  once that is persisted; a failed write reports `StoreUnavailable` and leaves the
  sink unconfigured rather than pairing a new value with an old binding. Every account
  runtime owns its encrypted settings and credentials are keyed by the complete
  `SessionKeyId` (homeserver, Matrix ID, device) plus sink ID. Reading, replacing or
  deleting one account's credential cannot access another account's entry. The old
  shared credential namespace is never read. Historically a runtime adopting another
  runtime's write only recorded a sink as unconfigured, because it could
  read the store between that runtime's store and bind (#1497). Removing a
  sink clears its credential first and keeps the sink when that clear fails.
- **Saving a destination (#1468).** The settings screen saves a destination as one
  command, `SaveNotificationSink`. It carries the non-secret sink, an optional secret,
  and whether the user accepted plaintext content. Validation runs before anything is
  written:
  - a malformed ServerChan SendKey is refused as `UnsupportedSendKey`;
  - an add beyond the destination limit is refused as `SinkLimitReached`;
  - a destination the settings canonicalization would drop for a missing field is
    refused as `IncompleteSink`.

  The non-secret configuration is upserted through the settings reducer under the same
  rule as any renderer patch: the renderer never names a binding. A secret is then
  stored with the unbind, store, bind sequence above. If that store fails for a
  destination the command added, the destination is removed again, so a failed add
  leaves nothing half-configured when cleanup succeeds. If credential cleanup fails,
  retain the sink ID and encrypted retry metadata until deletion succeeds; never forget
  the saved account identity before external credential cleanup. If it fails for a destination that already existed,
  the non-secret edits stay, the destination reads as not configured, and the failure
  is reported. An accepted consent is minted by the core, after the final binding, from
  the destination exactly as saved. A ServerChan consent therefore names the SendKey
  revision stored by the same command, and the renderer never builds a consent. Edits
  in the UI stay an ephemeral draft until Save. Nothing is written field by field.
- **One authority.** The route reads the same Rust-owned attention projection that
  drives the badge and the unread/mention marks; the transient candidate feeds the
  toast. Both derive from one `RoomAttentionKind` and count authority, so a message
  can never describe a state the badge does not show.
- **Targets.** Each destination has one list: direct messages, mentions and replies,
  keywords, and watched rooms and spaces. Keywords are Matrix `kind: content` push
  rules on the homeserver, shared with every client of the account; the SDK
  evaluates them into the highlight counter, so a hit ranks as a mention-kind
  candidate exactly as it does in Element. A watched target overrides the categories
  but never the read, mute, or focus suppression. Opening the settings screen writes
  nothing.
- **Keyword rules.** The keyword list is the account's own `content` rules, read back
  from the homeserver as the authority rather than mirrored into local settings, so a
  rule another client wrote shows up here too. Adding a keyword writes one `content`
  rule whose action both notifies and sets the highlight tweak, because that tweak is
  what makes the hit reach the mention-kind authority above; removing a keyword deletes
  that rule. Matching therefore stays exactly Matrix's: a whole-word, case-insensitive
  match on the message body, evaluated in the `content` position of the rule order
  (`override > content > room > sender > underride`), so a keyword wins over a room rule
  while a mute, which is an override, still wins over the keyword. The list is bounded,
  a pattern is bounded and trimmed, a duplicate is refused rather than written twice,
  and a failed write is reported as a failure instead of being shown as saved. The
  duplicate comparison is the homeserver's own: full Unicode lowercase folding of both
  sides (`koushi_state::matrix_case_key`), so `café`/`CAFÉ` and `σίγμα`/`ΣΊΓΜΑ` are one
  keyword, while width or other compatibility variants stay distinct because the
  homeserver keeps them distinct. The rule
  name is minted from the pattern rather than taken from the user: a prefix this client
  owns plus a hash of the trimmed text, so the same keyword cannot become two rules, no
  pattern text travels in a URL path, and an id that collides with a different pattern is
  refused instead of overwriting a rule this client did not write. A rule another client
  turned off is listed as off and not hidden, because it is still on the account, still
  refuses a same-pattern add, and still has to be removable.
- **Watch list.** A watched space covers every joined room that is a child of it,
  resolved from the room list when the candidate set is built, so a room added to the
  space later is covered without editing the list. The list holds ids only, never a
  label: the label is the same safe room label the badge uses, read at send time.
- **Timing.** Each destination has a dwell (default 300 s), a minimum interval
  (default 900 s), and an *only when inactive* rule (default on). Labels and
  accessible names carry the unit. A room becomes deliverable for a destination only
  when its qualifying state for that destination persists for the dwell; the timer
  is anchored on the transition into that state, so a room that keeps receiving
  messages still comes due, while a room that is read, muted, or (under the focus
  rule) focused first is cancelled and re-armed on the next transition. Rust owns the
  timers, they use the core executor's clock, and they restart after a restart rather
  than being persisted.
- **Lanes.** Each destination is an independent lane: its dwell tracker, the room ids
  it holds, its last attempt, its window sequence, its attempts, its in-flight send,
  and its retry. A lane holds room **ids**, never a rendered payload. The core wakes
  at the earliest of every lane's dwell deadline, retry deadline, and - while a lane
  holds rooms and has a credential - coalescing deadline (last attempt plus minimum
  interval), and re-checks the current projection then (#1455).
- **Delivery.** At send time the payload is rendered from the current observation of
  the held rooms, so it matches the badge at that moment (#1454). A room that no
  longer qualifies is dropped from the batch. A retry is rebuilt the same way from
  the rooms it covered: if none still qualify it is cancelled; if the rebuilt payload
  is byte-identical it reuses its idempotency key; otherwise it takes a new window
  key, preferring a possible duplicate notice to resending obsolete text. Subject,
  title, and body are notification payload text owned by Core, not the React message
  catalog: they never render inside the app, and they are rendered through the Rust
  notification catalog in the app language, resolved at send or retry time, so a held
  or retried delivery is worded in the locale current when it is sent (#1476). The
  queue is in-memory and bounded and is discarded on exit; there is no
  durable outbox. The last outcome is projected per destination: accepted by the
  service, invalid credential, not permitted, rejected, rate limited, or transport
  failure. Only a rate limit or a transport failure is retried, at most three
  attempts, never sooner than 30 s or the minimum interval and never later than 1 h.
- **Read elsewhere.** A read receipt from another device clears the room's unread
  state in the room list, so the candidate disappears and every lane drops the
  room's dwell, held id, and retry coverage. Limits: a send already handed to the
  provider cannot be recalled, and while this device is offline or has not yet
  synced the receipt it cannot know the room was read.
- **Content.** Each destination has one of three modes: **names only** (room name,
  kind, parent space name, and counts), **start of the message** (the first N
  grapheme clusters), or **entire message** (the latest eligible text message, up to
  the provider budget). The text is the newest message this device holds for the
  room - the room list's latest event - read up to 4000 characters with a
  truncated-at-source flag. Provider budgets per room are 4000 grapheme clusters for
  Resend and SMTP and 1000 for ServerChan; text cut by either limit carries a
  `[truncated]` marker and is never described as the full message. A room whose
  latest event is non-text, undecrypted, redacted, or unavailable falls back to
  names only for that room and is still delivered. Text is flattened to safe lines,
  carries no room, event, sender, or transaction identifiers, and in a ServerChan
  `desp` has Markdown punctuation escaped so it cannot inject links or images. The
  ServerChan `title` is always a single-line, names-only summary because the WeChat
  card may show only the title.
- **Plaintext consent.** Any mode other than names only requires a consent stored on
  the destination and bound to its sink kind, endpoint, and recipient (the **Recipient
  email address**, or for ServerChan the SendKey owner, so saving or clearing the SendKey
  counts as a recipient change). Any change to one of them drops the consent and
  returns the destination to names only, on load and on every patch. The copy states
  that the provider receives plaintext and that whether and how long it stores it
  depends on that provider. The setting is independent of the OS notification
  preview.
- **Direct message names (#1492).** A direct message with exactly one other member
  is named by that person, not by the room label: the partner's personal local alias
  when the destination's `direct_partner_label` is `localAlias` (the default) and an
  alias is set, otherwise the partner's full Matrix user id. A display name is never
  used, because it is not unique and often equals the bare localpart. The headline
  reads `Direct message from {name}` or `Mention from {name}` and carries no space
  name; every other room keeps `… in {room label}`. An alias is this device's private
  label, so the settings say that it leaves the device when the option is on; it is a
  name, not message text, and needs no plaintext consent. The partner's user id is the
  only Matrix identifier a digest may carry; room, event, and transaction ids never
  appear.
- **Preview (#1492).** The destination editor shows the message a destination would
  send, rendered by Core from the same `digest` code as a real send: sender name,
  subject or ServerChan title, and body. The input is the unsaved draft plus a fixed
  sample direct message whose alias, user id, and text come from the message catalog,
  never from the account's rooms. The preview renders the chosen content mode as if
  its consent were accepted, so the user sees what a text mode would send before
  agreeing. It is a stateless query: it stores nothing, needs no account, and a
  credential is never read.
- **Outcome.** Each destination shows setup completeness, the last attempt and its
  result, and a test action. The words are "accepted by the service" or a typed
  failure; the app never states that a message was received.
- **Server surface unchanged.** The pusher surface above keeps its own meaning and is
  labelled as the server's, so two controls for one channel are not read as one.

## Contact Security Details

User info shows two independent facts about another person (#1024), held in
`AppState.contact_security` for the one contact whose User info is open:

- **Their devices:** whether each retrieved encryption device key has a valid
  signature from its owner's cross-signing identity
  (`Device::is_cross_signed_by_owner()`, not `is_verified()`, which includes
  your own and local trust). Aggregate: `AllOwnerSigned`,
  `SomeNotOwnerSigned`, `NoDevices`, `OwnerIdentityMissing`; per device
  `OwnerSigned`, `NotOwnerSigned`, `OwnerSignatureInvalid` (a signature by the
  owner's account that does not validate against their current identity),
  `OwnerIdentityMissing`.
- **Your verification:** `UserIdentity::has_verification_violation()` →
  `ChangedAfterVerification`, else `is_verified()` → `VerifiedByYou`, else
  `NotVerifiedByYou`; no identity → `Unknown`. The SDK's violation is
  "previously verified, not verified now", which also follows a reset of
  *your* identity, so the GUI says the earlier verification no longer
  applies without attributing the change to the contact.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loading: ContactSecurityLoadRequested [Ready]
    Loaded --> Loading: ContactSecurityLoadRequested [Ready, same or other contact]
    Failed --> Loading: ContactSecurityLoadRequested [Ready]
    Loading --> Loading: ContactSecurityLoadRequested [Ready, replacement]
    Loading --> Loaded: ContactSecurityLoaded [matching user_id and request_id]
    Loading --> Failed: ContactSecurityLoadFailed [matching user_id and request_id]
    Loaded --> Loaded: ContactSecurityRefreshed [matching user_id, changed summary]
    Loading --> Idle: ContactSecurityClosed
    Loaded --> Idle: ContactSecurityClosed
    Failed --> Idle: ContactSecurityClosed
    Loaded --> Idle: logout/lock/switch/session clear
```

- **Read-only.** Opening User info dispatches the load; closing it or opening
  another contact dispatches close/load. Nothing pins an identity, verifies,
  withdraws verification, sets local trust, or changes sending policy.
  Expanding an explanation dispatches nothing. Load requires a Ready session;
  Close is admitted in any session state because sign-out, lock, and account
  switch unmount User info, and it only tears down.
- **Fresh retrieval, no stale confirmation.** `LoadRequested` clears the
  previous summary; the actor performs a `/keys/query` for the contact
  (`Encryption::request_user_identity`) and then reads the SDK store. A failed
  retrieval is `Failed` with no summary ("status unavailable"), never a
  confirmation. `/keys/query` answers HTTP 200 even when the contact's
  homeserver was unreachable, listing it under `failures` while the SDK keeps
  its cached keys; the SDK call does not surface that, so the actor issues the
  same typed query and treats the contact's server under `failures` as
  `Failed { Network }` (Verify user likewise refuses with `Network`) rather
  than showing the cached answer. An empty device list is `NoDevices`, and a contact without
  cross-signing is `OwnerIdentityMissing`/`Unknown`; neither is confirmation.
- **Fences.** Results whose `user_id` or `request_id` do not match the
  in-flight load are dropped, so a late answer for a previous contact or a
  previous account (the slice is reset with the other session views) never
  appears. `Refreshed` applies only on top of `Loaded` for the same contact; it
  is ignored while checking and after a failed retrieval.
- **Live refresh.** While a contact is open the AccountActor observes the
  SDK's `devices_stream()` and `user_identities_stream()`, re-reads the
  contact from the store without network on any change (device additions,
  removals, re-signing, identity changes, and changes to your own identity),
  and projects `Refreshed` only when the summary changed. It also re-reads on
  `m.direct` account-data changes (the direct chat Verify user would use, for
  example one created by a failed first attempt), after a Verify user request
  is sent or fails, and after a successful own-trust recheck (this session
  gaining or losing your cross-signing keys changes the offer). The observer is
  generation-fenced and stopped on close, contact switch, and session teardown.
- **SDK protections are unchanged.** Devices whose own self-signature is
  invalid are rejected by the SDK during `/keys/query` and never counted.
  Deleted devices leave the store. Dehydrated devices are excluded from the
  aggregate, as in Element's user device list; the SDK withholds room keys from
  unverified dehydrated devices on its own. Per-message shields and the send
  policy do not read this slice.
- **Presentation.** Routine unconfirmed devices and a contact you never
  verified are neutral (no red, warning banner, or verification prompt), also
  when a never-verified contact's identity changed. Only
  `ChangedAfterVerification` is an attention state. Your verification stays
  `VerifiedByYou` when the contact adds an unsigned device. The details carry
  no device ids, names, or key material; the GUI labels devices by ordinal and
  states that the details do not show whether a conversation is encrypted.
  The timeline-wide counterpart of **Their devices** is described in [Sender
  Device Advisories](#sender-device-advisories).
- **Verify user.** `ContactSecuritySummary.verification` is the Rust-owned
  offer: `NotOffered` for a contact you already verified or one without an
  identity; `RequiresYourCrossSigning` when this session lacks your private
  user-signing key (explained, no button); otherwise `Offered { direct_chat }`
  (also after `ChangedAfterVerification`, as re-verification). `direct_chat`
  mirrors the SDK's choice for `UserIdentity::request_verification*`: its
  first DM with the contact (`ExistingEncrypted` or `ExistingUnencrypted`),
  else a new encrypted DM (`New`). The GUI shows a confirmation step naming
  that chat; only its Send action dispatches
  `ContactSecurityRequest::RequestVerification`, which the runtime projects as
  `VerificationRequestSent` (routed only if the reducer accepted it). The
  AccountActor sends the in-room request, starts SAS as the requester once the
  contact accepts, and reuses the shared confirm/mismatch/cancel/timeout
  paths; on completion it re-reads the open contact so the row shows
  `VerifiedByYou`. Failure and cancellation settle the shared flow as
  `Failed`/`Idle`, after which the offer is shown again.
- **Busy.** `ContactSecurityState.verification_busy` is derived by the reducer
  after every action: `true` while a contact is open and the shared
  `E2eeTrustState.verification` flow is in progress (`Requested`, `Accepted`,
  `SasPresented`, `Confirming`, with anyone or for this session), else
  `false`; a flip emits `ContactSecurityChanged`. While busy and the flow is
  not with this contact, the GUI explains that another verification is in
  progress instead of offering Verify user. A `RequestVerification` the
  reducer refuses for that reason fails with `VerificationInProgress`, not
  `SessionRequired`.
- For room-based user verification, the SDK waits up to 60 seconds for the
  contact's joined membership before sending the request. This avoids relying
  on delivery of a pre-join event through backfill; if no join is observed
  before the deadline, the request fails with a timeout and is not sent.

## Sender Device Advisories

The timeline shows a small neutral ⓘ beside a sender's name when that sender has
at least one device they never confirmed (#1494). It is the timeline-wide
counterpart of the **Their devices** row in [Contact Security
Details](#contact-security-details) and uses the same classification:
`ContactDeviceStatus::SomeNotOwnerSigned` over non-dehydrated devices
(`Device::is_cross_signed_by_owner()`). It says nothing about your own
verification of the sender, and nothing about which device sent a message.

`AppState.sender_device_advisories.rooms` maps an open room to the set of user
ids that currently earn the mark. A room without an entry, or a user missing
from its set, shows no mark.

```mermaid
stateDiagram-v2
    [*] --> Absent
    Absent --> Present: SenderDeviceAdvisoriesUpdated [Ready, non-empty set]
    Present --> Present: SenderDeviceAdvisoriesUpdated [Ready, changed non-empty set]
    Present --> Absent: SenderDeviceAdvisoriesUpdated [empty set]
    Absent --> Absent: SenderDeviceAdvisoriesUpdated [empty set, or not Ready, or room unknown]
    Present --> Absent: SenderDeviceAdvisoriesCleared [Room timeline closed]
    Present --> Absent: logout/lock/switch/session clear
```

- **Owner.** The `TimelineActor` of kind `Room` owns the observation for its
  room. Thread and focused timelines do not run one; their rows read the same
  room entry, so a sender who appears only in a thread or a focused window shows
  no mark there. The observation starts with the actor; at most one store read
  is in flight per actor, and stopping the actor aborts it and drops its SDK
  handles inside the runtime (overview Async Rule 12). On unsubscribe the actor
  projects `SenderDeviceAdvisoriesCleared { room_id }`.
- **Who is classified.** The distinct senders of the actor's loaded window,
  excluding the viewing user, newest first, capped at 64 users. Senders beyond
  the cap show no mark. Room members who never appear in the window, and ignored
  users (whose events the timeline drops), are not classified.
- **Who earns the mark.** Only a sender whose classification is
  `SomeNotOwnerSigned`. A sender without a cross-signing identity
  (`OwnerIdentityMissing`) earns no mark: MSC4153's `CrossSignedOrLegacy`
  treats such legacy senders separately, and Koushi does not single them out.
- **Store only.** Classification reads the SDK crypto store
  (`get_user_identity`, `get_user_devices`); it never issues `/keys/query`.
  A user whose devices the SDK has not fetched yet has no devices in the store
  and earns no mark. A failed store read keeps the last projected set; it is
  never turned into a confirmation or a new mark. Unencrypted rooms project an
  empty set; the encryption state is re-read on every classification, so a room
  that turns encryption on gains marks at its next re-classification without
  reopening.
- **Refresh.** The actor re-classifies when the sender set of its window
  changes, and when the account-wide `devices_stream()` or
  `user_identities_stream()` reports a user in that sender set (updates for
  other users are ignored; bursts are coalesced into one read). The read runs
  off the actor mailbox, so a slow store read never delays timeline diffs, and
  a result for an older sender set is dropped. The actor projects
  `SenderDeviceAdvisoriesUpdated { room_id, user_ids }` through its
  generation-fenced sender, only when the set changed. The reducer accepts it
  only in a Ready session and only for a room in `state.rooms`; an empty set
  removes the entry (`Absent --> Absent` is a no-op).
- **Presentation.** The mark is muted and never red, as in Contact Security
  Details. Its tooltip says the sender has devices they have not confirmed.
  Activating it opens the advisory dialog: **View in User info** opens that
  sender's User info (which performs the fresh retrieval), and **Let them know**
  starts the advisory direct message below. Nothing is sent automatically, and
  no verification is requested. The slice carries user ids only, never device
  ids, names, or counts.
- **Advisory direct message.** The dialog offers a message language (every
  catalog locale except pseudo; default: the current UI locale, or `en` when
  the UI locale is pseudo). **Let them know** calls the desktop command
  `start_advisory_direct_message` with the localized advisory text and
  `create_if_missing = false`. Core, not React, decides whether a reusable
  direct chat exists: the command dispatches `StartDirectMessage` with
  `missing = Report`, and when the SDK's get-or-create lookup (`get_dm_room`)
  finds none, the room actor emits `DirectMessageMissing { request_id }` and
  creates nothing; the command settles as a benign no-op with
  `status = "missing"`. The dialog then asks whether to start a direct message
  with the sender; only its confirm action repeats the call with
  `create_if_missing = true` (`missing = Create`). Cancelling creates nothing.
  Once a direct chat is resolved, the adapter seeds the draft (main-composer
  draft rules, `ComposerDraftSeeded`) before selecting the room, and reports
  `draft = "seeded"` or `draft = "kept_existing"` as decided there; the dialog
  tells the user when their existing draft was kept.

## Desktop Application Updates

The desktop adapter owns one process-wide update lifecycle. It is independent
of account/session readiness and consumes the Rust-owned
`SettingsValues.updates.auto_check` and `SettingsValues.updates.include_prereleases`
preferences.

```mermaid
stateDiagram-v2
    [*] --> Unsupported: packager marker present (reason=package_managed)
    [*] --> Unsupported: no install backend or updater trust material (reason=build)
    [*] --> Idle: platform enabled with an install or notification backend
    Idle --> Checking: startup/24h/setting enabled/manual check
    Checking --> UpToDate: check has no newer release
    Checking --> Idle: update channel changes
    Available --> Idle: update channel changes before download approval
    Available --> Checking: manual/scheduled check refreshes candidate
    Checking --> Available: newer release found or refresh failed (previous offer retained)
    Available --> Downloading: DownloadUpdate confirmed (install-capable candidate)
    Checking --> Failed: check failed with no retained offer
    Downloading --> Ready: download and signature verification succeeded
    Downloading --> Failed: download or verification failed
    Ready --> Installing: RestartToInstall
    Installing --> Failed: installation failed
```

- `up_to_date` carries the current public version after either automatic or
  manual checks. It does not automatically open the update dialog. A manual
  request joining an active automatic check observes that check's completion.
- A disabled `auto_check` preference issues no network request. Turning it off
  suppresses later scheduled checks; turning it on triggers one check unless an
  undownloaded candidate is already presented, which it preserves rather than
  discarding.
- `include_prereleases` is independent of `auto_check`. When enabled, stable
  and pre-release feeds are both checked and the greatest SemVer candidate is
  selected. A pre-release identifier such as `-alpha.1`, `-beta.1`, or `-rc.1`
  marks a pre-release; build metadata does not.
- Manual checks are available directly from **Koushi → Check for Updates…**,
  even before sign-in and when `auto_check` is disabled. This opens the one
  process-wide Software update dialog, containing status, preferences, explicit
  download, and explicit restart actions. Updates are not buried in account
  settings and do not open a second native confirmation dialog.
- Closing the dialog, pressing Escape, deferring, or leaving the offer
  unanswered is temporary: the next fresh offer generation (a scheduled or
  manual check) presents it again. **Ignore this version** stores the exact
  version until Koushi exits and suppresses its automatic reminders while
  background checks continue; a newer eligible release is still announced, and
  a manual check still reports the ignored version. Ignore is honored only for
  the version currently offered, so a stale request for a replaced version is
  rejected and cannot desynchronize the stored decision from the projection.
- Changing the release channel invalidates unapproved candidates and in-flight
  results. When automatic checks are disabled this performs no network request;
  otherwise the new channel is checked. Explicitly approved downloads and
  verified artifacts remain fixed; the channel control is disabled while
  downloading, ready, or installing, and any external policy change applies to
  future checks only.
- Duplicate triggers while checking, downloading, ready, or installing are
  coalesced. A startup, 24-hour, or manual check while an undownloaded
  `available` candidate is presented instead refreshes the feeds, replaces the
  offer with the newest eligible release, and invalidates the previous
  candidate generation. A transient refresh failure retains the previous offer
  under the refreshed generation (still downloadable) and reports
  `check_failed`; an eligible response with no release withdraws it. There is
  one verified pending artifact slot. Admission, lifecycle,
  artifact ownership, policies, and operation generation share one serialized
  transition boundary. Stale settings revisions and late operation completions
  cannot replace newer state. Events preserve transition order; network,
  installation, and asynchronous waits never run under the lifecycle mutex.
- Download approval identifies the displayed candidate generation; stale clicks
  cannot approve a replacement candidate. Updater-owned work is canceled and
  joined on owner shutdown rather than detached.
- `available` exposes the release version, an opaque candidate generation, the
  `ignored` and `check_failed` flags, and whether the candidate is notification-only.
  Notification-only candidates also expose the selected public release URL and
  cannot enter download or install. `ready` exposes the release version.
  `failed` exposes only a coarse
  stage/kind and is recoverable; it never blocks startup or login.
- Installation and relaunch require explicit user intent. Windows builds with
  an embedded updater key use signed NSIS updates; no-key builds remain
  notification-only. On Windows, `Ready` transfers its verified artifact once
  to the shutdown coordinator while stopping updater admission. The coordinator
  joins the updater and requires successful Core cleanup before invoking the
  installer, which terminates the process and owns relaunch. Core failure or
  timeout prevents installation. Installer failure after cleanup causes a
  coarse diagnostic and ordinary exit, not a recoverable stopped-Core UI.
  Concurrent install/quit requests share the atomic shutdown claim. Linux
  remains `unsupported`.
- `unsupported` carries a `reason`. `reason: build` means this target has no
  install backend or this build has no updater trust material; `reason:
  package_managed` means a distribution package that owns the installed files
  installed the empty marker `/usr/share/koushi-desktop/package-managed`. The
  marker is probed once at startup, only on Linux, and its contents are
  ignored: presence alone forces `unsupported{reason: package_managed}` before
  any backend selection. The marker wins over an otherwise capable build, and
  `unsupported` never transitions to `idle`, `checking`, or any other state at
  runtime: no trigger in it claims work, emits a feed request, or constructs an
  installer process (`pkexec`, `sudo`, `dpkg`, `rpm`).
- On macOS, a successful installation records relaunch intent and enters the ordinary
  graceful-shutdown barrier. The updater owner must finish and Core shutdown
  must settle before the final native restart request. A native restart event
  that cannot be prevented is not itself a shutdown barrier.
- Core completion acknowledges AccountActor cleanup, not merely submission of
  its shutdown message. Waiters may cancel without losing the completion signal;
  abnormal owner termination is a failure, never a successful acknowledgement.
- On macOS, after the updater (including any active native installer) settles, Core command
  submission and acknowledged cleanup share a ten-second deadline. On timeout or
  failure, record a coarse forced-exit diagnostic and authorize ordinary exit,
  never automatic restart. This fallback does not assert persistence succeeded;
  late completion cannot upgrade it to restart. Native installation is not
  interrupted by this Core deadline.

### UI readability #130

- Home is the account-level activity surface. The Home rail button opens
  Home and resets the main content to `Activity / Recent`; normal in-app Home
  navigation may preserve the current Home subsection.
- Activity `Recent` and `Unread` are message-centric inbox views. Event-backed
  rows foreground the sender avatar/display label and timestamp, then show
  context (`DM` or `Room · Space / Room`) and preview. Room-unread placeholders
  stay typed and eventless inside Rust but are replaced by resolution status in
  the GUI until real message rows are available.
- People and Profile are right-panel states separate from Room info. Room info
  may link to People but must not render the dense member-card list.
- Thread-list display ordering is a Rust-owned setting. The SDK timeline/order
  is canonical; the UI receives a projected display order.
- Room/DM list sorting is a Rust-owned room-list projection setting with at
  least recent-first and locale-normal modes.
- Plain-text URL linkification and link-preview URL extraction use one
  Rust-owned Unicode-aware policy. React renders only the projected URL ranges
  and preview DTOs.
- Avatar MXC URIs, thumbnail state, and user-room avatar associations are
  account-scoped sensitive metadata. Debug, logs, tests, QA tokens, fixtures,
  and issue evidence must redact real values.

## MCP Assistant Approval

The consent broker in `koushi-mcp-host` owns one process-wide approval
lifecycle (#1536). It is independent of account readiness and of the GUI
reducer: tool calls never reduce `AppAction`s. The desktop adapter forwards its
`McpAssistantsState` and the user's answers; the headless QA host constructs
it in fail-closed mode.

```mermaid
stateDiagram-v2
    [*] --> Granted: store holds (client, account, permission)
    [*] --> Refused: FailClosed mode [consent_required]
    [*] --> Refused: denied earlier this bridge run [not_permitted]
    [*] --> Refused: per-client or total cap reached [busy]
    [*] --> Pending: no grant (new, or joins the pending key)
    Pending --> Granted: Allow, store write succeeded
    Pending --> Pending: Allow, store write failed (waiters get internal)
    Pending --> Pending: caller timed out or disconnected (call dropped, preview cleared)
    Pending --> Denied: Deny (key remembered for the run)
    Pending --> Granted: permission turned on in settings
    Pending --> Closed: Remove access (waiters get not_permitted)
    Pending --> Closed: expired after 5 minutes
    Pending --> Closed: bridge stopped or turned off (waiters get koushi_unavailable)
```

- **Keys and fencing.** A pending approval is keyed by (client name, account
  id, permission); a call with the same key joins a live one, and the dialog
  then shows the newest caller's room and message and how many calls wait.
  Allow settles every approval with that key. Each has a monotonic
  `request_id`, and answers name it. An answer for an unknown, expired, or
  already settled id is a no-op reported as `stale`.
- **Admission.** The account must resolve to a live account before an approval
  exists; an unknown account answers `account_unavailable` with no dialog. A
  send's room label is shown only when the room resolves to a joined room, and
  room existence is checked after consent, so consent cannot probe
  membership.
- **Waiting.** A call waits up to 40 s, then answers `consent_required`; the
  approval stays pending, so a later Allow lets the retry pass. A call whose
  connection closes is dropped and never runs its tool. When the last waiter
  leaves, the message preview is cleared.
- **Store writes.** Allow, Deny, and settings changes take one async writer
  lock. Writes re-read `connections.json` and atomically replace it; then,
  under the state lock, the new store is installed, waiters are woken, and the
  state is published. Every write bumps a store generation, and a read that
  began before a write never replaces what the write installed, so a
  revocation cannot briefly come undone. A missing file is created; a
  malformed, unreadable, or newer-schema file is never overwritten, and the
  failure is published as the store status.
- **Denial memory** lasts until the permission is turned on in settings, the
  assistant is removed, the bridge is turned off, or the app restarts.
- **Caps.** At most 4 pending keys per client name and 16 in total.
- **Lock discipline.** One `std::sync::Mutex` guards broker state, with no
  await and no file I/O under it; each mutation publishes on the `watch`
  channel before the lock is released.
- **Presentation.** The dialog never takes initial focus on Allow, and Allow
  ignores activation for one second after a request appears, in the dialog and
  in the settings page's list of open approvals. Window attention shows a
  hidden window and requests attention without calling `set_focus`; platform
  show/unminimize behavior may still bring the window forward.
- `Debug` of the state redacts client names, account ids, room labels, and
  previews; diagnostics record closed codes only.

The bridge lifecycle follows the setting:

```mermaid
stateDiagram-v2
    [*] --> Disabled: before the first settings load, or load failed
    Disabled --> Running: mcp.enabled and the socket bound
    Disabled --> StartFailed: mcp.enabled but binding failed
    Running --> Disabled: mcp.enabled turned off (connections closed, pending dropped)
    StartFailed --> Disabled: mcp.enabled turned off
```

- Turning the bridge off signals every connection, waits for them (aborting
  after 5 s), resets the broker, and removes the endpoint file and socket. A
  later start owns the socket path alone; a dropped old handle never removes a
  newer bridge's files. On process exit the stop signals and resets without
  waiting.

## MCP Message-Action Retry Ledger

The account actor owns one bounded ledger for direct message actions that
carry a caller retry key (`DirectRetryKey` on `DirectMessageRequest::Edit` and
`ThreadReply`; `account/direct_action_ledger.rs`, #1681, #1660). It is keyed by
(client, action, room, target event, `client_request_id`), holds at most 128
entries, and is not persisted. Every transition takes a `std::sync::Mutex`
with no await under it.

```mermaid
stateDiagram-v2
    [*] --> Running: fresh key, ledger has room, a slot is free
    [*] --> [*]: no slot (Capacity), or ledger full of running/ambiguous entries
    Running --> Settled: action succeeded (result kept)
    Running --> Ambiguous: Unavailable, including the 45 s action deadline
    Running --> [*]: any other failure (nothing was submitted)
    Running --> [*]: unsettled 600 s after its action deadline (aborted task)
    Settled --> [*]: 600 s after settling, or evicted as the oldest settled entry
    Ambiguous --> [*]: 600 s after the failure
```

- **Admission.** A request with no retry key bypasses the ledger. A known key
  answers before any slot is taken: `Settled` replays its result, `Running`
  and `Ambiguous` answer `DuplicatePending`. A fresh key is claimed, then takes
  a direct-action slot; if none is free the claim is removed and the call
  answers `Capacity`. The session must be ready before the ledger is read.
- **Settle guard.** A claim carries a generation token. Only the task that
  holds the current token settles it, so a late completion of a claim that
  aged out cannot overwrite a newer claim of the same key.
- **Capacity.** A claim on a full ledger evicts the oldest `Settled` entry.
  `Running` and `Ambiguous` entries are never evicted before they expire; when
  only those remain the claim is refused with `Capacity`. Live `Running`
  entries are bounded by the four per-account slots, below the limit.
- **Reset.** The ledger lives with the account actor and is not cleared by a
  session change inside it, so an unexpired key keeps guarding its retry.
  Actor shutdown aborts running tasks without settling them and drops the
  ledger; a new account actor starts empty. Any task that ends without
  settling leaves its claim to expire by the rule above.

## Historical key recovery

`RoomManagementState.history_keys` projects room-scoped recovery attempts.
`Idle -> Sending -> Requested` follows an explicit command; network, storage,
membership, trust, visibility, limit or validation failures settle as `Failed`.
After one or more valid imports, a later refusal/limit is `Partial`, never full
success. Each attempt has a monotonically increasing generation; updates from
an older attempt cannot replace a retry, and delayed Sending cannot regress a
settled state in the same generation. A session reset removes the projection.
Wire nonces, public device pins and chunk receipts live only in the encrypted
SDK crypto store and Core actor. Private keys never enter this state.
Manual verification of a peer identity is not a start, disclosure or import
guard. Its device must be signed by its owner, unblocked, without a verification
violation, and match the pinned device and master keys. These guards apply to
cached replies and late imports as well. SDK forwarding provenance retains the
peer's actual verification state.

```mermaid
stateDiagram-v2
    Idle --> Sending: explicit or guarded startup request
    Sending --> Requested: encrypted request accepted by server
    Sending --> Failed: guarded failure
    Requested --> Requested: validated reply chunk imported
    Requested --> Partial: failure after some imports
    Requested --> Failed: failure before imports
    Failed --> Partial: late valid chunk after a refusal
    Partial --> Partial: additional valid chunk or failure
    Requested --> Sending: explicit retry advances presentation generation
    Failed --> Sending: explicit retry
    Partial --> Sending: explicit retry
```

Requested means exactly 「要求済みです」, with manual retry still available.
Reply chunks never cause a success claim about all room history: peers may be
offline, unsupported, device-ineligible, or missing keys. Default peer selection
and startup administrator-only cooldown follow the historical recovery design.
Unanswered per-device nonces and fixed expiry survive retries and restart;
admission and successful import are separate durable records. Completion
tombstones re-acknowledge replayed replies even after target narrowing. Storage
failure or operation timeout stops the worker before further writes; a new
session reconciles durable records and can retry.


## Private current-session token reads (#1519)

Explicit Reveal/Copy has non-secret Pending/Completed/Unavailable operation status.
Admission requires the exact Ready account/session. Completion on the private reply
channel is fenced against account/session replacement, lock or logout; closed reply
owners discard results. No token enters serializable product state or event replay.
The renderer fences its DOM lifetime and clears on Hide, close and session change.

## Private Recent Activity reads (#1550)

A private Core read obtains the existing Recent projection without transitioning
Account Activity out of Closed or changing navigation, receipts or unread counts.
The MCP snapshot lifecycle is Absent -> Retained -> Expired/Invalidated, with
bounded immutable rows and opaque caller/account/session/query-bound continuation.
Every page revalidates grants and room eligibility; invalid continuation is an
explicit resync_required error, never an empty success or silent reset.


## Selected settings topic observations (#1571)

An explicit successful settings load establishes the latest target demand. Joined
room updates wake a local SDK read for that target only. The resulting observation
updates topic and its exact permission only when session epoch and selected target
still match. Pending/failed operations, drafts and selected target remain unchanged;
idempotent observations produce no state change. Session/target replacement clears
the actor demand, and existing room-observer teardown owns subscription shutdown.

### Topic write settlement requires local SDK commit

A Room/Space topic write remains pending after its HTTP acknowledgement. Before
sending it, the existing session subscribes to the SDK's room-scoped committed
update stream. The same bounded operation drives HTTP and room updates together;
no task or typed-event callback owns another part of its lifetime. Only the last
`m.room.topic` event with empty state key in a `State::After` batch is canonical
batch proof. `State::Before` and other room updates wake a local canonical SDK
state read; timeline events never supply current-state proof. A current-state
read after acknowledgement also covers already committed/idempotent writes.

Up to 32 distinct canonical proof event IDs are retained privately while awaiting
the exact acknowledged event ID. An exact current canonical state read can prove
success independently of queued update history. Otherwise, observed SDK broadcast
lag/closure, proof overflow, or the ten-second send/commit deadline fails closed
without resending; lost history itself never proves success. Receiver
ownership ends on completion, failure, cancellation or timeout. Room-update
payloads are dropped before any local-store await, and topic contents and event
IDs are never logged. After the matching commit, the operation returns a fresh
SDK settings snapshot; a later real remote topic may supersede the local write.

### Bounded SDK repair of omitted requested metadata

Some local Tuwunel responses omit requested canonical topic state even when their
timeline contains a topic change and the authenticated state endpoint confirms
that change. The SDK's existing MSC4186 response owner may repair only requested
`m.room.topic` or `m.room.power_levels` entries with an empty state key that are
absent from `required_state` but present in the timeline. A supplied canonical
entry always wins. Timeline contents and outgoing request values are never used
as replacement state.

Repair uses the SDK's existing requested-state selector-union semantics. Explicit
room subscriptions receive priority, followed by stable room/type ordering. Each
response attempts at most eight distinct room/type repairs, with concurrency two,
one two-second total deadline, no retries, and at most 256 KiB of accepted bytes
per fetched full event. Each GET uses the same authenticated client and must
validate the full event's room ID, type, empty state key and event ID.

This work belongs to the existing post-HTTP response task while its position
guard remains held. Network work happens before acquiring the global state-store
lock. Validated events enter the ordinary SDK state processor and its existing
uncancellable persistence/RoomInfo handoff; no session, polling loop, side cache,
or separate permission/trust decision is introduced.

Failure, timeout, malformed data or budget exhaustion leaves that entry unrepaired
and preserves ordinary sync processing. Lost metadata is not success evidence;
the writer's canonical-commit barrier still fails without proof. Bounded repair
does not promise complete recovery during bursts above its budget. Diagnostics
are restricted to static reasons and aggregate counts, without identifiers or
state contents.
No synthetic topic snapshot, additional session, value cache or network polling
is used.


## Incoming verification recovery scope (#1534)

The existing bounded UnknownSender -> QueryInFlight -> Claimed -> Delivered owner
also admits in-room requests. Pending keys include transport and room identity,
and typed delivery is committed exactly once per claimed request. Old/reversed
key-query responses, expiry and interrupted delivery preserve the existing retry
and rollback guards. A request in another room or transport cannot match an
existing string-indexed request without full FlowId equality.

A matching in-room peer Cancel terminalizes the retained request within the same
bounded owner, including an in-flight claim/device lookup. A later key response
cannot materialize or publish an actionable canceled request; unrelated room or
transport flows remain unchanged.

The private access-token disclosure UI is fenced by a non-secret,
process-unique `session_disclosure_epoch` allocated by the App runtime at creation
and on every session-state change. It is independent of per-account sync epochs,
so replacing a runtime with the same account/device cannot preserve a disclosure.
It is published only as the frontend's `session_epoch`; it contains no identity
or credential and never authorizes token access. The private token reply retains
its separate admission/delivery revision checks.

Successful settings loading for a currently joined Room/Space admits an explicit
management synchronization demand through the existing subscription-residency
owner (#1571). The current session Arc and backend run generation fence admission (the local
room-list projection counter is a different lifetime);
the owner preserves leave tombstones and unions valid demand into the existing
session-resident set. No GUI timeline is mounted, no separate subscription
lifecycle is created, and repeated retained-target reads are no-ops. The ordinary
first-subscription security policy remains in force.

## Timeline Mutation Lane (#1482)

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Executing: valid admission
    Executing --> ExecutingQueued: admission below bounds
    ExecutingQueued --> ExecutingQueued: queued expiry or stale generation / fail and release
    Executing --> TimedOutExecuting: client deadline / fail once, retain SDK execution
    ExecutingQueued --> TimedOutExecuting: active deadline / fail once, retain queue
    Executing --> Idle: SDK completion / settle
    TimedOutExecuting --> Idle: SDK completion / release only
    ExecutingQueued --> Executing: SDK completion / start next valid request
    TimedOutExecuting --> Executing: SDK completion / start next valid queued request
    Executing --> Idle: retire presentations, cancel and await owner
    ExecutingQueued --> Idle: retire presentations, cancel and await owner
    TimedOutExecuting --> Idle: retire presentations, cancel and await owner
```

Session manager command admission transfers edit/redact/reaction work to a
retained execution owner. Each per-view/generation/event FIFO has states Idle,
Executing, ExecutingQueued and TimedOutExecuting. Idle admission starts one SDK
future; further admissions queue below eight entries. Global occupancy is 64,
including ingress and timed-out execution. Rejection emits QueueOverflow.

Before execution, invalid originating generation emits NotSubscribed. Target
content and own reaction presence are revalidated on that view's SDK controller;
a pending local reaction also prevents a second add. Existing success remains
SDK diffs only; failure emits correlated OperationFailed. Different views have
independent controllers and retain existing SDK queue/cache/sync observation.

Each admission has one 30-second client deadline. A queued expiry fails/removes
that operation and releases its permit. An executing expiry emits one failure
and enters TimedOutExecuting, retaining the future, target and permit until SDK
settlement so rollback can finish; no successor overtakes it. SDK completion
settles a still-live request or only releases an already-timed-out execution,
then starts the next valid unexpired request. Duplicate/retired completion is
inert. Unsubscribe/replacement invalidates queued work but leaves active work
owned. Shutdown closes admission, fails queued requests, retires presentation
actors, then cancels and awaits the execution owner. A drop-backed guard settles
any still-retained request exactly once on cancellation.

Pending sends record coordinator insertion and actor publication as distinct
stages with one opaque lifecycle correlation. Actor publication means a
successful generation-fenced InitialItems/ItemsUpdated containing the pending
row. It does not mean renderer receipt; no renderer receipt channel is added.

## Wake-feed row and subscription lifecycle (#2125)

Canon for #2118 as shipped and for the #2124 target; stages are named per item.

### Row lifecycle

`received` → `allow-list` → `committed` → `delivered` → `acknowledged` →
`retained` or `expired`.

- **received**: the sync handler sees a message or a stripped invite. The
  account's own events and edits end here.
- **allow-list**: the sender is checked against the effective allow-list before
  anything is stored. A sender outside it ends here; the event produces no row
  and is not retained anywhere.
- **committed**: the row gets the next per-account sequence number and is written
  to the account's encrypted store before the sync response is acknowledged. The
  event id de-duplicates a replay. Three failed persists mark the feed unhealthy.
- **delivered**: as shipped, a `wait_for_mentions` call returns the row (pull).
  Target (#2132): Core also pushes it to the profile's subscriber.
- **acknowledged**: as shipped, the cursor the caller presents next is the only
  acknowledgement; Core keeps no per-reader state. Target semantics: **open
  decision**, below.
- **retained or expired**: rows stay until 1000 rows or 30 days are exceeded,
  oldest first. A cursor before a dropped row is `expired_cursor`, reported as
  `resync_required`; it never restarts at the head. Acknowledgement does not
  delete a row.

### Subscription lease (target, #2132)

States: `free` → `held(connection)` → `free`.

- **acquire**: a connection presenting profile P subscribes; if P is `free` it
  becomes `held` by that connection.
- **`profile_busy`**: if P is `held`, a second connection's subscription fails
  with the typed error `profile_busy`. That connection may still make requests.
  A profile bound to another account never shares the lease.
- **release**: the lease returns to `free` when the holder disconnects, however
  it ends (close, crash, host shutdown). Nothing is acknowledged by releasing; a
  later subscriber resumes from its own cursor.

### Cursor acknowledgement (open decision)

Whether and when Core treats a pushed row as received by the agent, and whether
a push without a harness-side receipt may advance a cursor, is **undecided**. It
waits for the four harness verifications (#2126, #2127, #2128, #2129), because a
harness that cannot tell a plugin that the agent received an event constrains the
rule. Decided in #2132. Until then, no code may assume a push advances a cursor.

## Saved Messages (#60)

Personal saved messages (bookmarks) are Rust-owned account state persisted in
Matrix private global `account_data` under event type
`app.koushi.saved_messages`. The persisted payload stores only
`{ "items": [{ "room_id", "event_id", "ts" }] }` — Matrix room/event IDs and
save timestamps in Unix epoch milliseconds. Message bodies, snippets, senders,
room names, and any decrypted or plaintext-derived content never enter the
event payload, `Debug` output, diagnostics, or QA tokens/artifacts.

`AppState.saved_messages` (`SavedMessagesState`) tracks the authoritative
bookmark list (`items`, keyed by `(room_id, event_id)` and canonically ordered
newest save first — `ts` descending, then `room_id` ascending, then `event_id`
ascending), the independent load lifecycle (`load: SavedMessagesLoadState`),
and the mutation lifecycle (`operation: SavedMessagesOperationState`).

### Load lifecycle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loaded: SavedMessagesHydrated [Ready]
    Idle --> Loaded: SavedMessageOperationSucceeded or SavedMessageOperationFailed(Some(items))
    Idle --> Loading: SavedMessagesLoadRequested(request_id) [Ready]
    Loaded --> Loaded: SavedMessagesHydrated [Ready]
    Loaded --> Loaded: SavedMessageOperationSucceeded or SavedMessageOperationFailed(Some(items))
    Loaded --> Loading: SavedMessagesLoadRequested(request_id) [Ready]
    Failed --> Loaded: SavedMessagesHydrated [Ready]
    Failed --> Loaded: SavedMessageOperationSucceeded or SavedMessageOperationFailed(Some(items))
    Failed --> Loading: SavedMessagesLoadRequested(request_id) [Ready]
    Loading --> Loading: SavedMessagesLoadRequested(newer_request_id) [Ready]
    Loading --> Loading: SavedMessagesHydrated ignored while Loading
    Loading --> Loading: SavedMessageOperationSucceeded or SavedMessageOperationFailed(Some(items)) preserves Loading
    Loading --> Loading: stale SavedMessagesLoaded or SavedMessagesLoadFailed ignored
    Loading --> Loaded: SavedMessagesLoaded(matching request_id) [Ready]
    Loading --> Failed: SavedMessagesLoadFailed(matching request_id) [preserves last items]
    Idle --> Idle: LogoutRequested / clear_session_views
    Loading --> Idle: LogoutRequested / clear_session_views
    Loaded --> Idle: LogoutRequested / clear_session_views
    Failed --> Idle: LogoutRequested / clear_session_views
```

### Save / Unsave lifecycle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Working: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + valid IDs]
    Idle --> Failed: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + invalid room_id/event_id]
    Succeeded --> Working: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + valid IDs]
    Succeeded --> Failed: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + invalid room_id/event_id]
    Failed --> Working: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + valid IDs]
    Failed --> Failed: SavedMessageSaveRequested or SavedMessageUnsaveRequested [Ready + invalid room_id/event_id]
    Working --> Working: newer Save/Unsave request [Ready + valid IDs]
    Working --> Failed: newer Save/Unsave request [Ready + invalid room_id/event_id]
    Working --> Working: stale, duplicate, or wrong-operation Succeeded/Failed ignored (not pending)
    Working --> Working: superseded pending Succeeded/Failed reconciles items, operation unchanged
    Failed --> Failed: superseded pending Succeeded/Failed reconciles items, operation unchanged
    Working --> Succeeded: SavedMessageOperationSucceeded(matching request_id + operation) [Ready]
    Working --> Failed: SavedMessageOperationFailed(matching request_id + operation) [optional server reconcile]
    Idle --> Idle: LogoutRequested / clear_session_views
    Working --> Idle: LogoutRequested / clear_session_views
    Succeeded --> Idle: LogoutRequested / clear_session_views
    Failed --> Idle: LogoutRequested / clear_session_views
```

- **Session guard:** `SavedMessagesHydrated`, `SavedMessagesLoadRequested`,
  `SavedMessagesLoaded`, `SavedMessageSaveRequested`,
  `SavedMessageUnsaveRequested`, and `SavedMessageOperationSucceeded` require a
  `Ready` session. `AccountCommand::SavedMessages` is gated on a `Ready`
  session in `command_policy` and emits `CoreFailure::SessionRequired`
  otherwise. Logout and `clear_session_views` reset `AppState.saved_messages`
  to `SavedMessagesState::default()` and emit `UiEvent::SavedMessagesChanged`
  if it was non-default.
- **Session-start hydration:** `AccountActor` reads `app.koushi.saved_messages`
  during session-start account hydration and dispatches
  `AppAction::SavedMessagesHydrated`. Hydration is ignored while an explicit
  `SavedMessagesLoadState::Loading` request is in flight so it cannot clobber
  a fresher explicit `List` request.
- **Input validation guard:** `room_id` must start with `!` (length > 1, no
  whitespace/control chars) and `event_id` must start with `$` (length > 1, no
  whitespace/control chars). Invalid inputs settle immediately in the reducer
  to `SavedMessagesOperationState::Failed { failure_kind: InvalidRoomId | InvalidEventId }`
  without mutating `items`, and `AppActor` emits
  `CoreEvent::OperationFailed { failure: CoreFailure::SavedMessagesOperationFailed { kind } }`
  without routing a network request.
- **Timestamp validation guard:** A saved timestamp is a non-negative Unix
  epoch-millisecond `ts` no greater than `MAX_SAVED_MESSAGE_TIMESTAMP_MS`
  (8,640,000,000,000,000, the JavaScript `Date` maximum, so the React webview
  can render it without `RangeError`). `parse_saved_messages_content` and
  `normalize_saved_messages` drop entries with an out-of-range `ts`, keeping
  good entries from mixed payloads, and a local save saturates its clock
  timestamp to that maximum.
- **No optimistic mutation & read-modify-write authority:** Valid `Save` /
  `Unsave` requests enter `Working` without mutating `items`. `AccountActor`
  fetches the latest `app.koushi.saved_messages` from the homeserver before
  applying the change so out-of-band updates from other devices are preserved.
- **Idempotent duplicate save:** Saving a `(room_id, event_id)` already present
  in the authoritative account data performs no write, preserves the existing
  entry and its original `ts`, and settles as `Succeeded` +
  `AccountEvent::SavedMessagesUpdated`.
- **Unsave of a non-saved item:** Unsaving a `(room_id, event_id)` absent from
  the authoritative account data performs no write, reconciles local `items`
  with the fresh server list, settles as
  `Failed { failure_kind: SavedMessagesFailureKind::NotSaved }`, and emits
  `CoreEvent::OperationFailed { failure: CoreFailure::SavedMessagesOperationFailed { kind: NotSaved } }`.
- **Superseded mutations:** Every valid `Save` / `Unsave` request is recorded
  in `pending_mutations` (`request_id` + `operation`) when it enters `Working`.
  A newer request replaces `operation`, but the older request was already
  routed and its write may land on the homeserver, so its completion still
  settles: it is removed from `pending_mutations` and, when it carries a list
  (`Succeeded`, or `Failed(Some(items))`), reconciles `items` (and `load` as
  below) without touching the newer `operation`. A completion that carries a
  list also drops every older pending request, so a late older completion
  cannot regress `items` to an older snapshot. A failed `Save` whose read
  succeeded but whose write failed carries the list it read
  (`Failed(Some(items))`), like `Unsave`.
- **Load state on mutation settlement:** A mutation completion that
  reconciles `items` sets `load` to `Loaded` from `Idle`, `Loaded`, or
  `Failed`, and leaves `Loading { request_id }` intact so an in-flight `List`
  still settles.
- **Stale/duplicate completions & load failures:** Load completions whose
  `request_id` does not match the active `Loading` state are ignored, and
  mutation completions that are neither the active `Working` request nor in
  `pending_mutations` (same `request_id` and `operation`) are ignored. A failed
  load preserves the last confirmed `items`. All settled lists pass through
  `normalize_saved_messages`, which drops entries with an invalid room/event
  ID, deduplicates by `(room_id, event_id)` keeping the highest `ts`, and
  sorts newest save first with deterministic `(room_id, event_id)`
  tie-breaking.
- **Lenient payload parsing:** `koushi_sdk::get_saved_messages` parses
  `items` entry by entry. An entry that is not an object, lacks a string
  `room_id`/`event_id`, or lacks an unsigned integer `ts` is dropped instead of
  failing the read, so one bad entry written by another client cannot fail
  every `List` / `Save` / `Unsave` or skip session hydration. Content that is
  not an object, or whose `items` is missing or not an array, reads as empty.
  Unknown fields are ignored on read and never written back.

## Image Packs And Stickers (#52)

Custom emoji and sticker image packs follow MSC2545 (`im.ponies.user_emotes`
in private global `account_data` for the account-level pack, and `m.image_pack`
room state events keyed by `state_key` for per-room packs, with read-only
fallback to legacy `im.ponies.room_emotes` room state events). Packs, images,
shortcodes, thumbnails, and resolution precedence are Rust-owned in
`AppState.image_packs` (`ImagePacksState`).

### Load lifecycle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loaded: ImagePacksHydrated [Ready]
    Idle --> Loaded: ImagePackMutationSucceeded or ImagePackMutationFailed(Some(reconciled))
    Idle --> Loading: ImagePacksLoadRequested(request_id) [Ready]
    Loaded --> Loaded: ImagePacksHydrated [Ready]
    Loaded --> Loaded: ImagePackMutationSucceeded or ImagePackMutationFailed(Some(reconciled))
    Loaded --> Loading: ImagePacksLoadRequested(request_id) [Ready]
    Failed --> Loaded: ImagePacksHydrated [Ready]
    Failed --> Loaded: ImagePackMutationSucceeded or ImagePackMutationFailed(Some(reconciled))
    Failed --> Loading: ImagePacksLoadRequested(request_id) [Ready]
    Loading --> Loading: ImagePacksLoadRequested(newer_request_id) [Ready]
    Loading --> Loading: ImagePacksHydrated ignored while Loading
    Loading --> Loading: ImagePackMutationSucceeded or ImagePackMutationFailed(Some(reconciled)) preserves Loading
    Loading --> Loading: stale ImagePacksLoaded or ImagePacksLoadFailed ignored
    Loading --> Loaded: ImagePacksLoaded(matching request_id) [Ready]
    Loading --> Failed: ImagePacksLoadFailed(matching request_id) [preserves last packs]
    Idle --> Idle: LogoutRequested / clear_session_views
    Loading --> Idle: LogoutRequested / clear_session_views
    Loaded --> Idle: LogoutRequested / clear_session_views
    Failed --> Idle: LogoutRequested / clear_session_views
```

### Pack mutation lifecycle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Working: ImagePackMutationRequested [Ready]
    Succeeded --> Working: ImagePackMutationRequested [Ready]
    Failed --> Working: ImagePackMutationRequested [Ready]
    Working --> Working: newer ImagePackMutationRequested [Ready]
    Working --> Working: stale, duplicate, or wrong-operation Succeeded/Failed ignored (not pending)
    Working --> Working: superseded pending Succeeded/Failed reconciles scope, operation unchanged
    Failed --> Failed: superseded pending Succeeded/Failed reconciles scope, operation unchanged
    Working --> Succeeded: ImagePackMutationSucceeded(matching request_id + operation) [Ready]
    Working --> Failed: ImagePackMutationFailed(matching request_id + operation) [optional server reconcile]
    Idle --> Idle: LogoutRequested / clear_session_views
    Working --> Idle: LogoutRequested / clear_session_views
    Succeeded --> Idle: LogoutRequested / clear_session_views
    Failed --> Idle: LogoutRequested / clear_session_views
```

- **Session guard:** `ImagePacksHydrated`, `ImagePacksLoadRequested`,
  `ImagePacksLoaded`, `ImagePackRoomUpdated`, `ImagePackMutationRequested`,
  `ImagePackMutationSucceeded`, `ImagePackThumbnailRequested`, and
  `ImagePackThumbnailUpdated` require a `Ready` session.
  `AccountCommand::ImagePacks` is gated on a `Ready` session in
  `command_policy` and `TimelineCommand::SendSticker` requires both a `Ready`
  session and send admission (`requires_send_admission`). Logout and
  `clear_session_views` reset `AppState.image_packs` to
  `ImagePacksState::default()` and emit `UiEvent::ImagePacksChanged` if
  non-default.
- **Thumbnail metadata (#2605):** `ImagePackThumbnailRequested` is ignored
  only while the same MXC is `Loading`; a `Ready` or `Failed` entry no longer
  blocks a new request, so a `Ready` record whose bytes were evicted
  recovers. Idle metadata (`Ready` / `Failed` / `NotRequested`) is bounded at
  `MAX_IMAGE_PACK_THUMBNAIL_METADATA_ENTRIES` (256, matching the image-pack
  byte cache entry cap) and live `Loading` requests separately by the same
  cap; each class evicts its least recently requested or updated entry first
  (`ImagePacksState.thumbnail_recency`, bookkeeping that is never serialized
  and never part of state equality), so a just-`Ready` visible thumbnail is
  never the victim. A displayed emoji whose entry was evicted requests it
  again once.
- **Validation & canonicalization:** Shortcodes are normalized by trimming and
  stripping one optional leading/trailing `:` and must match `1..=64` ASCII
  `[A-Za-z0-9_+-]` characters. Image URLs must be valid `mxc://server/media_id`
  URIs. Room pack scopes require a valid room ID (`!` prefix, no whitespace or
  control characters). Pack image maps are stored in deterministic `BTreeMap`
  order by canonical shortcode; room packs per room are sorted by `state_key`
  ascending.
- **No optimistic mutation & superseded completions:** Pack mutations
  (`CreatePack`, `DeletePack`, `AddImage`, `RemoveImage`, `SetShortcode`,
  `ImportPack`, `ExportPack`) do not mutate `account_pack` or `room_packs` on
  request; they enter `Working`, record `(request_id, operation)` in
  `pending_mutations`, and reconcile only from the authoritative server read or
  write returned by `AccountActor`. Superseded pending completions still
  reconcile their scope without overwriting the newer `operation`, and drop
  older pending entries for the same scope so late snapshots cannot regress
  state.
- **Lenient parsing:** Reading `im.ponies.user_emotes` or `m.image_pack`
  parses `images` entry by entry, dropping malformed image entries (invalid
  shortcode, missing/invalid `mxc://` URL, or non-object value) rather than
  failing the whole read. An empty `{}` room state event represents a deleted
  pack and is omitted from `room_packs`.
- **Shortcode resolution precedence (MSC2545):** Resolving `:shortcode:` for
  composer `formatted_body` (`<img data-mx-emoticon="" src="mxc://..."
  alt=":shortcode:" title=":shortcode:" height="32">`) and for `m.reaction`
  keys (resolving `:shortcode:` to the pack image's `mxc://...` URI) checks,
  in order: (1) the active room's `m.image_pack` packs sorted by `state_key`
  ascending, (2) the account-level `im.ponies.user_emotes` pack, and (3) other
  loaded room packs sorted by `(room_id, state_key)` ascending. Only images
  whose effective usage includes `emoticon` (image `usage`, falling back to
  pack `usage`, falling back to `["emoticon"]`) resolve as custom emoji;
  `:shortcode:` inside HTML tags, attributes, `<code>`, or `<pre>` is never
  rewritten. Only images whose effective usage includes `sticker` are offered
  in the sticker picker.
- **Stickers (`m.sticker`):** `TimelineCommand::SendSticker` validates the
  `mxc://` URL and non-empty body and sends a Matrix `m.sticker` event via
  `Room::send`. Incoming and sent `m.sticker` timeline events project into
  `TimelineItem` with `media: Some(TimelineMedia { kind: TimelineMediaKind::Sticker, ... })`
  and `body: Some(sticker.body)`.
- **Private-data-free boundary:** `ImagePacksState`, `ImagePack`,
  `ImagePackImage`, `ImagePacksRequest`, `AccountEvent::ImagePackExported`, and
  `TimelineCommand::SendSticker` redact `room_id`, `state_key`, `mxc://` URLs,
  display names, attributions, shortcodes, bodies, raw JSON, and image bytes in
  `Debug`, diagnostics, and QA tokens.

## Polls (MSC3381, #50)

MSC3381 polls (`org.matrix.msc3381.poll.start`, `org.matrix.msc3381.poll.response`,
`org.matrix.msc3381.poll.end`, matching Element Web and Element X) are Rust-owned
timeline item state (`TimelineItem.poll: Option<TimelinePoll>`). React renders
the projected `TimelinePoll` DTO and dispatches typed `TimelineCommand`s; it
never aggregates votes, accumulates a selection, computes winners, or decides
creator permissions.

### Poll Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Open: org.matrix.msc3381.poll.start [1..=20 options]
    Open --> Open: org.matrix.msc3381.poll.response [last-vote-wins per voter, dedupe]
    Open --> Open: CastVote [valid option_ids <= max_selections -> PollVoteCast]
    Open --> Open: CastVote [invalid input/target -> InvalidPollInput | InvalidPollTarget]
    Open --> Open: EndPoll [non-creator -> Forbidden]
    Open --> Ended: EndPoll [creator -> PollEnded] / org.matrix.msc3381.poll.end
    Ended --> Ended: CastVote [rejected -> PollAlreadyEnded]
    Ended --> Ended: EndPoll [rejected -> PollAlreadyEnded]
    Ended --> Ended: late org.matrix.msc3381.poll.response [ts > ended_at_ms ignored]
```

- **Send admission:** `TimelineCommand::StartPoll`, `CastVote`,
  `TogglePollOption`, and `EndPoll`
  require `requires_send_admission` in `command_policy`, and execute through
  the session-owned `MutationLane` serialized per target poll (or `"poll:start"`
  for creation) with generation fencing and bounded deadlines.
- **Start validation:** `validate_poll_start` requires a non-empty trimmed
  question, between `POLL_MIN_OPTIONS` (2) and `POLL_MAX_OPTIONS` (20) non-empty
  trimmed options, and `max_selections` in `1..=options.len()`. Invalid input
  settles immediately with `TimelineFailureKind::InvalidPollInput` without
  network traffic.
- **Aggregation & projection:** `PollAggregate` and `project_poll_from_votes`
  enforce last-vote-wins per voter, deduplicate repeated responses and repeated
  option IDs, ignore unknown option IDs and responses after `ended_at_ms`, and
  compute `own_vote_option_ids`, `is_winner` (only when `is_ended`), `can_vote`,
  and creator-only `can_end`.
- **Disclosed vs undisclosed privacy:** `Disclosed` polls expose live per-option
  `vote_count` and `total_votes` (`results_visible = true`). `Undisclosed` polls
  hide `vote_count` and `total_votes` (`None`, `results_visible = false`) while
  open while retaining `own_vote_option_ids` / `voted_by_me`, and reveal counts
  only once `is_ended = true`. Neither `TimelinePoll` nor `PollOptionProjection`
  carries per-voter user IDs, and `Debug` implementations redact question text,
  option text, option IDs, and event IDs.
- **Rust-owned multi-select selection (#2519):** `PollBubble` keeps no
  selection state; a click dispatches the clicked option only
  (`cast_poll_vote { optionId }` → `TimelineCommand::TogglePollOption`). The
  mutation lane keeps a per-timeline pending selection keyed by poll event id,
  re-bases it on each fresh projection with
  `TimelinePoll::carry_pending_selection_from` (a changed confirmed
  `own_vote_option_ids` drops it), and derives the `CastVote` payload with
  `TimelinePoll::reduce_selection(PollSelectionEvent::Toggle)`: single-select
  sends the clicked option; multi-select toggles it in the pending (or
  confirmed) selection, ignores a pick beyond `max_selections`, and sends
  nothing for an empty selection, an unknown option, or an ended/non-votable
  poll. A failed or rejected vote applies `PollSelectionEvent::VoteFailed`, so
  the next click starts from the confirmed own vote, never from the
  unconfirmed one. `validate_poll_vote` still validates the derived payload.
  `TimelineCommand::CastVote` with an explicit option list remains for headless
  callers. This supersedes the renderer-side accumulation recorded in
  `docs/worklogs/2026-12-14-issue2483-2484-polls-gif.md` (#2483).
- **Poll creator:** `PollCreatorDialog` offers `max_selections` from `1` through
  the number of filled options (clamped when options change) and submits it in
  `StartPoll`; `validate_poll_start` remains authoritative.

## GIF Playback And Opt-In GIF Picker (#2202)

Animated `image/gif` playback is local work; the GIF picker and remote GIF
rendering are strictly **opt-in** (off by default, configured in App Settings).
Rust owns settings (`SettingsValues.gif_picker`), API key storage in the OS
credential store (`koushi-desktop:gif-provider-api-key:v1:<provider>`), the
provider client behind a provider trait (`GifProvider`), remote GIF fetches,
and timeline remote-GIF projection (`TimelineItem.remote_gifs`). React renders
Rust DTOs and dispatches typed `AppCommand`s; it never holds the API key and
never performs remote network fetches.

### GIF Picker Key & Query Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Saving: GifPickerApiKeyMutationRequested(Save)
    Idle --> Clearing: GifPickerApiKeyMutationRequested(Clear)
    Failed --> Saving: GifPickerApiKeyMutationRequested(Save)
    Failed --> Clearing: GifPickerApiKeyMutationRequested(Clear)
    Saving --> Idle: GifPickerApiKeyStatusUpdated(matching request_id, configured=true)
    Clearing --> Idle: GifPickerApiKeyStatusUpdated(matching request_id, configured=false)
    Saving --> Failed: GifPickerApiKeyMutationFailed(matching request_id, kind)
    Clearing --> Failed: GifPickerApiKeyMutationFailed(matching request_id, kind)
    Saving --> Saving: stale request_id ignored
    Clearing --> Clearing: stale request_id ignored
```

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Loading: GifPickerQueryRequested(request_id, offset=0) [gif_picker.enabled]
    Ready --> Loading: GifPickerQueryRequested(request_id, offset=0) [gif_picker.enabled]
    Failed --> Loading: GifPickerQueryRequested(request_id, offset=0) [gif_picker.enabled]
    Loading --> Loading: newer GifPickerQueryRequested(request_id, offset=0) [gif_picker.enabled]
    Ready --> LoadingMore: GifPickerQueryRequested(request_id, offset=next_offset) [query_kind matches, has_more]
    LoadingMore --> LoadingMore: newer GifPickerQueryRequested(request_id, offset=next_offset)
    LoadingMore --> Loading: fresh GifPickerQueryRequested(request_id, offset=0)
    Loading --> Ready: GifPickerQuerySucceeded(matching request_id, fresh page)
    Loading --> Failed: GifPickerQueryFailed(matching request_id, failure_kind)
    LoadingMore --> Ready: GifPickerQuerySucceeded(matching request_id, next page)
    LoadingMore --> Ready: GifPickerQueryFailed(matching request_id, failure_kind) [keep current page]
    Loading --> Loading: stale request_id ignored
    LoadingMore --> LoadingMore: stale request_id ignored
    Loading --> Idle: gif_picker.enabled set to false / Reset
    LoadingMore --> Idle: gif_picker.enabled set to false / Reset
    Ready --> Idle: gif_picker.enabled set to false / Reset
    Failed --> Idle: gif_picker.enabled set to false / Reset
```

- **Pagination and request fence:** `GifPickerQueryRequested` carries `offset`.
  `offset = 0` is a fresh query that discards previous results and enters
  `Loading`. A continuation is accepted only from `Ready` (or a newer
  continuation already in `LoadingMore`) whose `query_kind` matches,
  `has_more` is true, and `offset` equals `next_offset`; it enters
  `LoadingMore` with the current results preserved, appends the next page on
  success, and restores the current page with the same `next_offset` on
  failure so the user can retry. A request id fences stale completions for both
  `Loading` and `LoadingMore`. Mismatched query kind, offset, or a continuation
  without `has_more` is ignored without changing state, and the runtime does not
  issue the provider request. `GifPicker` sends Load more only with the query
  that produced the displayed ready page and not while a changed query is
  waiting for its debounce or fresh request, so editing the search input cannot
  pair the new text with the old page offset.

- **Opt-in default-off guard:** `SettingsValues.gif_picker.enabled` defaults to
  `false`. While `false`, `GifPickerQueryRequested` and
  `GifRemoteMediaRequested` fail immediately with
  `GifPickerFailureKind::Disabled` without network activity,
  `TimelineItem.remote_gifs` is always empty, and disabling `gif_picker.enabled`
  resets `search` to `Idle` and clears `media_cache`.
- **Remote media metadata (#2605):** `GifRemoteMediaRequested` is ignored
  only while the URL is `Pending`; a `Ready` or `Failed` entry no longer
  blocks a new request (a stale `Ready` whose bytes were evicted refills).
  Idle `Ready` / `Failed` metadata is bounded at
  `MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES` (128) and live `Pending` requests
  separately by the same cap; each class evicts its least recently requested
  or updated URL first (`GifPickerState.media_cache_recency`, never
  serialized and never part of state equality).
- **Provider trait & secret boundary:** `GifProvider` abstracts search,
  trending, `rating` filtering (`g`, `pg`, `pg-13`, `r`), and media domain
  allowlisting so a second provider can be added without changing React UI.
  Currently only Giphy (`GifProviderKind::Giphy`) is implemented. The user's
  API key is stored only in the OS credential store (or gated test/QA file
  store), zeroized on drop (`GifProviderApiKey` / `AuthSecret`), never written
  to `settings.json`, logs, diagnostics, `AppState`, or snapshots; `AppState`
  exposes only `api_key_configured: bool`.
- **No upload & provider-domain allowlist:** Picking a GIF previews it animated
  in the composer before sending and sends a standard `m.room.message`
  (`msgtype: "m.text"`) carrying the provider's HTTPS URL with no homeserver
  media upload (so non-Koushi Matrix clients degrade gracefully to a link).
  Koushi projects `TimelineItem.remote_gifs` and fetches remote GIF bytes ONLY
  when `gif_picker.enabled` is `true` AND the URL host is in the active
  provider's allowed media domains (`media.giphy.com`, `media[0-9]+.giphy.com`,
  `i.giphy.com`; or the compile-time test/QA loopback override). Arbitrary URLs
  from message content are never fetched or rendered inline.
- **Playback, reduced-motion, and bounds:** Local `m.image` / `m.sticker`
  `image/gif` uploads keep exact verbatim multi-frame bytes (`Original + Keep`)
  with probed dimensions. `koushi-media` extracts a valid single-frame static
  GIF for `prefers-reduced-motion: reduce`, offscreen/hidden pause, and
  oversize fallback. Memory and scroll cost are explicitly bounded: remote GIF
  cache max 128 entries / 8 MiB per entry / 24 MiB total; inline auto-animation
  capped at 10 MiB and 2048×2048 px; offscreen or hidden-tab GIFs pause to
  their static first frame.
- **Private-data-free boundary:** `GifPickerState`, `GifSearchResult`,
  `TimelineRemoteGif`, `AppCommand::SetGifProviderApiKey`,
  `AppCommand::QueryGifPicker`, and `AppCommand::FetchRemoteGifMedia` redact
  API keys, search queries, titles, and URLs in `Debug`, diagnostics, and QA
  tokens.
