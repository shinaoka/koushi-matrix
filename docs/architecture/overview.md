# Matrix Desktop Architecture Overview

Status: normative. This is the long-term blueprint for the whole application.
Dated specs and plans are implementation guides toward this document and must
not contradict it; once their work lands they are deleted and git history keeps
them. Amend this document first when a design change is needed, then update or
supersede the affected specs.

Last amended: 2027-01-02.

The evidence-based classification of remaining frontend-owned resources and
semantic migration candidates is maintained in
[frontend-ownership-inventory.md](frontend-ownership-inventory.md). It is an
inventory, not authority over the normative layer rules in this document.

## Product Scope

A Windows/macOS desktop Matrix client following Element X's Rust SDK direction
with an Element Desktop/Web-like three-pane desktop UX:

- Shell: Tauri v2. Frontend: React + TypeScript. Backend: Rust on
  `matrix-sdk` / `matrix-sdk-ui`.
- First version: E2EE text chat, Spaces, room timelines, threads, desktop
  interaction, encrypted ngram full-text search (CJK-capable).
- Out of scope for MVP: voice/video calls, screen sharing, bots, widgets,
  app integrations.
- DMs are account-level conversations (Element X Android-style two-member
  classification). They are shown in full only in Home (no active Space); when a
  Space is active, the DM section shows DMs where at least one counterpart is a
  member of that Space's room (any counterpart for group DMs). A DM matching no
  Space appears only in Home. DMs are never assigned to Spaces via
  `m.space.child`/`m.space.parent`; the association is by counterpart space-room
  membership, computed Rust-side as `RoomSummary.dm_space_ids`. Direct Space
  membership completeness is explicit Rust-owned projection input. A partial
  observation may add known-positive associations but must preserve prior
  positives; only a complete direct-member observation may remove one.
- Threads are not nested. Thread-pane events offer Reply but never Reply in
  thread or a nested thread; Reply in thread stays a room-timeline action.
  Without a reply target the thread composer sends an ordinary thread message
  (`m.thread` to the root with `is_falling_back: true` and no added mention),
  matching Element X and Element Web. Choosing Reply on a thread-pane event puts
  the thread composer into Rust-owned reply mode for that event; sending in that
  mode produces a Matrix "reply within thread" (spec v1.4): `rel_type: m.thread`
  to the root, `m.in_reply_to` set to the chosen event, and
  `is_falling_back: false` (Ruma `Thread::reply`, SDK
  `ReplyWithinThread::Yes`). Thread-pane attachments stay ordinary thread
  messages (`ReplyWithinThread::No`). Reply mode belongs to the open thread's
  composer only: switching or closing the thread, or restoring its composer from
  the stored draft, clears it. Rich replies authored by other clients render
  their quoted context inside a thread unchanged.
- Opening a thread carries a Rust-owned creation intent. A root with a positive
  projected reply count and every Threads-list entry is an existing thread; a
  room-timeline root with no known replies is a new-thread draft. Draft panes
  subscribe for live activity and expose the composer immediately, but they are
  ineligible for automatic backward history until an accepted local thread send
  or matching event-backed thread activity promotes them. React renders this
  state and must not infer thread existence from an empty viewport.
- A browser-hosted build is no longer a planned target. The retired browser
  requirement and the retained native/headless boundaries are documented in
  Platform Portability.

## Layers

```text
React UI (apps/desktop)                     presentation only
        |  typed client calls / snapshots / events
Tauri adapter (apps/desktop/src-tauri)      transport + platform delivery
        |  constructs/serializes public DTOs
koushi-protocol                     neutral command/event/state-update DTOs
        |  typed runtime boundary
koushi-core                         the ONLY production runtime owner
        |  actors own SDK handles, tasks, policy, projection
koushi-core-projection             pure projection rules, re-exported by Core
koushi-sdk                         thin matrix-rust-sdk adapter
koushi-store                       credential + encrypted-file persistence
koushi-state                        pure reducer + snapshot DTOs
koushi-search / koushi-media / koushi-key   pure algorithm/key leaves
        |
matrix-rust-sdk (vendored)                  sync, timeline, send queue, crypto

The native client (spikes/gpui-client, a separate Cargo workspace) replaces the
top two layers with its own three crates over the same koushi-protocol / koushi-core:
koushi-gpui-client (app)                    GPUI rendering and interaction
koushi-gpui-bridge (bridge)                 async runtime + typed transport
koushi-gpui-timeline (timeline)             pure timeline and message-text rules

koushi-qa (non-default) consumes koushi-protocol + Core test hooks for the
headless and real-homeserver QA binaries; it is not in the production stack.
koushi-core-testkit is likewise non-default and test-only: it owns shared Core
integration fixtures/targets and never participates in the product runtime.
```

Crate responsibilities:

- `koushi-state` — pure. `AppState`, `AppAction`, `reduce()`,
  serializable snapshot DTOs. No SDK handles, no Tauri, no async.
  E2EE trust, verification, cross-signing, key-backup, and identity-reset UI
  state is modeled here as guarded, request-correlated state. GUI code renders
  that state; it does not own trust decisions. Personal local user aliases are
  also Rust-owned profile state: `ProfileState.local_aliases` stores the
  account-data-backed map, reducer actions own set/clear/list lifecycle, and
  display-name resolution follows the surface-specific Rust policy before
  React sees labels. Normal people-facing labels remain optional and do not
  promote an MXID when no friendly label exists. `ProfileState.users` is an
  account-scoped cache, not room-membership evidence.
  `AppState.mention_candidates` is the room/surface-keyed autocomplete
  projection of joined and invited members. Rust owns membership eligibility, query
  normalization, Unicode/CJK matching, deterministic ranking, completeness,
  `@room` permission, and stale-result fencing; React owns only popup
  visibility/focus and typed mention intent. Timeline relabeling after profile
  or alias changes
  is also a Rust-owned `CoreEvent::Timeline` patch stream; React may match rows
  by raw identity fields and apply Rust-provided labels, but it must not
  recompute alias precedence. React may render the DTO and dispatch typed alias
  commands only; it must not maintain a separate alias cache or write aliases to
  Matrix profile/events. Profile mutations retain display-label identities in
  their existing Rust change notification. Routine label publication resolves
  only those identities; status/image-only notifications do not trigger all-user
  relabeling. Alias removal retains its target identity after deletion. An
  explicit alias-store replacement accounts for both old and new keys. Initial
  event projection and session/timeline reset remain their existing owners.
- `SettingsState` is serializable Rust product state owned by
  `koushi-state` and persisted by `koushi-core` through a
  non-secret settings store. React may apply settings to presentation, but it
  must not be the source of truth for locale, theme, font/emoji choice, or
  composer send shortcut semantics. Locale/display profile resolution is also
  Rust-owned; GUI code consumes the resolved profile and catalog selector
  defined in `docs/architecture/i18n.md` rather than parsing raw language tags.
  Font/emoji display profile resolution is likewise Rust-owned:
  `koushi-state` resolves `TypographyDisplayProfile` from
  `SettingsValues.typography` and the platform profile, and the frontend may
  only apply the resulting font, emoji, and asset-status tokens to root
  attributes/CSS. Inter and Twemoji COLR are bundled-preferred choices with
  system fallbacks; React must not choose fallback semantics per component.
  Display preferences such as code-block line wrapping and desktop density live
  under `SettingsValues`; sidebar category, section collapse and room-list sort
  are likewise Rust-owned settings, and recent emoji is a bounded canonical MRU
  projected from `SettingsValues.composer`. React may map these snapshot values
  to presentation CSS/visibility and dispatch typed updates, but it must not keep
  an independent display, sidebar or recent-emoji product store.
  Home subsection/DM memory and per-Space local name/icon presentation contain
  Matrix identifiers or free-form account data, so they live in the existing
  per-account encrypted navigation store rather than the non-secret settings
  JSON. Rust projects the final Space label/icon and complete sidebar section
  membership/order; React never joins, classifies or sorts those product facts.
  Space rail order is not a local preference: it is each Space's
  `m.space_order` room account data (MSC3230), shared with Element and the
  user's other devices, and a drag-reorder writes that account data. Rust
  plans the writes and owns the sort and the in-flight echo; see
  [Space rail order](state-machine.md#space-rail-order).
  Composer key handling uses the pure Rust-owned resolver in
  `koushi-state`; GUI code supplies typed key facts and
  renders/dispatches the resolved action. Because the resolver may cross an
  async transport boundary, GUI code captures key facts and editor selection
  synchronously, prevents default only for resolver-owned keys, and applies
  newline/send/cancel only from the returned action. Resolver failures are
  no-ops; React must not fall back to local send semantics. Composition key
  events keep the native browser default so IME candidate commits are not
  blocked by the async resolver boundary; Rust still owns the returned product
  action (`CommitImeCandidate`). Composer send payload semantics are also owned
  by Rust/core: the versioned `ComposerDocument` carries text and identity-bearing
  atomic mention nodes, from which Core derives readable plain text, safe
  `matrix.to` mention anchors, and Matrix `m.mentions`; markdown/html and `/me`
  emote conversion are built before SDK send, and
  recognized-but-unavailable slash commands (/join, /invite) fail locally with
  structured private-data-free failure kinds surfaced near the composer; unknown
  leading-slash text is ordinary content and sends literally (#450). React does
  not construct `m.mentions`, formatted bodies, or slash-command dispatch.
  The same native-composition boundary applies to every desktop text-entry
  surface, including upload captions, search, room/profile/settings fields,
  authentication, recovery, and dialogs. These surfaces share one React
  primitive layer: the DOM owns composition and unacknowledged drafts, logical
  keys define explicit resets, candidate-confirmation Enter fences associated
  form submission, and per-field latest-wins queues serialize writes, coalesce
  superseded pending work, and reject stale async snapshots.
  Password and recovery strings remain uncontrolled DOM values and do not enter
  React state. A repository AST gate prevents feature components from bypassing
  this layer with raw composable controls or forms.
  Room-address previews are stateless Rust projections of the raw unsent alias
  draft, the create session's Rust-held random default address, and the current
  Ready account's Matrix server name. Core returns the default or manually
  entered local part, a validated full alias, and a typed validation error;
  availability remains server-owned. Renderer-local draft
  identity fences late preview responses, without deriving aliases or Matrix
  server names in React. The existing create-room command revalidates the alias
  before network submission. A server `M_ROOM_IN_USE` response becomes the closed
  `RoomFailureKind::AliasInUse` failure, never a network error or raw server text;
  the dialog preserves the unsent draft and renders localized corrective feedback.
  Sharing URLs likewise come from the SDK room
  permalink API and never change room access policy.
  Room management is likewise Rust-owned: room settings snapshots, room-scoped
  member summaries, permission facts, setting changes, power-level role edits,
  and kick/ban/unban moderation operations live in
  `AppState.room_management` and `RoomCommand` / `RoomEvent`. React renders
  `settings.permissions`, `settings.avatar_url`, and `settings.members`
  including Rust-projected member display labels, role facts, and power facts,
  and dispatches typed commands only; it must not decide whether a user can edit
  settings, edit roles, or moderate members locally.
  Room member summaries retain SDK membership separately from power-level roles:
  People and profile views label joined and invited members explicitly. Missing
  membership in older snapshots is unknown, never inferred as joined from a
  `User` role. Mention eligibility includes joined and invited members (#1511).
  Element Web marks invite tiles and Element X iOS separates invited/joined members; desktop uses explicit
  status labels in its existing list and profile layout.
  Room list/title labels are also Rust projections: `RoomSummary.display_label`
  is the normal display value for room headers, sidebar entries, forward/search
  metadata, space child rows, and native attention labels. `display_name` stays
  the upstream/original room name, and one-to-one DM identity is supplied by
  `dm_user_ids` rather than inferred from text in React.
  Core Batch A0 ownership also lives in this crate: local encryption /
  credential-store health, native attention candidates and capabilities,
  Japanese/CJK display/search policy, and backup restore scope are
  serializable Rust state or DTO contracts. React renders those contracts and
  dispatches typed commands; it does not decide credential health, notification
  eligibility, CJK collation/normalization, IME send-vs-commit behavior, or
  whether key-backup restore is complete.
- `koushi-protocol` — transport-neutral public Rust commands, events,
  identities, failures, command-admission/versioned-snapshot and state-delta
  DTOs. It depends only on pure app-owned crates and serde support: no Matrix
  SDK, Tauri, async runtime, filesystem/platform, or OS dependency. Data-shape
  helpers and redacted `Debug` live here; actor routing/admission policy,
  AppState-dependent projection, state-delta construction and SDK behavior do
  not. Secret-bearing command aggregates are typed Rust inputs constructed by
  validated adapters rather than wholesale serde payloads.
- `koushi-sdk` — low-level SDK adapter (login, restore, recovery,
  sync, room, timeline, search primitives). It may include feature-gated,
  direct-adapter smoke binaries and private-data-free smoke reports for
  adapter integration. No app state, actor lifecycle, or authoritative app QA
  orchestration; those remain in `koushi-core` and `koushi-state`.
  Password and OIDC/MAS sessions both stay SDK-owned here: OAuth dynamic client
  registration, PKCE authorization-code construction, callback completion,
  refresh-token handling, token revocation on logout, and tagged session
  persistence are exposed to `koushi-core` only as app-owned DTOs and
  persistable secret blobs. Authorization URLs may be returned for the WebView
  browser handoff, but access tokens, refresh tokens, PKCE verifiers, raw OAuth
  errors, and provider callback details never enter reducer state or normal
  diagnostics.
  The delegated start selection is the user's bounded method (OAuth or legacy
  SSO). OAuth falls back to legacy SSO only for the classified
  unsupported-method condition; every other start failure crosses the boundary
  as a bounded `AuthFailureDetail` (method, stage, transport, HTTP status,
  allowlisted Matrix error kind, optional server retry hint in whole seconds,
  retryable), so Core and the UI never classify
  by error text (#1267, #1268).
  E2EE key-backup restore wrappers consume recovery secrets internally and
  return private-data-free restore summaries whose scope is explicitly
  `JoinedRooms`; they do not expose SDK backup keys, room keys, or raw backup
  versions across the command/event boundary. The MVP restore scope is
  recovery secret import plus currently joined-room key hydration through
  public SDK APIs. Product state, QA evidence, and UI copy must not claim
  exhaustive backup-wide restore until a public SDK API or reviewed vendored
  patch proves that broader scope.
- `koushi-core` — actor lifecycle, command routing/admission policy, event
  emission/projection, SDK session handles, background tasks and AppState
  projection. It consumes `koushi-protocol` DTOs and contains no QA binary
  source tree. Its `StoreActor` remains the sole account/path/key/migration
  policy owner while delegating credential and encrypted-envelope mechanics to
  `koushi-store`. It retains the task/subscription handles it creates and makes
  replacement plus ordered shutdown a cancel-and-await barrier; a detached
  task is never a lifecycle owner. Production Matrix behavior lives here and
  nowhere else. Scheduled
  send uses this layer for MSC4140 capability detection and SDK/Ruma delayed
  event requests, and for the local fallback timer that routes due Local-handle
  items back through the normal outbound send queue; the GUI never owns
  delayed-send timers or Matrix delayed-event API calls.
- `koushi-core-projection` — pure rules that turn Core's state into what
  consumers receive: the state delta, event projection and row visibility. It
  depends only on `koushi-state` and `koushi-protocol`, never on `koushi-core`,
  which re-exports it. See
  [State and event projection](#state-and-event-projection).
- `koushi-store` — native persistence leaf for credential backend selection,
  the encrypted credential-vault file, and the shared encrypted-file envelope.
  It depends on app-owned identity/key/state types and diagnostics but has no
  Matrix SDK, Tauri, async runtime, Core, QA or OS-keyring implementation.
  `StoreActor` remains in Core as the sole policy/lifecycle owner: it selects
  account paths, obtains and derives secrets, owns migrations and generation
  fences, maps coarse failures, and supplies SDK store/search configuration.
  Store roots are owned exclusively only where that is guaranteed (#1134): the
  packaged app's runtime paths call `StoreActor::with_exclusive_store_root()`,
  because the shell refuses a second instance for its identifier and each account
  has its own store directory. That declaration makes the SDK's store locks
  no-ops (`CrossProcessLockConfig::SingleProcess`) instead of paying their 50 ms
  cross-process lease heartbeat, which otherwise wrote to the crypto, state,
  event-cache and media stores for the whole life of an idle session. Every other
  entry point — QA, smoke, tests, `KOUSHI_QA_DATA_DIR` reuse — keeps the SDK's
  cross-process coordination, because those can be pointed at a store root another
  process already owns. The native client follows the same rule (#2692): only an
  official build on its default data folder passes `StoreRoot::Exclusive` to
  `Accounts::start_in`, after it holds both that folder's lock and the Tauri
  client's single-instance mark; `--data-dir`, file credentials, and the macOS
  fallback where another user holds the shared socket stay shared.
- `koushi-key` — platform-neutral credential-store port, key derivation (HKDF
  from the local unlock secret), and zeroizing secret wrappers. The OS keyring
  backend lives in Tauri.
- `koushi-search` — pure candidate verification for the persistent ngram
  index, attachment metadata for the Files view, and the index maintenance
  queue.
- `koushi-media` — pure image decode-limit, resize/format, encoding and byte-kind
  classification helpers. Core owns media/cache lifecycle and state projection;
  adapters own platform delivery.
- `koushi-migration` — detects other Matrix clients on this computer and drives
  Element Desktop's own room-key export into a private staging file, for every
  desktop adapter. Core owns the import and what it means; see
  [element-key-import](element-key-import.md).
- `koushi-diagnostics` — process-wide, bounded diagnostic records and counters
  that the SDK adapter, store, Core and hosts write to. It depends on no other
  Koushi crate and makes no product decision.
- `koushi-notify` — device-local notification delivery sinks. Core decides
  whether, when and with what text to notify; a sink sends that one request and
  reports a typed outcome.
- `koushi-updates` — desktop update policy and lifecycle, shared by both desktop
  clients; see [Desktop Application Updates](#desktop-application-updates).
- `koushi-mcp` / `koushi-mcp-host` — the stdio launcher with its wire types, and
  the in-process socket host over `AccountRuntimeManager`; see
  [External MCP Bridge](#external-mcp-bridge-local-ipc).
- `koushi-core-testkit` — non-default, publish-disabled test package for shared
  Core integration fixtures and targets. It may enable Core `test-hooks`; it is
  not a production dependency, QA runtime, or reason to expose private actors.
- `koushi-qa` — non-default, feature-gated package owning the authoritative
  `headless-core-qa` binary, scenario registry, orchestration and
  private-data-free evidence production. It uses protocol
  DTOs and narrow Core test hooks without owning product semantics.
- `apps/desktop/src-tauri` — transport/platform adapter. Holds a `CoreRuntime`,
  constructs protocol commands, forwards events/snapshots, registers native
  artifact paths and maps opaque thumbnail references to the desktop custom
  URI. No direct SDK wrapper calls.
- `apps/desktop` — view and interaction code only, including viewport state,
  DOM measurement, and scroll anchoring. It may own browser listeners,
  observers, frames, and timers only for mounted presentation lifetime, with
  cleanup in the same effect/controller; product retry and session lifecycle
  remain Rust-owned.
- `spikes/gpui-client/timeline` (`koushi-gpui-timeline`) — pure timeline rules of
  the native client: `TimelineModel` and `ListOp`, re-exported by the bridge, and
  message-body formatting and Matrix link parsing, which the app uses directly.
  It must not depend on the bridge, the app, GPUI, Tokio or Core.
- `spikes/gpui-client/bridge` (`koushi-gpui-bridge`) — headless half of the
  native client. It owns the Tokio runtime, submits typed commands and turns
  Core events into `BridgeMsg` values for a single-threaded UI.
- `spikes/gpui-client/app` (`koushi-gpui-client`) — GPUI windows, rendering and
  platform integration. Its workspace has its own lock file, so GPUI never
  enters the root one; see
  [The native client replaces the Tauri client](#the-native-client-replaces-the-tauri-client-2566).

Rust integration suite layout, test ownership, shared-process constraints and
canonical correctness-gate invocation are defined in [test suites](test-suites.md).

Upstream SDK deltas are consumed exclusively from the checked-out
`vendor/matrix-rust-sdk` submodule. Root workspace Matrix SDK dependencies are
exact paths beneath that checkout, and the parent repository gitlink is the
single revision pin; builds must not substitute a remote git dependency for the
code under review. The submodule tracks the upstreamable fork on
`github.com/shinaoka/matrix-rust-sdk-work`. Local comments document patch
surfaces, and `docs/upstream/matrix-rust-sdk-feedback.md` is the required ledger
for every local SDK behavior or API divergence.

GUI, Tauri, CLI, and QA all use the same `koushi-protocol` command/event
boundary. Today the runtime is in-process in the desktop app and there is no standalone
daemon; the headless Linux daemon (#2109) will host one in-process Core the same
way, see [Agent Path](#agent-path-local-ipc-profiles-wake-feed). The
boundary is frontend-neutral: public Rust integration evidence starts
`CoreRuntime`, attaches independent consumers, submits a connection-scoped
typed command, observes `CoreEvent` plus versioned-snapshot convergence,
recovers a lagged consumer from the latest snapshot, and awaits ordered
shutdown without importing Tauri. Serialized `FrontendDesktopSnapshot` mirrors
remain adapter-only in `apps/desktop/src-tauri`.

Connections used only for commands and latest-wins watch snapshots attach with
`CoreRuntime::attach_without_events`; they never create a broadcast receiver.
Desktop cached command connections and account snapshot watchers use this mode.
Attempting an event receive on such a connection reports a closed stream and
never creates a lazy subscription. Event forwarders and event-based operation
waiters retain eager `attach()` subscriptions, established before submission so
that early terminal events cannot be missed. An idle command or snapshot owner
must not retain historical broadcast payloads.

### Code map: state, sync, timeline and search paths

This map names the code that carries each path. The linked sections hold the
contracts. Paths are relative to `crates/` unless they start with `spikes/` or
`apps/`.

| Path | Code, in order | Contract |
| --- | --- | --- |
| State | `AppActor` (`koushi-core/src/runtime.rs`) applies an `AppAction` with `reduce` (`koushi-state/src/reducer/mod.rs`), publishes the change and executes the returned `AppEffect` values | [Runtime Model](#runtime-model), [state machines](state-machine.md) |
| Sync | `SyncActor` (`koushi-core/src/sync.rs`) owns the one `SyncService`; `RoomActor` (`koushi-core/src/room/actor.rs`) projects that service's live `RoomListService` | [Runtime Model](#runtime-model), [Session And Sync](state-machine.md#session-and-sync) |
| Event cache | `enable_event_cache` (`koushi-sdk/src/client_session.rs`) checks availability at session admission; timelines, gap repair and the crawler read through the SDK cache | [SDK Event Cache Lifecycle](#sdk-event-cache-lifecycle), [Room Timeline Gap Repair](#room-timeline-gap-repair) |
| Timeline | `TimelineManagerActor` (`koushi-core/src/timeline/manager.rs`) owns one `TimelineActor` per `TimelineKey`; `timeline/relay.rs` turns SDK diffs into `TimelineEvent`, using `timeline/item_projection.rs` for each row | [Timeline Viewport And Scrollback](#timeline-viewport-and-scrollback), [Timeline And Thread](state-machine.md#timeline-and-thread) |
| Search query | `SearchActor` (`koushi-core/src/search.rs`) pages the encrypted index with `MatrixLiteralSearchPager` (`koushi-sdk/src/search.rs`), resolves current content from the event cache and confirms it with `verify_candidate` (`koushi-search/src/verify.rs`) | [Search](state-machine.md#search), [Security Model](#security-model) |
| Search indexing | SDK sync feeds the index for new events; `koushi-core/src/search_crawler.rs` backfills older ones from persisted event chunks and back-paginates only to repair a gap | [Checkpoints, Late Decryption, and Search](#checkpoints-late-decryption-and-search), [Search History Crawler](state-machine.md#search-history-crawler) |

### State and event projection

Three pure rules stand between Core's state and every consumer. They are
synchronous, perform no I/O, and use no SDK, Tokio, GPUI or Tauri type.

- **State delta.** `build_state_delta`
  (`koushi-core-projection/src/state_delta.rs`, re-exported by `koushi-core`)
  compares the last published `AppState` with the current one and returns a
  `StateDelta` holding only the changed slices, or `None`. It also recomputes
  derived slices such as the sidebar. `audit_app_state_delta_slices`
  destructures `AppState` without `..`, so a new field does not compile until
  someone decides how it is published. `AppActor::publish_state_change` owns
  everything around the call: the generation number, the versioned snapshot in
  the watch channel, and the `CoreEvent::StateDelta` broadcast. A change that
  the delta contract excludes refreshes the snapshot without a new generation.
- **Event projection.** `CoreConnection::project_event_for_consumer`
  (`koushi-core/src/runtime/connection.rs`) passes each timeline and room event
  through `koushi-core-projection/src/event_projection.rs` when its consumer
  receives it. This resolves display labels and re-derives row visibility from
  the latest snapshot. `TimelineSenderHints` keeps the sender-name hints that one
  connection has seen, so its lifetime is that of the connection.
- **Row visibility.** `timeline_item_is_hidden`
  (`koushi-core-projection/src/timeline_visibility.rs`) is the only visibility
  rule (#1110). The timeline actor and event projection both call it. The
  content checks it calls live beside it, and Core's timeline modules use the
  same ones.

The hosts consume the result differently. The Tauri adapter
(`apps/desktop/src-tauri/src/core_event_forwarder.rs`) serializes each delta for
React. The native bridge (`pump` in `spikes/gpui-client/bridge/src/lib.rs`) uses
a delta only as a wake-up and sends the latest snapshot at a bounded rate. It
forwards timeline events unchanged; `TimelineModel` in
`spikes/gpui-client/timeline/src/timeline.rs` (`koushi-gpui-timeline`,
re-exported by the bridge) applies them to its rows and returns the `ListOp`
values that the GPUI list has to mirror.

### Projection packages (#2899)

Status: all moves are made. `koushi-core-projection` holds the state delta, event
projection and the visibility rule. `koushi-gpui-timeline` holds `TimelineModel`
and `ListOp`, message-body formatting and link parsing.
[#2899](https://github.com/shinaoka/koushi-matrix/issues/2899) holds the
measurements and acceptance criteria.

These projections are pure, but their tests link into the test binaries of Core,
the bridge and the app. Two small packages hold them instead, which build and
test without Matrix SDK, Tokio, GPUI or Tauri. Behavior, DTOs, public paths and
stored data did not change.

| Package | Workspace | Koushi dependencies | Receives | Stays where it is |
| --- | --- | --- | --- | --- |
| `koushi-core-projection` | root | `koushi-state`, `koushi-protocol` | `state_delta`; `event_projection` together with `timeline_item_is_hidden` and the content checks it calls (`timeline_visibility`) | Core: generations, publication, connection lifetimes, SDK conversion, actors |
| `koushi-gpui-timeline` | `spikes/gpui-client` | `koushi-state`, `koushi-protocol` | `timeline`: `TimelineModel` and `ListOp`; `body`: message-body formatting; `links`: `Link` and `parse` | App: rendering, navigation, command dispatch, formula drawing. Bridge: runtime and transport |

```text
koushi-gpui-client --> koushi-gpui-timeline --> koushi-protocol, koushi-state
        |
        +--> koushi-gpui-bridge --> koushi-core --> koushi-core-projection
                     |                                    |
                     |                                    +--> koushi-protocol, koushi-state
                     +--> koushi-gpui-timeline
```

Rules for the moves:

- Each rule keeps one production implementation. Core re-exports what moves, so
  `koushi_core::state_delta` and `koushi_core::build_state_delta` stay valid. The
  bridge re-exports `koushi_gpui_bridge::timeline` in the same way.
- Event projection and the visibility rule moved in one step. Event projection
  calls the rule, so moving it alone would have made the new package depend on
  Core; moving both removed the mutual dependency between Core's
  `event_projection` and `timeline` modules.
- The new packages never depend on `koushi-core`. The app calls Core's
  `extract_formatted_link_ranges` through the bridge and passes the ranges to
  `link_formatted_html`. They are UTF-16 offsets into the text of one exact
  string, so the app computes them from the HTML that `typeset`
  (`app/src/row/text.rs`) has after mention pills and formulas are applied.
- Tests move with the code they check. The three tests in
  `koushi-core/src/event_projection/sender_label_patch_tests.rs` need a
  `CoreConnection` and stay in Core. The app keeps the tests that need Core's
  link extraction or formula rendering.
- The dependency checks (`scripts/check-domain-crate-platform-deps.mjs`,
  `scripts/check-leaf-crate-boundaries.mjs`) cover both packages.
  `checkCoreIntegrationNoLegacyModeVocabulary` in
  `scripts/check-rust-test-structure.mjs` reads `state_delta.rs` and
  `event_projection.rs` from the new package.

Order: state delta first, then event projection with the visibility rule, then
the native timeline model, then formatting and link parsing. Each is its own PR.
Each move records the focused test time before and after. Wider actor, search,
State or Protocol restructuring is out of scope.

### Core request outcomes (Phase A, issue #755)

`koushi-core` owns request settlement through the closed, non-serde
`runtime::request_outcome` service. `CoreConnection::wait_for_request_outcome`
uses the connection's event stream as a wake source and its versioned watch
snapshot as authority: it checks the initial snapshot, applies the expectation's
exact request/account/target/submission guards, uses one absolute deadline, and
performs one final snapshot check after timeout, closure, or lag. A waiter may
use a separate attached event connection; a `RequestId` is globally unique on
the shared stream and is never compared with the waiting connection ID.
Submission correlations require both the originating request and
`SubmissionId`. Lag is either recoverable or terminal according to the closed
expectation variant, and `Lagged`, `Disconnected`, `TimedOut`, operation
failure, and typed no-op outcomes remain distinct. `select_room_and_wait` is a
convenience wrapper over this service.

Authentication settles when the authenticated session is admitted, not when it
becomes Ready. Admission of a new password, OIDC, or reauth login installs the
provisional session and immediately emits the non-held `LoginAdmitted` event
for that request; the held `LoggedIn` still waits for trust promotion. The
`Authenticated` expectation accepts either event and settles once the snapshot
reaches a login-transport terminal session, so sign-in IPC returns while the
account waits for verification instead of timing out behind the gate.

Settlement outcomes return the committed published generation and their existing
matched request/result identities, not an embedded AppState. Core convenience
methods that only settle an operation return that generation; callers needing
state inspect it explicitly. Tauri converts the generation into its existing
settlement DTO. This intentionally narrows the Rust result API without changing
wire settlement shapes or the synchronous watch-based predicate ordering above.
It adds no `AppState`, `AppAction`, reducer or reducer transition and does not yet
remove the watch or complete the full scoped-publication migration. Room-local
live-signal metadata changes use the `live_signals_rooms` state-delta slice,
while receipt-only changes use nested `live_signals_receipts_by_room_event`
replacements (main scope) plus its `live_signals_focused_receipts_by_room_event`
and `live_signals_thread_receipts_by_room_event` siblings for the focused and
thread scopes, so moving one receipt does not clone other events in that room
and the scopes are never merged together.
Room additions/removals and typing/fully-read metadata retain the full room
fallback; account-level presence changes use `live_signals_presence_by_user`.
All replacement maps carry explicit removals. The frontend merges these slices
into its read-only snapshot replica without changing the Rust state owner.
Profile own/alias/ignored/update facts and search-crawler room/last-active facts
likewise have independent delta fields, while global and room profile records
use their existing nested replacement maps. Room, Space, and invite list
mutations use `*_by_id` replacement maps when their ordering is unchanged; an
order change deliberately uses the full ordered list so the list contract
remains coherent. Live receipt observations use a Core-owned bounded summary
action carrying at most three reader rows and an exact count; only an explicitly
opened reader window uses the full receipt source. Open Activity stream row
replacements use identity-keyed `activity_recent_rows_by_id` /
`activity_unread_rows_by_id` deltas when stream order and pagination/resolution
metadata are unchanged; insertions, reorders, and metadata/state transitions
retain the complete Activity slice.

### Core-owned staged upload orchestration (Phase B, issue #755)

`koushi_core::media_staging::MediaStagingService` owns the production staged-upload
orchestration API. It validates a non-empty batch, the named
`MAX_MEDIA_STAGING_BATCH_SIZE` and `MAX_MEDIA_STAGING_BATCH_BYTES` limits,
normalizes MIME values, and derives the initial media kind before publishing
`AppCommand::SetUploadStaging` with `StagedUploadPreparation::Preparing`.
Preparation and output encoding run through `crate::executor::spawn_blocking`
without either media lock held. The service captures the account, active
`ComposerTarget`, staged-id set, and selection generation, then revalidates all
of them before merging a detached `MediaPreparationRegistry`; stale or failed
work that has not been merged drops its bytes. Caption and compression metadata
are copied from the current state when a prepared item is replaced.

The service reuses the existing `MediaPreparationService`/registry and
`AppCommand` reducers; it adds no reducer action or transition. Its target
mutation methods use the same Core request-outcome service and exact versioned
snapshot generation. Transition guards acquire the transition owner before the
registry and never hold either guard across an await or preparation work.
The service serializes operations per `ComposerTarget` without holding the
global preparation registry during encoding. It also owns prepared-preview byte
lookup and prepared-send admission/correlation. Tauri handlers only deserialize
inputs, convert opaque composer tokens, call these Core methods, and serialize
the settled published generation or preview bytes; they contain no batch, MIME,
preparation, selection-generation, registry-merge, replacement, or send policy.

The preview byte lookup is deliberately separate from the upload payload
(#1147, #2561). `MediaPreparationRegistry::variant_bytes` and
`selected_upload` stay the exact bytes the send path uploads — preserving the
user's chosen quality, resize, and format, including full-size Original+Keep
sources — while `variant_preview_bytes` always resolves to a cached,
WebView-renderable preview rendition bounded by both
`COMPOSER_PREVIEW_MAX_LONG_EDGE` (800 px) and `COMPOSER_PREVIEW_MAX_BYTES`
(512 KiB), independent of the selected outbound variant. Images that exceed
either bound or require conversion for WebView rendering (such as large photos,
HEIF, or BMP) encode and cache one internal bounded preview rendition per staged
item (never exposed as a selectable upload variant) and point every variant's
`preview_variant_id` to it so subsequent lazy variant selections reuse the
cached rendition without re-encoding. Already-bounded, WebView-renderable
variants (such as small PNG/JPEG/WebP/GIF inputs or small converted HEIF JPEGs)
reuse that cached variant via `preview_variant_id` without duplicating retained
bytes; non-image files leave `preview_variant_id` unset and return no preview
bytes. In the desktop staging dialog, `PreparedUploadPreview` loads the item's
bounded preview once via a stable ready variant anchor (sniffing the preview
bytes' MIME type for the Blob URL) instead of reloading on outbound
quality/format changes, while the output toolbar continues to display the
selected outbound variant's exact filename, byte count, and dimensions.

JPEG outputs composite transparent pixels over white before resampling and
encoding, including native decoded pixels and history-export thumbnails.
Fully transparent RGB values must not affect the result; partially transparent
shadows blend with white, and opaque content retains its colors. Conversion
preserves the image bounds without adding padding or cropping. PNG/WebP
outputs retain alpha, and an unscaled Original+Keep retains the source bytes.
Alpha-preserving resampling filters premultiplied color channels and converts
back to straight alpha afterwards; invisible source RGB must not affect the
visible output on either light or dark backgrounds. Re-encoded ordinary raster
images apply all eight EXIF orientations to pixels before metadata is stripped.
Dimension probes and untouched-original descriptors report the oriented display
dimensions without decoding pixels; native decoders already supply upright
pixels and must not be rotated a second time.
For ordinary PNG/JPEG/WebP sources, re-encoding retains an embedded RGB ICC
profile as rendering metadata while stripping EXIF/XMP and other source
metadata. Untagged inputs keep the existing sRGB interpretation. Conversions
with a non-RGB ICC profile or a profiled CMYK source fail through the existing
original-file fallback, rather than silently dropping the profile or attaching
it to incompatible RGB pixels. Native HEIF pixels already arrive as SDR sRGB.
Animation detection reads container flags/chunks, never arbitrary pixel or
profile bytes that happen to contain an animation marker.

A lazily selected pair whose encode fails settles instead of staying pending
(#1147): `encode_output` returns the typed `MediaPreparationFailureKind`, and
`MediaStagingService` publishes `StagedUploadPreparation::Failed` with
`can_use_original` taken from the retained source. Because a cached re-selection
clears `pending` without advancing the generation, the failure is published only
while the current item still has the captured generation, the same `selected`,
and that pair as `pending`; any other state is `Stale`. The two recovery actions —
retry, and use-original which carries the caption over — work from `Failed`.

### Core-owned composer transport identities (Phase D, issue #755)

`ComposerDraftLeaseRegistry` is the sole authority for renderer generations,
lease ids, exact account/target scopes, and command/persistence permits. The two
opaque identities expose canonical nonzero decimal `u64` wire conversion;
parsing validates shape only and grants no authority. Core rechecks the current
Ready `SessionKeyId` and exact active main/thread `ComposerTarget` before lease
or terminal-permit admission. Tauri stores no identity counter or lookup map and
only parses/formats IPC strings. A fresh process may restart numeric values;
safety comes from beginning that runtime's live generation and passing its
registry/scope checks, not cross-process numeric uniqueness.

This ownership move adds no `AppState`, `AppAction`, or reducer transition.

### Rust-owned secure-backup confirmation admission (Phase E, issue #755)

`SecureBackupSetupIntent` carries `InitialSetup` or `Reenable { confirmed }`
through both the projected reducer action and `SecureBackupSetupRequest`.
`AppActor` runs gate × intent admission before routing to `AccountActor`, so
unconfirmed, stale, forged, duplicate, or gate-incompatible intents produce a
typed private-safe failure and no SDK effect. Only confirmed re-enable at the
explicitly-disabled gate maps to the SDK re-enable path; initial setup never
claims confirmation. The SDK's fresh server/local/trust inspection remains the
authoritative guard and Core never overrides its confirmation-required result.
React renders the accessible catalog-backed dialog, cancel emits no command,
and Tauri only transports the typed intent; native hardcoded policy copy is
absent.

## Platform Portability

The browser-hosted target and its wasm portability requirement were withdrawn
by the maintainer on 2026-10-11 and confirmed retired on 2026-10-29
([#1659](https://github.com/shinaoka/koushi-matrix/issues/1659)). There is no
required browser build, wasm compilation gate, or single-threaded browser
executor support. Existing wasm-specific code is not removed by this policy
change.

The following boundaries remain for native hosts, headless QA, testability,
and clear ownership; they do not require browser compatibility.

1. **The command/event boundary is transport-neutral.** `koushi-protocol`
   owns `CoreCommand`, `CoreEvent`, identities, failures and state-update DTOs;
   they contain no Tauri, OS, filesystem, SDK or async-runtime types. Events,
   identities, failures and snapshots preserve safe serde contracts. Commands
   that carry secrets remain typed Rust inputs: each adapter validates its IPC
   payload and constructs them without requiring the secret-bearing aggregate
   itself to implement serde. Tauri IPC and headless QA consume the same typed
   boundary without coupling product semantics to a renderer or host.
2. **Core logic uses executor abstractions, not tokio directly.** Task spawn,
   timers, and timeouts in `koushi-core` go through the SDK's
   executor layer (`matrix_sdk_common::executor`) or a thin core-owned
   wrapper. No `tokio::spawn`/`tokio::time` calls scattered through actor
   logic; no thread-blocking (`block_on`, blocking locks held across await)
   inside actors. The existing native Tokio-backed executor boundary keeps
   task/timer mechanics separate from actor policy and supports headless
   lifecycle tests; it does not promise a browser executor.
3. **Platform capabilities live behind ports, owned by `StoreActor` and the
   adapters.** OS credential store (`keyring`), filesystem paths, SQLite
   store config, media-save filesystem operations, history export folders,
   and process/OS APIs appear only behind traits with platform backends
   (today: OS keychain + SQLite, the native media-save port, the native
   `HistoryExportFilesystem`, and the optional `NativeStillImageDecoder`).
   `koushi-store` may implement native credential/encrypted-file mechanics
   behind those ports, but `StoreActor` is the only actor allowed
   platform-conditional policy and remains the account/path/key/migration
   owner. These ports isolate native platform mechanics for testing and keep
   the fail-closed local-encryption rule intact on every supported platform.
4. **The shared Rust core is the semantic owner across renderers.** Product
   state, Matrix behavior, operation state, selection, retry/cancellation,
   resource demand, and scheduling that must be reusable belong in the
   toolkit-independent `koushi-state`/`koushi-core`/`koushi-protocol` boundary.
   Tauri/React and future native or mobile hosts adapt typed contracts and may
   retain only transport, layout, focus, IME, and platform capability state.
   The mobile upper layer is intentionally a thin backend-neutral adapter; it
   need not reproduce the full desktop UI in this migration. A renderer must
   not grow a parallel product state machine or toolkit-bound
   core contract. Portable Rust contract/unit tests are the backend-neutrality
   evidence for future mobile consumers; this migration does not require a
   mobile UI/lifecycle implementation. This is a permanent ownership rule, not
   a requirement to ship GPUI or mobile applications in this migration.

### The native client replaces the Tauri client (#2566)

The GPUI client becomes the only desktop client. It ships as a pre-release
until it is good enough to be the ordinary release; Tauri fixes for ordinary
users come from `maintenance/tauri-0.42` meanwhile.

An **official build** (`--features official`) takes the Tauri client's place
rather than migrating from it. It opens the same data folder and the same
credential-store entries, both named `koushi-desktop`, through the same
`StoreActor`, and registers the same browser-return scheme. Accounts, settings
and search indexes are therefore neither copied nor converted, and going back
to the Tauri client stays possible as long as both use the same store formats.
Any other build of the client has names of its own and refuses the official
folder.

The release workflow (`release-native.yml`) builds the systems selected for a
release (`macos` on by default, `linux` and `windows` off by default; separate
off-by-default `windows_feed` controls whether `windows-x86_64` is added to
`latest-beta.json`), and publishes only when every selected system succeeded.
Every release still needs the maintainer's explicit approval before it is
published.

| System | Tauri-client exclusion | Native beta build | Updates |
| --- | --- | --- | --- |
| macOS arm64 | shared socket | signed and notarized app and updater archive when `macos` is on (default) | in-app, from `latest-beta.json` |
| Linux x64 | session-bus name | AppImage, deb, RPM and pacman packages when `linux` is on | notification-only; install a new beta by hand |
| Windows x64 | session mutex and window | official client, assistant executables and signed updater installer when `windows` is on | in-app, from `latest-beta.json` |

The two clients must never run at once: two processes on one crypto store
corrupt encryption sessions. Released Tauri versions know nothing of the native
client, so the native client honors their single-instance mark (a socket on
macOS, a session-bus name on Linux, a mutex and a window on Windows): it leaves
when the mark is held, and holds the mark itself otherwise. When it cannot tell,
it does not start. On macOS the socket is shared by everyone on the computer:
while another person's Koushi holds it, the native client looks for a Tauri
client of the same person instead, and cannot keep out one that starts later.
On Windows a Tauri client that finds the mutex without the window starts anyway,
so the native client makes the window first and keeps both until its process
ends. The mark there belongs to one login session: when it starts, the native
client also looks for a Tauri process of the same user in every session. While
one runs it does not start, and gives the mark up before it says so. A Tauri
client started later in another session is not kept out, nor is one seen there
that runs as administrator. Two native clients are kept apart by a lock in the
data folder. A platform without this exclusion gets no official build.

On Windows a second start asks the window of the first to show itself, with the
message (`WM_COPYDATA`) of the Tauri client. Windows does not say who sent a
message, so to a native client it means "show" whoever sent it: what it carries
is never read. Nor can the client behind a window be known for certain, so the
native client sends nothing but that request. An address that the browser
returned to takes another way, a named pipe that each native client keeps while
it runs. Only this user may open it, and not from another computer. Before
anything is read from it, the client asks the system which process is at the
other end, and hangs up unless that one belongs to the same user and runs the
very program file that the client runs: the paths that the system reports must
be equal, also in upper and lower case. A second start looks at the pipe's owner
in the same way before it says anything. The address then goes to the tab that
waits for it, and is ignored when none does. The check keeps out other programs,
not one of the same user that controls a Koushi process or starts Koushi with an
address of its own, as the browser does; against that stands the `state` of the
sign-in. The connection within this computer through which any second start can
ask a client to show itself or to quit carries no address on Windows, in either
direction, so the pipe is the only way.

A client that is busy still takes the request and the address, and does both
later, in order. One that is closing takes neither. The second start then waits
up to five seconds for it to end and starts by itself, instead of leaving with
an address that nobody has. No tab waits for that address in the new client, so
it is ignored and the sign-in has to be started again.

The Tauri client knows only the message, and its Windows builds are not signed,
so neither side can be told from a program that looks like it. An address does
not pass between the two clients in either direction, nor between native clients
in different folders: the running client is shown, and the sign-in has to be
started again from there.

A second start with an address leaves as if all went well only when the running
client said that it has the address: through the pipe on Windows, by answering
the call on the session bus without an error on Linux. That a window was shown
is not enough. Otherwise the second start says that the address did not arrive
and ends with an error, also when another program has the name of the pipe or
the running client has no pipe. The one exception is the Tauri client on
Windows, which is shown and nothing more. It is known by the window that its
plugin makes, whose style no native client's window has; a client that is not
known to be that one counts as a native one. On Linux the Tauri client answers
the call also when it ignores an address, which it does when a start was given
anything else with it, so each address is brought in a call of its own.

Both clients are updated from the same feeds with the same key, so either can be
followed by the other. The update lifecycle and the channel policy are
`crates/koushi-updates`; its `native` feature reads the feeds, checks the
signatures and exchanges the application bundle without Tauri. An archive is
installed only when its signature is good and names the announced version (macOS
still accepts an older signature that names none, because it also checks the
bundle inside; Windows cannot inspect its installer and requires the version).
The native client installs updates on macOS arm64 and Windows x64, and offers
notification-only updates on Linux, where installing a new beta stays manual.

`latest-beta.json` holds one entry for every system that has a native beta, all
at the same version; a run keeps same-version entries it did not build and
refuses to drop an entry at a new version. A missing system can be added to an
already published same-version pre-release from the same commit without
replacing its assets. Each platform entry carries the asset URL on the tagged
release (the release tag's target is the commit) and its updater signature; the
adjacent `.sha256` asset records the SHA-256. A Windows entry in `latest-beta.json` moves every Windows installation that
includes pre-releases to the native client by itself, so it is gated by the
separate off-by-default `windows_feed` input (requiring `windows=true`) and
always goes in last.

## Runtime Model

`AccountRuntimeManager` is the one desktop runtime entry point in `koushi-core`.
It owns account-tab order and selection, the single unfinished add-account
context, shared `StoreActor` and app-settings handles, app-wide settings,
cross-account background-work budget, and aggregate notification/badge policy. The
summaries of the account tabs, the native badge total, and the handling of a tab
that signs in to an account already open elsewhere are built there too
(`account_runtime_manager::tabs`), so every desktop shell shows the same. Each known
signed-in account has an independent existing single-account `CoreRuntime` and
reducer/actor tree; all remain alive and sync concurrently. Selecting a tab
changes the account-bound command/event/snapshot view, not any account runtime
lifetime. The manager restores saved accounts in parallel without changing the
persisted selection when a restore finishes, and it joins every child runtime
before acknowledging shutdown. Shutdown shares the tab-lifecycle serialization
barrier, including children temporarily owned by removal or restoration. Once
shutdown starts the manager is terminal: add/restore requests cannot create new
children, and repeated shutdown calls retain any incomplete-cleanup result.
One temporary runtime handles the add-account flow until its identity is known; a duplicate MXID is rejected and focuses the
existing tab. The shared credential backend serializes saved-index
read-modify-write transactions from concurrent account actors; manager tab
lifecycle operations are serialized separately. App settings have one owner and
are propagated to each child; account settings load and persist only inside
their owning account's encrypted store. Account-settings reads apply only the
final loaded values (or privacy-safe defaults on failure), never a transient
fallback followed by a successful load. A failed read remains retryable and
cannot authorize an account-settings write. Read-receipt, display, and
link-preview policy updates retain at most three latest-value messages per
session and retry on mailbox capacity; they never block AppActor navigation.

Each account remains an in-process actor system in `koushi-core`:

- `AppActor` — per-account command entry point, routing, ordered event
  broadcast and snapshots. It also owns the account-wide Activity projection
  cache: room timeline actors may report message rows, but Recent/Unread
  ordering, unread membership, low-priority exclusion, and mark-read clearing
  are materialized into `AppState.activity` by Rust before React sees them.
- `AccountActor` (per account/device) — SDK session ownership,
  login/restore/recovery/logout, child shutdown. The outer manager selects among
  independent account runtimes; account selection never performs restore-on-switch.
- `SyncActor` — continuous sync lifecycle
  (starting/running/reconnecting/failed/stopped).
- `RoomActor` — room list normalization
  (`SpaceSummary`/`RoomSummary`/`InvitePreview`), create/invite/join/space
  operations, invite accept/decline, DM start, public directory query and
  join-by-alias, unread counts, DM classification, and Matrix room tags
  (`m.tag` favourite / low priority). It also owns the demanded room member
  directory for mention autocomplete: cached `ACTIVE` (join + invite) members
  produce a fail-closed partial projection, incomplete lazy-loaded membership triggers
  one SDK refresh, and base-room membership updates invalidate and recompute
  every demanded main/thread target for that room.
  Pinned-event body fetches run as actor-owned background work; room and Space
  selection can commit while a server fetch is pending. Session and per-room
  refresh generations fence late results. Space selection publishes its reducer
  action before an actor-owned task enqueues member hydration, so a saturated
  observer mailbox does not delay subsequent navigation.
  On the single Element X-compatible Simplified Sliding Sync engine it
  consumes the one `RoomListService` owned by the running `SyncService`;
  constructing additional ad-hoc `RoomListService` instances is prohibited —
  they are not driven by the sync loop, race it, and return entries without the
  `required_state` (e.g. `m.room.create` for space classification) the live
  service requests. Its live entries adapter uses a non-left filter, but a bounded
  adapter diff is not the sole liveness signal: an invite can commit outside
  the visible entries head without changing that head. The same observer
  therefore consumes the base client's already-committed room-update broadcast
  as an auxiliary wake source. It coalesces queued updates, reprojects on an
  invite payload or invite-membership change, performs one reconciliation after
  lag, and ignores ordinary joined-room updates whose invite fingerprint is
  unchanged. Closing the auxiliary broadcast disables only that wake arm; it
  never starts a second sync loop or `RoomListService`. The observer owns the
  reusable per-room projection facts for its session and invalidates them
  explicitly for membership, profiles, Space relations, access, direct targets,
  notification rules, receipts and latest events; entries-stream wake hints are
  checked against a cheap room signature so a reorder or a duplicate stream
  update does no SDK work, unrelated rooms keep their cached facts, removed
  entries are evicted, and lag or a reset rebuilds every current entry. Room
  tags are projected into `RoomSummary.tags` by the same Rust-owned room-list
  normalization path, and
  sidebar unread/mention affordances consume Rust-owned unread/highlight counts
  from `SidebarModel`. React must not derive favourite, low-priority, unread,
  or mention membership from local UI state. The visible Rooms / DMs / Low
  priority sections are the mutually exclusive `SidebarModel.sections`
  projection, and low-priority conversations are excluded from every
  notification, Dock badge, and sidebar unread/highlight aggregate while keeping
  their own raw room counts; see the state-machine
  [Sidebar Sections And Low Priority](state-machine.md#sidebar-sections-and-low-priority)
  contract. Selecting a Space demands direct
  Space-member hydration through the existing SDK member API and the same live
  room-list observer; the members panel consumes that source and is never the
  hydration trigger. Partial direct-member snapshots preserve last-known
  positive `dm_space_ids`, while a complete snapshot may remove stale
  associations. The sidebar and Rust `People` projection use the same scope
  predicate. Room-list bootstrap readiness is separate from `SyncState::Running`:
  the actor retains the last usable
  snapshot while the current engine is unproven/loading, holds an unproven
  empty SyncService Reset, accepts an authoritative zero only after the current
  engine generation proves connectivity, and ignores delayed projections from
  retired observers. First-response proof and engine replacement use the same
  generation-fenced contract.
- `TimelineManager` (per account session) — timeline actor routing, the
  session-resident Sliding Sync room-subscription set, and the session-scoped
  outbound-send lifecycle. It is the only Koushi caller that mutates the live
  `RoomListService` room-subscription set. Opened timeline rooms, successfully
  projected non-left room-list entries, and subscriptions restored with a valid
  Sliding Sync position are unioned into one uncapped in-memory set. Actor
  unsubscribe/rebuild, thread/focused navigation, cache eviction, and projection
  replay never remove residency; only successful room leave removes one room,
  while logout/account switch/reset/delete drops the account-session owner. A
  manager-instance typed handle is atomically bound to its exact SDK session;
  room membership operations require pointer identity with RoomActor's current
  session, then snapshot an admitted permit before their SDK await, receive a
  manager acknowledgement, settle existing reducer/events under that permit,
  and drain before that
  manager is retired. Session-local leave state blocks restore/visibility
  resurrection until an admitted successful local rejoin or ordered SDK `left`
  then `joined|invited` observation; observer coalescing preserves that order.
  Visible-range intents are fenced by the current sync generation, and an
  identical desired set is an SDK no-op. The set is not persisted separately and
  never overrides the SDK's members-missing reload or Megolm rotation after real
  coverage loss/UnknownPos. It directly polls supervised SDK
  enqueue futures, the sole client-global SDK send-queue terminal observer, and the
  composite `(room_id, sdk_transaction_id)` correlation back to the original
  `TimelineKey`, `RequestId`, and `SubmissionId`. Its lifetime spans
  room/thread unsubscribe and actor replacement. Enqueue futures obey the async
  contract that each poll returns; panic isolation converts an unwind into the
  registration's private-safe fail-closed terminal. Before an accepted route
  returns, the manager drives that specific worker past its admission permit to
  a one-shot signal marking the start of payload-specific preflight; completing
  an unrelated ready worker is not sufficient. Reply preparation may still
  suspend before the eventual SDK queue call, so this signal does not serialize
  SDK enqueue order across workers. FIFO retry after queue insertion remains
  SDK-owned. Orderly and unexpected
  teardown synchronously drops any remaining manager-owned futures while the
  observer is still owned, so no raw task handle can detach an accepted send.
- `TimelineActor` (per room/thread/focused timeline) — subscription, diffs,
  pagination, edit/redaction relay, reaction annotation projection and
  guarded send/redact relay, media/file projection, upload progress,
  room-scoped live signals, send-state presentation, and Rust-only media
  download effects. It provides a cloneable timeline/send context to the
  manager and projects local echoes, but it neither owns the accepted SDK
  enqueue future nor terminal send observation or command correlation.
  Timeline content presentation is decided in Rust before display: useful typed
  state changes produce catalog-coded notices; canonical aliases, hierarchy
  children, ACL/policy/custom state bookkeeping have no conversation body.
  Empty projected content stays hidden through resets and ignore/unignore, while
  SDK state application, event identities, receipts and relations stay intact.
  Malformed content never implies a successful state change. Unknown message
  content, calls, polls, and live location use distinct localized interim notices;
  their full feature implementation remains deferred. Tombstones retain a
  replacement-room link rather than being silently discarded.
  Room live timelines use
  `TimelineFocus::Live { hide_threaded_events: false }` so each reply remains
  visible at its own canonical room position. Expanded threads use
  `TimelineKind::Thread`. On the sliding-sync backend, timeline admission
  submits its room ID to the manager-owned session residency coordinator, which
  reconciles the one live `RoomListService` through the standard Element
  X-style room-subscription API; individual `TimelineActor` lifetimes do not own
  room subscription lifetime. The all-rooms list alone only guarantees the
  initial window on some servers. Thread backward pagination uses the same
  `TimelineKind::Thread {
  room_id, root_event_id }` key as the thread subscription. Plain sends,
  replies, media, edits, and redactions go through the SDK `Timeline` handle
  (not
  direct room/send-queue calls) so their diffs are produced as local echoes
  instead of depending on the server echoing them back; for own sent events whose
  remote echo has not arrived, the actor resolves the event id back to the
  local-echo transaction identity. Media messages are projected into
  `TimelineItem.media` from SDK message content. Upload staging and room media
  gallery state are also Rust-owned: reducer backing stores are projected into
  `TimelinePaneState.staged_uploads` and `TimelinePaneState.media_gallery` for
  the selected room; the gallery reaches media older than the resident window
  through the room actor's on-demand media browser (#1969, see the state
  machine). React renders those DTOs and dispatches typed commands
  only; it does not infer Matrix media semantics, keep a parallel upload-staging
  store, synthesize gallery membership, own upload state, encrypted media
  metadata, or download behavior. Downloaded bytes and encrypted media keys or
  hashes stay inside Rust actor effects and are never sent through CoreEvents.
  Reaction groups are projected the same way from SDK aggregation data; React
  renders the grouped DTO and dispatches typed reaction commands only, while
  Rust guards current state before delegating to the SDK toggle helper.
  `ReactionGroup.count` is the full total and `sender_preview` names up to
  `REACTION_SENDER_PREVIEW_LIMIT` of them — a documented payload bound, so a
  list is never presented as complete: whatever the preview leaves out is
  reported as "N more" from `count - sender_preview.len()`. The chip's tooltip
  shows those names and no surface claims more than the preview carries; a
  right-click or a hold on the chip opens the reactor list, which reuses the
  read-receipt popover part (`PersonListPopover`) instead of a second list.
  Reply quote previews are projected into `TimelineItem.reply_quote`; React
  renders the quote state and does not resolve Matrix reply bodies. Each
  `TimelineActor` owns a bounded hydration ledger for quoted originals
  (`Loading` until settled, then `Ready`/`Redacted`/`Missing`/`Unsupported`/
  `Failed`); see the state machine's reply quote hydration contract. Pinned
  events live in `AppState.room_interactions`, and pin/unpin commands route
  through `RoomActor` before the Rust snapshot/event stream updates the GUI.
  Fully-read markers and typing notifications remain room-scoped Rust state in
  `AppState.live_signals`. The approved receipt migration instead scopes reader
  projections by TimelineKey and live source identity: TimelineActor owns the
  SDK-derived reader index; AppActor finalizes bounded compact/full-reader models
  from current profile/display state. `TimelineReceipts` and `ReceiptReaders` use
  one common owned-subscription, bounded-delivery and priority-retirement contract.
  Compact output is all readers through four, three plus exact overflow from five;
  full-reader windows preserve the exact total without publishing all records.
  React joins finished compact summaries by event ID only; it never joins profile
  maps, orders readers, or formats receipt dates. The scoped full-reader avatar
  path reports source-revision-qualified visible identities/windows through
  connection-owned scopes. Rust owns resolved demand, visible-before-prefetch
  priority, shared consumption, download, retry, capacity, cancellation and
  terminal state. React has no MXC request/ref-count registry for this migrated
  path. The existing 64-scope budget admits at most 256 visible and eight prefetch
  identities per avatar scope. AppActor publishes durable latest-wins demand to
  the existing AccountActor downloader; retirement removes demand even under
  mailbox pressure. Visibility qualifies both committed timeline display and
  receipt-model revisions.
  Other avatar surfaces retain their existing App request/ref-count bridge for
  visible/snapshot consumers in this delivery; Core still owns download, retry,
  capacity, cancellation and terminal state. Do not extend that bridge or claim
  its migration is complete. Timeline rows and their diagnostics may reuse the
  Rust-owned ready own-profile thumbnail when its MXC exactly matches the selected
  sender avatar, even if self is absent from the user-profile map. This reuse
  changes neither the sender image identity nor the visible-demand boundary, and
  it only reuses a thumbnail: which sender image a row carries is decided in Core
  by the [timeline sender avatar rule](../agents/state-ownership.md#activity).
  All-surface unification is deferred by the user's narrowed scope.
  The old room-wide full-reader map is removed from the
  production path rather than retained as a fallback or embedded TimelineItem
  cache.
- Room-scoped mention demand enters `RoomActor` through
  `RoomCommand::QueryMentionCandidates`. The actor publishes reducer actions,
  `AppState.mention_candidates` flows through the versioned state-delta
  transport and WebView projection store, and selectors consume only the exact
  `(room_id, surface)` entry. Late refresh results are fenced by account, room,
  surface, request, query, and generation before publication.
- Account-wide Activity is projected in `AppActor` from Rust-owned timeline
  observations plus room unread/tag summaries. `TimelineView` and focused
  timelines remain event-driven render surfaces; they do not own the Activity
  state machine. React dispatches typed Activity commands and focused-context
  opens using event references supplied by Rust.
- `ThreadsListActor` (per account session) — scoped thread-list subscriptions.
  A room scope uses one SDK `ThreadListService`; Home and Space scopes resolve
  their Rust-owned room sets first and use one bounded service per room. The
  actor merges rows, deduplicates by `(room_id, root_event_id)`, preserves the
  owning room on every row, and owns pagination completion/failure. React
  renders this projection and never aggregates room or timeline data itself.
- Account-level live signals such as presence are Rust-owned state in
  `AppState.live_signals.presence`. In the current Phase A contract,
  `AccountCommand::SetPresence` records the requested presence and emits typed
  `LiveSignalsEvent` updates. Network presence propagation is sync-backend
  policy: the legacy SDK path uses `SyncSettings::set_presence`, while the
  current `SyncService` builder in the vendored SDK has no direct presence
  setter. Do not move presence semantics into React while that SDK/API decision
  remains open.
- `SearchActor` — literal, offset-free paging over the persistent ngram index,
  cache-only resolution of each candidate's current content for
  canonical-text verification, attachment-metadata maintenance for the Files
  view, and Element-style background history crawling. A crawl reads the room's
  persisted event chunks (bounded page, stable cursor, no shared-cache
  hydration) and asks the server only for history the local store does not
  hold, at the stored gap where it is missing; those `/messages` requests
  are account-wide backpressured: `TimelineActor` pagination and
  `SearchActor` crawler pages share one gate per account, and user-visible
  timeline pagination has priority over background crawler work. One narrow
  exception (#2323): initial history for the committed, empty main-room
  selection of the shown account has its own foreground slot (at most one
  across accounts), so it never serializes behind an offscreen repair batch
  holding the shared slot; while it is queued or running, the next background
  batch is deferred, and a batch already running finishes and publishes. Same-room
  ordering stays with the SDK's per-room pagination lock.
  First-time indexing favours low CPU use over finishing early (#2645, #2688).
  History is still fetched in bounded pages, while multiple pages of the same
  room are grouped into one local index commit capped by event count, estimated
  bytes, elapsed time, and 32 pages, so pages without indexable events cannot
  hold a turn open. The durable crawl checkpoint advances only through
  committed batches, carrying the room's starting newest event id so an
  interrupted crawl resumes without re-indexing committed pages and still
  catches up any events that arrived while closed. At a gap in the persisted
  history the crawl asks the server about that gap, at most one request per
  batch. The SDK stores the answer in the gap's place without loading the
  history above it, so an attempt costs the same however much is stored and a
  retry walks nothing again (#2724). The crawl then reads the repaired range
  from the store: it advances and certifies only over what it read there, and
  keeps its durable cursor across the repair. An attempt made progress only if
  the gap moved, closed or was gone, or if committed coverage moved. Otherwise
  it fails and backs off; the gap stays stored and the room stays incomplete.
  Live room messages have a separate schedule. The SDK persists their
  pending identifiers in the same event-cache transaction as the messages.
  This queue references the existing encrypted events and survives closing the
  client. The account search worker resolves their current versions and batches
  them after 15 minutes in ordinary rooms and 24 hours in low-priority rooms.
  Edits and redactions retain the immediate consistency path. History crawl
  checkpoints continue to recover gaps, and cannot publish deferred roots
  ahead of the live search worker.
  The one replay case is a batch that committed but whose checkpoint was not
  saved: after a restart that batch is delivered again. The crawler's write asks
  the committed index which document versions it holds and writes only the rest;
  if another commit overtakes that lookup, it repeats it with the index lock
  queued behind it. The commit record on disk, compared under the lock, shows
  whether a commit still landed between lookup and write, and the lookup is then
  repeated, so the crawler never writes on an outdated lookup. An index kept in
  memory has no such record: there a writer that slips in can make the crawler
  write an unchanged document again.
  Redacting a replacement that was indexed from its root's bundle names no
  document, so the same write also rewrites that root from the cache; finding
  it reads the room's cached messages once for such a batch.
  While the checkpoint cannot be written, no further automatic batch starts.
  The index merges
  its segments every few commits while a room is crawled and into one segment
  when the crawl of its history completes. The SDK's own indexer relies on its
  in-memory receipts and not on that lookup, so an event both deliver can still
  be written again. After each automatic crawl
  batch, all accounts together pause in proportion to the time that batch took,
  so the speed setting is a share of time: about a quarter for `Standard`, a
  tenth for `Slow`, no pause for `Fast`. A slower speed lengthens the pause and
  never shrinks the page, because each commit carries fixed overhead. A pausing
  crawl holds no slot and does not delay other work. Manual crawls and the
  indexing of live messages do not pause.
- `StoreActor` — credential store access, store/search keys, per-account
  paths, cleanup, debug/test secret injection policy. All account runtimes use
  the manager's shared credential-store handle. The credential backend
  serializes saved-index mutations; per-account stores and encrypted settings
  remain isolated.

**Account store bootstrap invariant.** Authentication never runs on a memory-
store client. Before password, OAuth, SSO, restore, or soft-logout reauth can
activate E2EE, `StoreActor` selects an encrypted persistent SDK/search store by
an opaque random local store ID and builds the authentication client with it.
Fresh authentication journals that store, its unlock secret, and a generated
Matrix device ID before network authorization; `PreAuth` and bound-tokenless
journal states remain resumable until verified promotion atomically persists
tokens. A journal allocation is owned by its identity once bound: a
fresh attempt resumes only an unbound `PreAuth` allocation, or a
`BoundTokenless` allocation whose bound user matches the requested user, so a
second account never resumes or rebinds another account's store. A fresh
device's crypto DB that exists but holds no Olm account (a failed earlier
attempt created it) is still a fresh identity, not a saved-device resume. The exact authenticated client is promoted directly through capability
and verification admission—Koushi never authenticates a disposable client or
transplants its session into another client.

Saved-device login, restore, and reauth require the existing crypto DB before
SDK builder use, open it with the saved key, and load the expected user/device
Olm account. Online saved-device authentication and reauth compare that account
to a fresh server device-key query before provisional installation. Offline
restore compares the persisted local device view so startup remains available;
the next encryption sync refreshes device keys and the authoritative trust gate
quarantines any mismatch before normal encrypted use. Missing, corrupt,
wrong-key, wrong-account, mismatched, or unknown state fails closed and never
recreates crypto under the saved device ID. Legacy identity-slug store roots migrate once, unopened, into
the opaque-ID layout through a durable, resumable same-volume rename. Soft-
logout may retain a client-free actor-owned Locked record after the invalid
client is dropped; only reauth, logout, and local-reset commands are admitted
until a matching store-backed client is authenticated. `SwitchAccount` remains
ordered shutdown followed by the same non-creating store-backed restore.

**Keyed SDK media-store invariant.** The account-keyed `SqliteStoreConfig` is
also the configuration used by the SDK `SqliteMediaStore`; supplying a separate
`cache_path` does not remove or replace its `MatrixClientStoreKey`. Automatic
avatar persistence therefore uses the SDK media store and its retention policy,
not a Koushi-owned disk cache. Koushi may materialize decrypted bytes into a
session-scoped in-memory renderable-thumbnail cache. Core/state/protocol expose
only an opaque cache reference; the desktop Tauri adapter may map general
references to `koushi-thumbnail://`, while opened reader rows use the
revision-qualified installed-resource command and a transient renderer object
URL. Timeline downloads follow the same split: Core state/events name the
managed cache entry with an opaque `download/<room-hash>/<event-hash>` ref for
the original or `download/<room-hash>/<event-hash>/<width>x<height>` ref for a
thumbnail, and the desktop adapter serves the file through `koushi-media://` or
resolves the ref for a save. Local filesystem paths stay adapter-private. A
native adapter may consume bytes directly.
The cache is an entry-and-byte-bounded LRU: access refreshes recency, eviction
or session clear releases the owned bytes, and an item larger than the byte
bound fails before a Ready reference is published. Replacing the own profile
avatar additionally retires the superseded source's bytes; a scoped reader
demand leaving its window does not (#1432), because the same source can still be
shown by an independently demanded DM, header, timeline, or profile avatar. A
removed or superseded entry never leaves a live Ready reference: the actor
reconciles its announced avatar sources, downgrades one whose bytes are gone to
NotRequested so the renderer's visibility demand re-requests it, and a scoped
demand that still references the source revalidates and refetches it on the next
observation. It must never persist automatic avatar/link-preview plaintext or
return `file://` URLs for them. Legacy
plaintext thumbnail directories remain cleanup-only. After Rust resolves scoped
visibility observations into avatar resources, `AccountActor` owns single-flight deduplication, bounded
concurrency, two network attempts, terminal Ready/Failed caching and session-
generation teardown; React owns no retry classifier or attempt counter.

**Native still-image decoding (#1147).** HEIF/HEIC sources are recognized from
content, never from the declared MIME or extension. An adapter may inject a
`NativeStillImageDecoder` into the runtime (`AccountRuntimeManager::new_with_native_image_decoder`);
the desktop adapter injects an ImageIO/Core Graphics decoder on macOS only.
When one is injected, Core uses it for the initial HEIF preparation and every
lazily selected Resize/Format output, on the same preparation worker and under
the same revalidation fences. It returns owned SDR sRGB straight-alpha RGBA8
pixels with orientation applied, or a typed `Unsupported`, `Unavailable`,
`Malformed`, or `TooLarge` category; it never returns native handles, and it
checks `koushi_media::DecodeLimits` before allocating pixels. A failed native
decode becomes the existing Failed/original-file fallback and is not retried
with the pure decoder. Without an injected decoder (Windows, Linux) the pure
`heif-oxide` path, including its HDR and gain-map rejection, is unchanged. The
unscaled Original+Keep output stays the exact source bytes either way. The
macOS decoder resolves the macOS 14 SDR decode request at run time and reports
`Unsupported` for gain-map or PQ/HLG sources on macOS 12 and 13, where that
request does not exist. Diagnostics record the fixed backend, detected type,
outcome category, and elapsed time only.

**Prepared-upload retention invariant.** `MediaPreparationService` owns staged
upload source bytes for the lifetime of the corresponding composer item.
Untouched originals are source-backed cached variants rather than duplicate
byte vectors; only transformed outputs own additional bytes. Item removal,
target/thread clear, snapshot reconciliation, account change, and full clear
must release both sources and dependent variants. Exported retention summaries
contain counts, byte totals, high-water marks, and fixed tokens only.

**Verified-session admission invariant.** Password/OIDC authentication and
credential restore first install an AccountActor-owned provisional SDK session;
they do not publish `Ready` or an active saved session. The actor subscribes to
the SDK current-device verification stream before reading its current value and
promotes only an authoritative `Verified` observation. While provisional, only
a restricted crypto synchronization loop may process the account data,
device-list, key-query, recovery, and to-device traffic required for trust
discovery and SAS when the initial authoritative value is not Verified. An
initial Verified value skips restricted sync. A later Verified value cancels
and joins the restricted loop before the Ready projection is dispatched; the
normal SyncActor starts only after that projection is acknowledged. These are
exclusive classic-sync owners and do not share or overlap sync-token lanes.
Admission never performs an unconditional full-state catch-up: trust decides
Ready, while normal sync health and offline/reconnect behavior belong to the
Ready shell. The provisional runtime must not start normal
Sync/Room/Timeline/Search actors,
publish room or attention projections, restore drafts/navigation/scheduled
sends, or authorize ordinary commands. Initial provisional credentials are not persisted; a process restart returns
to `SignedOut`. Rejection performs best-effort server logout and deletes
account-local keyed stores. A later authoritative `Unverified` observation on a
Ready session atomically re-enters the actionable verification gate, stops
normal children, clears session views, and then starts the restricted crypto
lane; the already-persisted Ready session is retained. A later authoritative
`Unknown` observation performs the same fail-closed quarantine but remains in a
retryable checking state and starts neither verification-method discovery nor
destructive cleanup. `Locked` is reserved for authentication/session
invalidation. Current-session diagnostics use this same three-state SDK signal
as their sole verification verdict; cross-signing, own-identity, sync, and
backup facts remain supplemental.

**Provisional-device cleanup invariant.** A failed or unavailable verification
method never deletes a device or local data automatically. The verification
gate may offer an explicit destructive cleanup, but its ordering and outcome
are Rust-owned: `AccountActor` first resolves the active SDK session's
authentication mode and authoritative current Device ID, then removes the
legacy Matrix device through UIAA or revokes the OAuth/MAS session through the
SDK OAuth logout path. Only remote success or an authoritative already-absent
result permits account-local persistence clearing and `SignedOut`. A remote
failure retains the session and keyed persistence for retry. A separately
confirmed local-only escape is allowed only from that failed state and must say
that the remote device may remain. Raw Device IDs, UIAA sessions, tokens,
passwords, and SDK errors stay inside Rust. Remote account/device management is
delegated to the server wherever the server offers it: after promotion, an AccountActor-owned task resolves one
optional destination for the exact active session. OAuth uses public SDK server
metadata plus its devices-list account action; non-OAuth sessions use the active
homeserver's well-known client metadata. Only HTTP(S) destinations cross into
AppState, and replacement, authentication lock, trust quarantine, logout, or
switch invalidates them. The one read-only exception is the own-session check:
at most once every 24 hours per account (and at the first sign-in), the
AccountActor reads the account's own session list so Settings can show other
sessions and a popup can warn about unverified ones. Signing them out stays
with the server destination; only an eligible Matrix session whose server offers
no destination signs other sessions out in Koushi, routing from the session's
auth capability (the shared password UIA operation when password-capable, or a
direct `/delete_devices` call for SSO/token-only sessions that prompts for the
password only when the server challenges for it), never the current session
(#2304 / #2307 / #2634).
Login discovery never owns this active-session capability. Ambiguous legacy
`M_UNKNOWN_TOKEN` and generic `M_NOT_FOUND` errors are not
proof of target-device absence and therefore remain retryable. Starting a new
verification/recovery attempt retires the cleanup offer; the two flows never
own the provisional session concurrently.

Actor deployment is flexible. The boundaries above define state ownership,
command routing, event production, and shutdown responsibility; they do not
require one Tokio task per actor in the first implementation. The runtime may
colocate child loops under `AccountActor` while preserving the same public
contracts and resource ownership.

Supervision follows the same ownership tree:

- `AppActor` owns account runtimes; each `AccountActor` owns its child task
  handles and subscription handles. Every child actor in turn retains the
  `JoinHandle`s and live subscription handles it creates. Replacement and
  shutdown cancel and await those children before the owner reports completion;
  `JoinHandle` drop is an unexpected-detach hazard, not an orderly teardown.
- Expected SDK failures are reported through domain state (`SyncFailed`,
  pagination failure, search failure) and redacted `OperationFailed` events.
- A child task panic or unexpected join error tears down only that child when
  the SDK handle can be safely recreated (`TimelineActor`, `SearchActor`) and
  emits a failure with a new generation marker. `SyncActor` panics or join
  failures move the account to `SyncFailed`; the SDK's normal reconnect loop
  handles network churn, while an internal actor crash requires an explicit
  `SyncCommand::Restart` or account restore path. An observed steady
  `SyncService::Terminated` state with the actor still alive is recoverable owner
  loss instead: the actor projects `Reconnecting`, starts one replacement, and
  projects `Running` only after matching room-list and encryption-generation
  response proofs. Replacing a `TimelineActor` does not replace the
  session-owned outbound-send workers, terminal observer, or correlation
  coordinator.
- The SDK's reconnect loop is bounded by progress, not by reachability (#2894):
  when sync fails again without a committed position advance, `SyncActor` takes
  the restarts over with a growing pause and ends the run as a restartable
  failure when they do not help. Limits and states: state machines
  "Session And Sync".
- `AccountActor` failure is fatal to that account runtime: stop children,
  drop SDK handles in runtime context, emit a redacted account failure, and
  require restore/login rather than silently continuing with unknown state.
- A local room-list reconciliation deadline measures projection delay, not
  sync-owner failure. Keep one pending acknowledgement while processing SDK
  lifecycle/encryption observations and explicit stop. Do not publish recovery
  before a valid matching acknowledgement, or terminate healthy sync merely
  because projection is slow. SDK owner replacement retires the pending wait
  and requires fresh replacement-generation proofs.
- Hangs are detected per command by request deadlines and missing required
  progress. Idle timeline or sync streams are valid states, not hangs.

State projection keeps the reducer as the single UI state transition
mechanism:

```text
CoreCommand -> actor side effect -> CoreEvent -> AppAction
            -> reduce(AppState) -> StateDelta(generation, changed slices)
```

`AppState` contains only serializable UI data. SDK handles, task handles,
subscriptions, and keys live in actor-owned runtime state.

Desktop WebViews consume `AppState` through a selector-subscribed projection
cache, not as React-owned product state. Browser tests consume explicit
Rust-shaped snapshots/events through a transport mock; no production or test
`BrowserFakeApi` may reproduce reducers, actor transitions, sidebar/search
semantics or composer resolution in TypeScript. Runtime/background state updates use
one ordered Rust-owned state-update lane: contiguous `StateDelta` envelopes
replace only changed top-level `AppState` slices and carry a monotonic
generation. Versioned full snapshots are limited to initial attach and explicit
gap, lag, or command-watermark resync; normal product commands return typed
Core settlement/admission generations or their non-state result, never an
application snapshot. The WebView compares top-level
`DesktopSnapshot`/`AppState` slices and preserves references for unchanged
`domain`, `ui`, `sidebar`, timeline, and thread data. Components subscribe to
selectors or memoized derived selectors for the slices they render, so
background changes to unrelated slices do not force hot timeline or composer
consumers to receive freshly allocated derived arrays. A delta generation gap
atomically admits a full versioned snapshot, resets the timeline projection
cache and requests timeline replay before later deltas apply; AppState and
timeline events share the delivery lane, so state-only gap recovery is invalid.
A settlement/admission generation ahead of the store is a deterministic resync
watermark, not proof of renderer delivery or paint. Tauri Channels are reserved
for measured high-frequency streams and must not become a second React-owned
state source.

Core identity types are concrete and stable:

```rust
pub struct RuntimeConnectionId(pub u64);

pub struct RequestId {
    pub connection_id: RuntimeConnectionId,
    pub sequence: u64,
}

pub struct TimelineKey {
    pub account_key: AccountKey,
    pub kind: TimelineKind,
}

pub enum TimelineKind {
    Room { room_id: String },
    Thread { room_id: String, root_event_id: String },
    Focused { room_id: String, event_id: String },
}

pub enum PaginationDirection {
    Backward,
    Forward,
}

pub enum PaginationState {
    Idle,
    Paginating,
    EndReached,
    Failed { kind: TimelineFailureKind },
}

pub enum TimelineFailureKind {
    InvalidDirection,
    NotSubscribed,
    Forbidden,
    Network,
    Timeout,
    Sdk,
    QueueOverflow,
}
```

Timeline item events carry app-owned DTOs. `TimelineItem` includes stable
identity, sender/body/timestamp fields, `in_reply_to_event_id`,
`reply_quote`, reactions and edit/redact affordances, plus thread fields:
`thread_root: Option<String>` for items that are in a thread, and
`thread_summary: Option<ThreadSummaryDto>` on thread root items.
`ThreadSummaryDto` contains `reply_count`, `latest_sender`,
`latest_body_preview`, and `latest_timestamp_ms`; the `latest_*` fields are
`None` when the SDK has not loaded the latest event details.

`ThreadSummaryDto.unread_count` is the SDK thread cache's own unread value for that
root, projected by Core for the room-timeline chip: it is not derived from the
bundled summary. The same per-root cache value is mirrored into Rust state as
`RoomSummary.thread_unread_count`, which feeds the shared badge helper below.
The SDK owns receipt coverage as well as counting: own unthreaded public/private
receipts cover earlier events in every thread and the main timeline; a
root-specific receipt covers only its thread. A fresh session, history load,
or restart must not turn events at or before a known covering receipt into
unread content. Scope ownership is independent of receipt coverage: a thread
root belongs to the main timeline and must not also count as a thread reply.
Unknown ordering stays unresolved; Core and renderers never zero or recount
SDK values to hide a missing receipt. A duplicate successful read must not
require a new server echo to recognize a covering receipt already in storage.

Thread summaries describe aggregate presentation state, not complete per-thread
unread state. Capability advertisement and room-badge changes do not prove
thread-event delivery. The non-overlapping decomposition that lets a thread
contribution join a room badge is proven at the SDK event-cache boundary: the room
cache's `RoomReadReceiptEventFilter` excludes thread replies while each thread
cache's `ThreadReadReceiptEventFilter` counts exactly one thread's replies, so the
client counters partition into `unread_count` (main timeline, also the navigation
value) plus `thread_unread_count` (threads). `room_activity_unread_count` sums
exactly those two fields and is the numeric conversation badge every surface
renders. A homeserver's own `notification_count` has no event IDs and cannot make
a message locatable, so it never joins that sum; server notification counters,
highlight counts and manual unread markers keep their separate attention purposes
without adding an unlocatable number to a conversation badge. See
[state machines](state-machine.md) for the shared helper and the account, Home
rail and native badge aggregates built on it.

A session-scoped Core thread-summary projection reconciles SDK/event-cache
aggregates with accepted live reply activity once per `(room_id,
root_event_id)`. The same checked activity/summary revisions and aggregate
produce canonical Room roots, Thread/Focused root presentations, and hydrated
off-window roots. A newer accepted live reply cannot be regressed by an older
bundled SDK summary; edits retain reply identity/count, redactions select the
previous renderable reply or clear latest details, and replay/restart rebuilds
the same result from the SDK event cache. React renders this DTO and never
infers or repairs its fields from visible replies.

Thread-root projection lifetime and placement use that same session-scoped Core
owner. `ThreadRootProjectionService` retains one bounded per-root lifecycle and
renderable root snapshot; absence from a temporary Room display window is
*dormant visibility*, not deletion. Only an authoritative zero-reply aggregate
with no active root/reply, accepted redaction reconciliation, Room unsubscribe,
or session teardown clears the record. A failed disappearance check preserves
the last accepted projection. Admission is capped at 120 roots per active Room
owner and unsubscribe/session teardown releases the complete Room set.

The current Room `TimelineActor` applies those records through its existing
`DisplayProjectionState`. The manager's bounded latest-wins projection ingress
carries generation-fenced Updated or Cleared wakes; an accepted clear rebuilds
and emits the exact display removal instead of relying on a WebView cache scan.
Rust preserves canonical SDK order and emits a row for each visible root and
reply, including replies whose root is outside the display window or withheld
by history visibility. Each row carries its own event identity for content and
activity. The reply's thread relation opens the existing Thread pane. Root
summary updates refresh the canonical root in place. TypeScript renders the
validated display-relative InitialItems/diffs and owns DOM measurement,
virtualization, date-divider presentation and scroll anchoring.

Editable documents and mention metadata use the latest SDK event revision's
effective message content (`content.m.new_content` for replacements). Original
event JSON remains the source for source/crypto diagnostics. This applies also
to canonical thread roots and replies; re-editing
must preserve the last accepted edit.

Opening an `ExistingThread` or `PinnedReply` whose first SDK Thread snapshot is
empty performs one bounded scheduler-owned backward hydration request before any InitialItems
or `ThreadSubscribed` success is published. The accepted Rust intent travels
through AppEffect and an internal Core subscription policy; mutable reducer state
is not reread later. Hydration uses the public Thread event-cache pagination API
to target 100 raw events across cached chunks, including chunks containing
only hidden edits or reactions. This is one bounded request, not one chunk or
one HTTP call. Pagination and projection readiness share a 10-second deadline.
End-reached plus empty is authoritative empty. For a non-end result, Core awaits
visible content from the same SDK subscription created before pagination. This checks
content readiness, not full page-publication completion; the actor continues
receiving subsequent updates. Immediate snapshot emptiness is not failure.
Stream closure, deadline expiry, or SDK error takes the typed subscription-failure
path and publishes no InitialItems. The existing Room empty-hydration policy remains separately
non-fatal. `NewThreadDraft` stays immediately composer-capable and performs no
initial history page.

The frontend pagination projection belongs to the Core actor generation. A new
actor InitialItems resets projected pagination to Idle in both directions; a
same-actor replay preserves it. A closed actor's EndReached must not suppress
loading a replacement actor's partially restored cache.

The runtime assigns each attached consumer a `RuntimeConnectionId`; the
attached connection allocates a monotonically increasing `sequence` within that
connection. The full `RequestId` is therefore unique on the shared event
stream, and consumers correlate by the full value. The command transport wraps
each inbound command with the connection it arrived on. A command whose
`request_id.connection_id` does not match that transport connection is rejected
before routing and before any `CoreEvent` is published; it is a local
`CommandSubmitError::InvalidRequestId`, not an `OperationFailed` with the
forged `RequestId`. `TimelineKey` always includes the account so late
events from a previous account switch can be rejected. Timeline item events
also carry a monotonic `generation`; after any reset/resync the UI discards
diffs from older generations.

## SDK Event Cache Lifecycle

The event cache is an account-session resource, not a room-selection resource.
Koushi builds its authenticated SDK clients with the cache enabled; SDK client
construction creates the cache and SDK session activation starts its redecryptor
after the crypto machine exists. Login and restore use the same lifecycle.
`Client::event_cache() -> Option<&EventCache>` is an availability lookup, not
lazy initialization. Koushi must not restore the removed `EventCache::subscribe`
startup API or introduce a second cache, startup task, or sync-update relay.

### Availability and First-Party Call Sites

- Desktop client builder defaults explicitly enable the cache for every login
  and restore path, including OAuth. Before an authenticated session enters
  runtime admission, the existing `enable_event_cache` adapter checks that exact
  client's availability. It returns `AlreadyEnabled` on every successful call;
  missing cache returns the existing `SubscribeFailed` error and fails admission
  through an existing session failure. The legacy `Enabled` enum variant may
  remain for source compatibility but is no longer produced. This adapter does
  not start tasks or subscribe to anything.
- A cache-required operation returns its existing SDK/domain failure when the
  cache is absent: live/thread/focused timeline construction, pagination and gap
  inspection/repair, search hydration, redaction filtering, and crawler history
  reads. It must not publish an empty successful timeline, a completed crawl,
  a healthy gap proof, or an empty successful search as a substitute. Optional
  enrichment retains its existing `None`/unavailable result; that absence does
  not authorize deletion of previously known projection data. In
  `room_projection`, an unavailable `latest_events().await` skips optional
  listener registration and retains the existing `room.latest_event()` fallback;
  missing cached-activity/event enrichment returns `None`. The relay's optional
  thread-receipt lookup returns its existing unavailable result, thread-summary
  receipt enrichment returns `None`, and the actor's cache-warm diagnostic
  observer is omitted. None of these branches substitutes for the authoritative
  timeline's required subscription.
- Existing infallible session diagnostics and local redecryption adapters may
  assert the cache-enabled session invariant. This is an internal construction
  invariant, not validation of server or user input; it is established before
  those adapters are used. Negative fixtures use the fallible boundary rather
  than calling invariant-only APIs with an invalid session.
- The removed `Room::event_cache().await` lookup becomes
  `room.client().event_cache()` followed by `.room(room.room_id()).await`.
  Thread and event-focused caches use the same enabled client's `.thread(...)`
  and `.event_focused(...)`. These calls may initialize a room/thread/focused
  cache lazily; they do not initialize or enable the client cache. Existing
  room-cache `subscribe().await` and timeline `subscribe()` remain valid.

The #1677 migration census is the pre-migration Koushi tree at
`eea1cbe1cdb8b557ad6150acc15adf75525a6986`: 79 `.event_cache()` expressions in
35 first-party Rust files. Counts refer to expressions, not later line numbers;
Client and Room receivers are distinct even though their old spelling matched.
The migration must account for every expression, including fixture setup that
is deleted rather than replaced.

| Mutually exclusive baseline category | Client | Room | Sites | Migration decision |
| --- | ---: | ---: | ---: | --- |
| Production startup/status | 2 | 0 | 2 | Check availability; register latest-event listener through optional `latest_events`, never restart the cache |
| Production diagnostics, redecryption, reports | 4 | 0 | 4 | Assert admitted-session invariant; keep existing diagnostics/retry/report APIs and owners |
| Production thread/focused access | 4 | 0 | 4 | Required manager builds fail through existing errors; optional relay/summary receipt enrichment stays unavailable |
| Production room access | 0 | 12 | 12 | Use client `.room(...)`; required reads/repair fail, optional room projection/warm diagnostics remain absent |
| Test setup and assertions | 48 | 9 | 57 | Remove manual startup; require `Some` before retained operations; update status assertions to automatic availability |
| **Total** | **58** | **21** | **79** | **22 production sites / 11 files; 57 test sites / 24 files** |

The 48 test Client sites comprise 37 startup calls, five memory-diagnostic
reads, two status assertions, three focused-cache accesses, and one room-cache
access. Only startup calls disappear; operations and their behavioral assertions
remain. The nine test Room accesses migrate to client `.room(...)`.

File census below uses paths relative to `crates/`; C/R count the original
Client/Room receivers. **F** means the fixture rule above, **E** availability
check, **D** admitted-session diagnostics/redecryption, **Q** required operation
with existing failure, **O** optional enrichment/observer with existing absence.
Mixed files explicitly identify their two policies.

| File | C | R | Policy |
| --- | ---: | ---: | --- |
| `koushi-core-testkit/tests/thread_bundled_reply_timestamp.rs` | 1 | 1 | F |
| `koushi-core/src/search/attachment_admission/tests.rs` | 1 | 3 | F |
| `koushi-core/src/search/crawl_scheduling.rs` | 1 | 0 | F (`cfg(test)`) |
| `koushi-core/src/search/history_scale.rs` | 2 | 0 | F (`cfg(test)`) |
| `koushi-core/src/search/site_scenes.rs` | 1 | 0 | F (`cfg(test)`) |
| `koushi-core/src/search/tests.rs` | 2 | 0 | F |
| `koushi-core/src/search_crawler.rs` | 0 | 2 | Q: cached/history page reads |
| `koushi-core/src/search_crawler/tests.rs` | 12 | 3 | F |
| `koushi-core/src/timeline/actor.rs` | 0 | 1 | O: cache-warm/raw observer, not authoritative timeline build |
| `koushi-core/src/timeline/actor/fresh_room_hydration_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/actor/issue_1692_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/focused_build/tests.rs` | 4 | 0 | F |
| `koushi-core/src/timeline/focused_live_tail/tests.rs` | 2 | 0 | F |
| `koushi-core/src/timeline/gap_repair/tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/item_projection/content_policy_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/item_projection/pin_action_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/item_projection/tests.rs` | 1 | 1 | F |
| `koushi-core/src/timeline/manager.rs` | 2 | 0 | Q: thread/focused cache |
| `koushi-core/src/timeline/navigation/tests.rs` | 4 | 0 | F |
| `koushi-core/src/timeline/relay.rs` | 1 | 0 | O: thread receipts |
| `koushi-core/src/timeline/relay/display_policy_visibility_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/relay/ignored_reset_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/relay/reply_quote_actor_tests.rs` | 1 | 0 | F |
| `koushi-core/src/timeline/thread_projection.rs` | 1 | 1 | O: thread receipts; Q: room relations |
| `koushi-core/tests/timeline_mutations/fixture.rs` | 1 | 0 | F |
| `koushi-sdk/src/client_session.rs` | 1 | 0 | E |
| `koushi-sdk/src/e2ee.rs` | 3 | 0 | D |
| `koushi-sdk/src/e2ee/e2ee_in_room_request_tests.rs` | 2 | 0 | F (including Client `.room(...)`) |
| `koushi-sdk/src/retention.rs` | 1 | 0 | D |
| `koushi-sdk/src/room_projection.rs` | 1 | 2 | O: latest-event listener and cached enrichment |
| `koushi-sdk/src/room_projection/tests.rs` | 3 | 0 | F |
| `koushi-sdk/src/search.rs` | 0 | 3 | Q: redactions/relations/hydration |
| `koushi-sdk/src/timeline.rs` | 0 | 3 | Q: gap inspection/repair/live-tail refresh |
| `koushi-sdk/tests/event_cache.rs` | 2 | 1 | F: lifecycle/status/restore |
| `koushi-sdk/tests/late_decrypted_verification_request.rs` | 1 | 0 | F |
| **Total: 35 files** | **58** | **21** | **No unclassified site** |

### Notification Wiring, Ownership, and Stopping

Removing `EventCache::subscribe` removes manual startup, not a product update
subscription. Use the upstream notifications for their actual purpose:

| Consumer | Notification and owner | Lifetime / concurrency |
| --- | --- | --- |
| Room-list latest-event projection | SDK `LatestEvents` listens through `subscribe_to_room_generic_updates`; Koushi consumes the existing SDK latest-event observable | SDK owns the listener and compute tasks; share one client-level `LatestEvents` instance, do not add a Koushi generic-update fan-out |
| Live room/raw-event observer and UI timeline diffs | `RoomEventCache::subscribe().await` and SDK UI `Timeline::subscribe()`; existing Core timeline actor/relay owns receivers and retained cache drop handles | Existing per-`TimelineKey` actor lifetime and generation fences; no additional task per sync response or cache lookup |
| Automatic Matrix thread subscription acknowledgements | SDK thread-subscriber task; `subscribe_thread_subscriber_updates()` is a `testing`-only notification, not a production event stream | SDK owns one thread-subscriber task per client cache; tests retain the receiver before the triggering action, then await the notification under one deadline and drop it |
| Late-decryption reports | SDK `subscribe_to_decryption_reports`; existing timeline auxiliary task and SearchActor report task forward to their actors | One existing receiver per owning actor; replacement/session teardown cancels owned forwarding work; no replacement generic/thread stream |
| Sync checkpoint provenance | Existing RoomListService retained per-room checkpoints and global response-commit observable | SyncActor owns the SyncService, Core relays only committed observations; generic/thread notifications never stand in for a commit fence |

The account session retains the SDK Client; each room/thread/focused consumer
retains its returned cache handles for the period it uses them. SDK owns its
ignore-list, shrink, thread-subscriber, search-indexing, and redecryptor workers
under its cache/drop handles. Receiving generic updates does not activate a
room-cache subscriber or request thread subscriptions; dropping that receiver
has no room-subscription side effect.

Room unsubscribe retires only that consumer under its existing Core ownership
contract; it does not stop the account's cache or SyncService. Account/session
replacement, logout, account removal, and application shutdown stop admission,
settle Core-owned work, stop the owning SyncService through its async stop API,
and release receivers, timelines, cache/drop handles, and session references.
SDK cache workers use SDK abort-on-drop ownership when the last relevant handles
are released; the public SDK does not expose an awaitable cache-worker shutdown
API. Do not claim that dropping a cache handle joins those tasks, and do not add
a fork shutdown API or redesign Core thread ownership in this migration. The
existing, explicitly parked cold-room-retirement/child-teardown deviation in
engineering rules "Async and Runtime" item 2 remains parked; #1677 neither fixes
nor broadens it. Keep the existing owners and cancellation/settlement boundaries;
no new Koushi forwarding task is introduced. Stale actor/session generations
cannot publish into a replacement session.

### Checkpoints, Late Decryption, and Search

- **Checkpoint ordering:** await SDK cache/topology application and required
  persistence before publishing the successful response-commit fence or saving
  the resumable sync position. Propagate cache update failures; do not advance
  a checkpoint past failed cache work. Restore the exact persisted Sliding Sync
  position together with its matching room subscriptions. Retained per-room
  checkpoints and the global committed-response identity keep the existing
  omission/no-update distinction described in "Room Timeline Gap Repair".
  A generic room notification, thread acknowledgement, timeout, or room-list
  presence alone is not checkpoint/continuity evidence.
- **Late decryption:** SDK activation starts the existing redecryptor once the
  crypto machine is available, on both fresh login and restore. Preserve its
  fork diagnostics, resolved-UTD reports, bounded local retry requests, and
  verification delivery after resolution. Core keeps the existing visible-UTD
  retry policy and SearchActor invalidation: resolved room UTDs reopen that
  room's completed indexing; lagged reports conservatively invalidate the
  existing joined-room crawl completion claims. Do not duplicate the SDK
  redecryption loop or request/rebroadcast keys from a new task.
- **Search:** preserve the existing Koushi encrypted index format, passphrase
  compatibility, bounded indexing/crawler scheduling, literal/cursor semantics,
  and edit/redaction convergence. An incorrect passphrase must fail without
  deleting/recreating the existing index. Cache unavailability or failed history
  reads are failures, not proof of completed indexing. Upstream SDK-internal
  indexing stays SDK-owned; the existing Koushi SearchActor remains the product
  projection/mutation owner, with no new parallel indexing mechanism.

### Migration Acceptance and Headless RED Coverage

Before reconciling or extending the preserved implementation edits, establish
focused failing behavioral coverage for missing/new lifecycle guarantees; retain
existing regression oracles rather than weakening them to make the migration
pass. A compiler error demonstrates an API mismatch, not a behavioral RED test.
Use the already merged old pin as the lifecycle baseline where the new guarantee
is absent: through the unchanged first-party enable adapter, a fresh session's
first enable check returns `Enabled`, failing the new `AlreadyEnabled` oracle.
Record the actual assertion failure separately from compile failures.

- `crates/koushi-sdk/tests/sdk/event_cache.rs`: automatic cache availability before
  any manual enable call; repeated enable checks and restored sessions report
  `AlreadyEnabled`; persisted encrypted room-cache events survive drop/restore;
  a disabled-cache fixture fails through the existing fallible enable boundary.
  Keep the existing encrypted-store/wrong-key assertions.
- New Core integration coverage belongs in
  `crates/koushi-core-testkit/tests/contracts/event_cache_lifecycle.rs`, using isolated
  runtimes and disposable/mock server fixtures. Prove first-sync delivery and
  restored delivery without a manual cache-start call; failed cache admission
  cannot create a running session. Keep existing lifecycle ownership tests and
  assert no stale-session publication after replacement/logout. Reuse existing
  test hooks, not a new production observer or teardown framework.
- Keep focused SDK/core headless regressions for cache-before-checkpoint ordering,
  matching restored position/subscriptions, late keys resolving cached UTDs and
  their search invalidation, thread edits/redactions, and non-destructive wrong
  search passphrases. SDK-level cache ordering/failure tests live with the SDK
  event-cache/Sliding Sync tests; pure SearchActor invalidation tests stay with
  that owner. New cross-module behavior tests use crate `tests/` targets, never
  additions to monolithic inline test modules.
- Run the Koushi-used SDK graph only: `matrix-sdk`, `matrix-sdk-base`,
  `matrix-sdk-common`, `matrix-sdk-crypto`, `matrix-sdk-search`,
  `matrix-sdk-sqlite`, `matrix-sdk-store-encryption`, and `matrix-sdk-ui`, with
  Koushi's actual features, unit/integration tests and applicable lint gates.
  Unused FFI/labs/IndexedDB targets are not migration prerequisites.
- Before publication run the repository Rust fmt/clippy/workspace-test gates,
  frontend tests, typecheck, lint and build, plus the documented
  `qa:headless-local -- --server=both` disposable Tuwunel/Synapse gate. Retain
  focused evidence for `timeline_reconnect`, `user_verification`,
  `redact_edit_convergence`, and `search_crawler_catchup` on both servers because
  the aggregate lane alone does not cover every one of those scenarios. No
  matrix.org, external homeserver, or real-account QA is permitted. Serialize
  Cargo runs with the agreed CPU budget and selected idle cores; existing
  successful checks need rerunning only after an affecting change.

No new first-party public API/DTO shape, compatibility shim, subscription
manager, or task-ownership redesign is required by this design. If compiler or
runtime evidence proves one indispensable, stop that slice and report the
specific unsettled contract instead of inventing it during conflict resolution.

## Async Design Rules

These rules are normative for all core runtime code. They exist because
matrix-rust-sdk is designed around cloneable handles and observable streams
(`Timeline::subscribe()` returning `Vector` + batched `VectorDiff` stream,
`SyncService` state observable, send-queue update stream), and the runtime must
relay that model, not fight it.

1. **Actors relay the SDK; they do not reimplement it.** An actor owns SDK
   handles and subscriptions, converts observable updates into `CoreEvent`s,
   and manages lifecycle. Concurrency the SDK already provides — pagination
   coalescing, send-queue persistence and retry, sync service reconnection —
   must not be duplicated in actor logic.
2. **Commands never return Matrix data.** A connection send call may report
   only local submission errors before acceptance, such as a closed runtime or
   invalid request ID. Accepted command results are observed as events and
   snapshots so that GUI, CLI, and QA observe identical behavior.
3. **Every accepted command carries a runtime-scoped `request_id`.** Every
   accepted command result event carries that same full `request_id`, whether
   the result is success or failure. Failures are emitted as
   `OperationFailed { request_id, failure }`; successes such as room creation,
   join, send completion, pagination state changes, and search completion carry
   `request_id` in their domain event. Events that can also occur without a
   client command — e.g. pagination state transitions triggered by SDK
   coalescing or sync gap-fill — carry the originating `request_id` when one
   exists (`Option<RequestId>`). A command with a forged or mismatched
   `connection_id` is not accepted and is rejected as a local submission error
   before it can publish another consumer's `RequestId` on the shared stream.
   Message sends additionally carry a `transaction_id` used for local-echo
   matching end to end.
4. **Timeline data flows as diffs, not snapshots.** Timeline items are
   delivered as an initial item set plus `VectorDiff`-shaped update events per
   timeline. `AppState` snapshots must not embed full timeline item lists;
   re-serializing a timeline on every change does not scale to scroll-back.
   The UI applies diffs and may therefore implement stable scroll anchoring
   on prepend. In-session room re-entry evaluates a remembered anchor against
   the first committed initial window; a later prepend cannot change an
   initially absent anchor into a restore target. Actual live-edge state while
   user input is pending supersedes programmatic-scroll echo classification.
   Matrix replacement events (`m.replace`) are separate events from
   the original message. The runtime preserves both identities, keeps pending
   edit relationships when an edit is visible before its original event, and
   reprojects the original item and mutates only its affected search document
   when the missing original, a late edit, redaction, or decryption result
   arrives. Replacement events whose
   original is missing are exposed as unresolved edit relations, not as ordinary
   standalone messages. Timeline-side edit aggregation itself comes from the
   SDK — edits arrive as diffs on the original item (rule 1); the obligations
   above bind the runtime's projection and the search pipeline, which keeps its
   own pending-edit relations, and are not a reimplementation of SDK
   aggregation.
5. **Pagination is stateful, directional, and observable.** Every timeline
   exposes per-direction pagination state events: `Idle`, `Paginating`,
   `EndReached` (timeline start/end hit), `Failed(kind)`. The UI uses these
   to drive spinners and to suppress duplicate pagination requests while one
   is in flight. Backward pagination is valid on every timeline kind; forward
   pagination is valid only on non-live (`Focused`) timelines — on live
   timelines the forward edge comes from sync. The runtime relays the SDK's
   pagination status; reaching the start of history must be surfaced, or the
   UI will paginate forever.
6. **Timelines are addressed by `TimelineKey`, not bare room IDs.** A
   `TimelineKey` identifies a room live timeline, a thread timeline, or an
   event-focused timeline (`TimelineKind`). Subscribe, unsubscribe, paginate,
   send, edit, and redact all take a `TimelineKey`, so threads paginate and operate
   identically to rooms.
7. **Subscriptions have explicit lifecycles.** Every subscribe has a matching
   unsubscribe command. Unsubscribing (or account shutdown) drops the SDK
   timeline handle, which cancels its presentation/background tasks, but it
   does not cancel an already accepted send or discard its manager-owned
   terminal correlation. After committed selection of another Room, the Rust
   manager retires the previous Room's history when accepted timeline and
   read work has settled. The room's Sliding Sync subscription and persisted
   SDK history retain their account-session lifetime. Reselecting a retired
   Room builds a fresh generation from the SDK cache. See the
   [retirement rules](state-machine.md#cold-room-history-release).
8. **Sends use the account-owned SDK room send queue.** Local echo, offline
   persistence, strict FIFO retry, retry-after-reconnect, and remote-echo
   matching come from the SDK send queue. Core resolves the explicit account
   and joined room independently of display subscriptions; an existing timeline
   is only an optional cache for reply metadata. No send selects a room or
   builds a presentation timeline. The Rust runtime owns the product state
   projection. Direct `SendText`/`SendReply` operations never acquire, clear,
   or settle a GUI composer; GUI submissions retain their draft lease contract.
   `TimelineManager` supervises every accepted text, reply, and
   media enqueue future, observes client-global queue terminals, and preserves
   request/submission correlation across timeline unsubscribe and actor
   replacement. Per-timeline actors own only the presentation subscription and
   guarded queue handles. The persisted draft stays until SDK enqueue succeeds;
   that enqueue clears the submitted revision and releases the composer for the
   next message while remote delivery remains tracked. Recoverable room-queue
   errors schedule bounded automatic re-enablement.
   The presentation handles expose:
   `TimelineItem.send_state`, transaction-id keyed retry/cancel guards, and
   `RetrySend` / `CancelSend` command routing through SDK `SendHandle`s. After
   recoverable send errors, retry/cancel also re-enable the SDK room queue so
   FIFO successors are not stranded. React renders and dispatches only; it must
   not infer send legality or repair queue state locally. During ordered
   shutdown the manager gives the complete enqueue-worker set one absolute,
   count-independent five-second graceful deadline while terminal admission
   and the global observer remain live. The manager polls both workers and the
   observer during that grace period, then gives the observer one final
   non-blocking poll after worker quiescence or deadline cancellation to admit
   an already queued exact terminal. It synchronously drops the remaining
   directly-polled futures, settling their registrations before it drops the
   directly-polled terminal observer. Only then does it stop
   presentation actors and drain terminal ingress. An
   unexpected manager drop first closes terminal admission, synchronously drops
   every remaining enqueue future, and then drops the terminal observer. `Transaction`
   timeline identities are stable local-echo keys only; visible failed/sending
   state comes from `TimelineItem.send_state`. The runtime does not serialize
   sends behind a command loop. A reply resolves its target's sender and thread
   root from the displayed timeline when that holds the event, and otherwise
   from one bounded exact-event read whose cache hit needs no request; the
   resolved root decides whether the reply belongs to a thread, matching the
   thread composer. A target neither source resolves keeps the plain
   `m.in_reply_to` relation instead of a failed send or an invented thread, and
   the resolved sender is mentioned as a displayed reply's is. Plain thread
   messages use their known root as the fallback relation.
   `RequestId` completion is connection-scoped: after process restart the SDK's
   persisted queue/local echo converges the product projection, but the new
   runtime does not replay completion for a dead connection. Durable
   cross-process submission settlement would require a separate encrypted,
   body-free outbox journal and is not part of this contract.
9. **Foreground navigation is value-driven, not mailbox-ordered.** A committed
   room selection emits its sole public `IntentLifecycle` terminal immediately
   after reducer commit. AppActor then admits an account-stable, generation-
   ordered latest-desired projection through a bounded wake channel that the
   timeline manager polls ahead of ordinary completions and background work.
   Request IDs remain correlation values, not ordering values. Old-room
   pagination, link-preview, gap-repair, live-tail, persistence, and read-state
   cleanup are not prerequisites for the terminal or cached target replay.
   Timeline actor cancel/start/begin operations use a distinct control lane;
   invalidated generations make late acknowledgements and completions inert,
   and every acknowledgement wait uses one absolute deadline.
10. **Sync uses one Element X-compatible Simplified Sliding Sync engine.**
   `SyncService` is the sole authoritative sync owner and owns the single
   `RoomListService` used by `RoomActor`; no backend selection, forced mode, or
   fallback sync path is part of the product. Session admission may check the
   homeserver's advertised Simplified Sliding Sync support and fail closed when
   it is unsupported; this compatibility check starts no sync owner and never
   selects an alternative backend. Room-list and invite projections come from
   the sole service and the SDK's committed room state, while
   `CoreCommand`/`CoreEvent` and snapshot contracts remain unchanged. A one-shot
   sync operation remains a QA/debug tool only, not the product continuous-sync
   path. Room-list bootstrap readiness and replacement are generation-fenced,
   and invite projection remains Rust-owned in `AppState.invites` rather than
   React-local state.
11. **Backpressure is defined, not accidental.** The event channel policy is
    explicit: versioned state snapshots are latest-wins (watch semantics),
    runtime state changes emit at most one `StateDelta` per batch, and
    discrete events use bounded channels with a defined recovery path (drop +
    full versioned snapshot and timeline replay). A slow, missing, stale, or
    unmounted UI must not stall Core product progress or grow memory without
    bound. A command batch handles at most 32 commands before returning to the
    actor's event selection. The limit is checked before dequeuing the next
    envelope; FIFO order, intermediate intent commit points and ordered shutdown
    barriers remain intact. This is a command-count bound, not a handler-latency
    guarantee.
12. **SDK handles are dropped inside a Tokio runtime context.** Store-backed
    SDK clients panic (`deadpool-runtime`) when dropped outside one. Shutdown
    paths and QA binaries must respect this.
13. **Shutdown is ordered**: stop accepting commands → stop timeline
    subscriptions → stop search queues → stop sync → persist session state →
    drop SDK handles → (on logout/removal) clear credentials and stores →
    publish the final versioned snapshot / state delta.
14. **Room-scoped outbound signals use owner-polled lanes, not actor mailbox
    awaits.** A `TimelineActor` mailbox handler must not await outbound HTTP.
    Work that needs a remote result is admitted to a session/manager-owned
    operation lane, returns immediately, and is settled from the typed
    completion that owner polls. `Room::typing_notice` is the first case:
    `crates/koushi-core/src/timeline/read_state.rs` awaited the HTTP call
    inline, so pending-send publication and diff batches queued behind it
    (#1481). Sends, adds of reactions, and redactions enqueue through the SDK
    send queue and return after local echo, and receipt/fully-read operations
    already use manager-owned read workers. Editing, redacting, and reaction
    changes use the session-owned mutation execution lane below (#1482), so
    remote reaction removal and edit preparation cannot block presentation.
    - Typing notices are room-scoped, not timeline-scoped. One lane owns them
      per room, shared by the room, thread, and focused views of that room, and
      admission does not require a subscribed `TimelineActor`. Admission rejects
      a key whose account is not the owning session's account, and the
      session-wide set of rooms with unsettled notices is bounded by
      `TYPING_LANE_MAX_ROOMS`.
    - Each room has at most one in-flight typing request plus a bounded FIFO of
      at most `TYPING_LANE_QUEUE_CAPACITY` admitted requests. Submission order
      equals admission order per room, so a newer request can never be
      submitted before an older one; rooms do not order each other. A request
      beyond the bound settles with a correlated
      `OperationFailed { QueueOverflow }`; work is never silently dropped or
      admitted without a terminal.
    - One absolute `TYPING_LANE_TIMEOUT` bounds each request. The SDK's own
      typing throttle and HTTP retry stay authoritative; the lane adds no
      second debounce, retry, or expiry state machine.
    - Every admitted request settles exactly once with `TypingSet { request_id,
      key, is_typing }` on success or a correlated `OperationFailed` otherwise.
      A completion that does not match the room's active request is inert, so a
      duplicate or retired completion cannot settle a newer request. Owner
      shutdown and owner drop cancel the lane's tasks and settle every
      admitted-but-unsettled request, so no completion outlives its owner and
      no stale completion mutates later state.
    - Diagnostics record a private-data-free operation kind, an opaque local
      correlation, queue wait, operation duration, and outcome, and distinguish
      lane admission, submission, and completion; distinguishing renderer
      receipt is deferred to the follow-up below. They never log
      Matrix room/user/event ids, message content, or raw SDK errors.

### Desktop Window Model

The product runtime is single-window for now. The native shell creates and
restores one Tauri webview window labelled `main`, and one process-wide
`CoreRuntime` owns command dispatch, event forwarding, QA title state, and
window-state persistence. Opening additional product windows is out of scope
until a later explicit design defines per-window navigation, timeline
subscriptions, QA title ownership, persisted geometry, and shutdown behavior.
Secondary OS dialogs or system prompts do not change this product-window
contract.

### Desktop Window Lifecycle And Tray

The tray (system tray on Linux, notification area on Windows, status item on
macOS) is a platform capability owned by the Tauri adapter. The adapter attempts
to create exactly one process-wide tray icon during `setup`, and the outcome is
recorded so it can be resolved truthfully into
`NativeAttentionCapabilities.tray`. Tray creation is best-effort: a desktop
environment without a status-notifier host is a NORMAL outcome, the adapter
records the failure as a diagnostic, reports the capability as unavailable, and
the app must still run as an ordinary windowed application. The Linux tray uses
the StatusNotifierItem protocol, served by the adapter itself through ksni
rather than by Tauri's tray, which builds
even when no host can display it, so on Linux the tray is available only while
the session's StatusNotifierWatcher reports a registered host
(`IsStatusNotifierHostRegistered`); the adapter asks at startup and again at
every close request. A primary click on the tray icon shows the `main` window;
the menu opens on the secondary click. On Wayland the window comes to the front
only with the XDG activation token the host sends with the click or menu item;
Tauri 2.13's tray drops it, which is why Linux serves its own tray and hands
the token to GDK before showing the window. The tray carries no
Matrix data — only a static tooltip and two commands, Show and Quit — so it is
not an attention rendering surface and must not display room labels, counts, or
message content. Its Show and Quit labels are catalog message ids that ride the
native app-menu label round trip, so they follow the app language like the app
menu does.

Close-to-hide is the default window-close behavior on all three desktop
platforms. Requesting a window close hides the `main` window instead of
destroying it, after the same window-state persistence that a real close
performs. macOS keeps the hide unconditional, per platform convention, because
the application stays alive in the Dock with no window. On Linux and Windows the
behavior is gated by the Rust-owned persisted setting
`SettingsValues.window.close_to_tray` (default `true`) and additionally requires
that the tray icon is available: hiding the only window with no tray and no dock
presence would leave the process unreachable, so when the setting is off or the
tray is unavailable the close proceeds and destroys the window. React must not
own this decision; it may only render the setting toggle and dispatch a settings
patch.

`AppCommand::Shutdown` is submitted exactly once as part of process exit, and
one barrier owns it for every path. App-menu Quit and tray Quit request
application exit; the adapter intercepts the exit request, submits
`AppCommand::Shutdown`, awaits it, and only then lets the process exit. A second
exit request while shutdown is in flight is held, and the one re-delivered after
shutdown completes proceeds immediately, so a hidden product window quits
cleanly. Window destruction (an unavoidable close, or close-to-hide disabled)
means the process is ending either way, so it enters the same barrier rather
than submitting its own shutdown: whichever of the destroy path and the exit
request that follows it claims the barrier first is the single submitter, and it
is also the one that finally exits the process. The exit request's code is not
inspected — a last-window-closed request and an explicit `exit(0)` are handled
identically — and the awaited submit is bounded by the adapter's core-command
submit timeout with its error ignored, so a wedged core can never leave the exit
held forever.

### Desktop Application Updates

Desktop application updates are a platform-adapter lifecycle, separate from
Matrix/Core state. Persisted policy is Rust-owned
`SettingsValues.updates.auto_check` and
`SettingsValues.updates.include_prereleases`; the Tauri adapter owns the updater plugin,
the current check/download/install state, and the verified pending artifact.
React renders the typed adapter projection and dispatches only the settings,
download, or restart-to-install intent. It must not fetch manifests, compare
versions, verify signatures, retain update bytes, or replace an application.

The projection is platform-neutral (`unsupported`, `idle`, `up_to_date`,
`checking`, `available`, `downloading`, `ready`, `failed`, or `installing`).
macOS arm64 is install-capable. Windows builds with an embedded updater public
key use signed NSIS updates whose signature names the announced version; builds
without it check public GitHub Releases and expose a notification-only release
URL. Windows installation atomically
transfers the verified artifact to the shutdown coordinator, stops and joins
the updater, then requires successful Core shutdown before invoking Tauri's
installer. Tauri terminates the process after launching NSIS; NSIS owns relaunch.
Core shutdown failure or timeout suppresses installation. An installer failure
after Core shutdown produces a coarse diagnostic and ordinary exit, requiring
manual reopening. Linux remains `unsupported` until a separate
change provides an install backend; normal installer builds must not require
the macOS updater signing secret.

When automatic checks are enabled, the adapter checks after startup and at most
once per 24-hour interval, and checks once when the setting changes from off to
on, unless an undownloaded candidate is already presented, which it preserves
rather than discarding. A manual check is available directly from **Koushi → Check for Updates…**
regardless of `auto_check`, including before sign-in. It opens one application-level
update dialog, separate from account settings and contextual panes. That same
dialog shows automatic discoveries, update policy controls, and explicit download
and restart actions; Display settings and a second native confirmation are not
alternate update owners. It reports `up_to_date` when the selected feeds have no newer
candidate. When pre-releases are enabled, the adapter checks both stable and
pre-release feeds and selects the greatest SemVer candidate. Checks, downloads, signature verification, and failures are non-blocking and
must not delay Core startup, login, or ordinary application use. The Tauri
updater plugin performs version comparison, download, signature verification,
and installation. A detected release becomes `available` and is presented to
the user for confirmation before any bytes are downloaded. A verified download
becomes `ready`; installation and relaunch occur only after an explicit user
action so in-progress composer work is not discarded. Public failure state is coarse and never includes response
bodies, release URLs, local paths, signatures, key material, or raw library
errors.

An existing, undownloaded `available` candidate never freezes discovery: the
next manual or scheduled check queries the feeds again and replaces the offer
with the newest eligible release. Replacing an offer advances the candidate
generation and clears its pending artifact, so a stale dialog cannot authorize
the replacement. A refresh that fails with a transient feed/network error
instead retains the previous offer, keeps it downloadable under the refreshed
generation, and reports the failure through the candidate's `check_failed`
flag; an eligible feed response that legitimately carries no release withdraws
the retained offer. Closing the dialog, pressing Escape, choosing deferral, or
leaving the offer unanswered is temporary dismissal, not a decision: the next
fresh offer generation presents it again. The only explicit opt-out is
**Ignore this version**, which records that exact version for the rest of the
process and suppresses its automatic reminders while background checks
continue; a newer eligible release is still announced, and a manual check
still reports the ignored version. An ignore request is honored only for the
version currently offered, so a stale request cannot overwrite the live
decision. The `available` projection carries the `ignored` and `check_failed`
flags for the renderer.

The updater separates a platform-neutral engine from install backends. The
engine (`crates/koushi-updates`: projection, policy watermarks, lifecycle transitions,
operation generations, the owner loop and 24-hour scheduling, shutdown and
restart coordination) and the channel policy (feed selection and
greatest-SemVer choice) compile on every desktop target and are tested on Linux
CI with a fake backend. A backend supplies only capability, feed access and
signature verification, artifact installation, and the native relaunch
request, behind the `Backend` trait. The `koushi_updater_backend` cfg, set by
the desktop `build.rs`, marks targets that ship an update backend: macOS is
install-capable and Windows capability depends on its embedded public key. Linux compiles
against an uninhabited placeholder, so it reports `unsupported` and never
starts update work. A future Linux backend implements the same trait and
enables that cfg. It reuses the engine unchanged and must first settle which
distribution formats it owns.

`unsupported` carries a reason: `build` (no install backend or no updater trust
material in this build) or `package_managed`. The packager opt-out (#1063) is a
runtime capability check because a repackaged binary is byte-identical to the
upstream package: on Linux, when the marker file
`/usr/share/koushi-desktop/package-managed` exists (contents ignored), the
initial state is `unsupported` with reason `package_managed` regardless of any
backend, the adapter never constructs a backend or starts the update owner, and
it therefore makes no feed request and spawns no installer or privilege
escalation (`pkexec`, `sudo`, `dpkg`, `rpm`). The marker is read once when the
update adapter is created. React renders the reason through the message catalog;
other targets do not probe a marker.

The update adapter owns one serialized lifecycle and one cancellable worker.
Generation-fenced completions and candidate-specific download approval prevent
overlapping triggers or channel changes from substituting an unapproved release.
On macOS, successful installation requests an ordinary graceful shutdown first: join the
updater worker, settle Core shutdown, and only then hand the native relaunch to
the relaunch handoff. Core exposes an event-based, cancellation-safe shutdown completion after its
account and lifecycle cleanup. A failed/timed-out Core shutdown forces an
explicitly diagnosed ordinary exit, suppressing relaunch; the bounded Core wait
starts only after any active native installer has settled on macOS. On Windows,
the Core deadline applies before native installation starts.

The macOS replacement launch follows the old OS process's exit, not Core
cleanup. Settling the barrier is not the same as this process having exited:
launching the bundle while the old instance is still alive makes macOS give the
replacement a second, unpinned Dock tile (tauri#16449). A bundled macOS build
therefore never calls Tauri's own relaunch. It starts a detached helper and then
exits ordinarily through the same barrier. The helper is this same binary
re-executed in helper mode, in its own process group with null stdio, so it
outlives the exiting process instead of sharing its group and open streams
(tauri#15783). It waits for the old PID to disappear and then launches the
bundle exactly once through LaunchServices (`open -n <bundle> --args …`), which
keeps launchd as the owner of the replacement process. Bundle path and
forwarded arguments travel as separate argv entries between the application,
the helper, and `open`; nothing is joined into a command line, and no path or
argv content is logged. That argv layout is a cross-version protocol, because
the *next* installed build parses it rather than the one that wrote it, so it
may not be renamed or reshaped silently. The wait is bounded by a fixed
deadline with an injected poll interval. Expiring that deadline abandons the
relaunch and exits instead of degrading into the concurrent launch this exists
to prevent, leaving the user to reopen the application manually.

A helper-spawn, timeout, or launch failure records one coarse
`desktop.lifecycle` / `relaunch_failed` diagnostic with a reason token, and also
writes that same reason token as one line to the macOS unified log (via
`logger`, tag `koushi`), because the diagnostic ring dies with the process that
recorded it and the helper has no UI and null stdio. The line carries the
reason token only: no bundle path, no argv, no raw error. Unbundled
(`tauri dev`) and non-macOS builds keep Tauri's own relaunch, so ordinary Quit,
duplicate restart requests, and a failed or timed-out Core shutdown behave
exactly as before.
The correction applies to restarts initiated by a fixed build; an update *into*
that build still runs the previous build's restart code. A handoff requires the
installed build to carry helper mode, which the updater always satisfies because
it installs only newer builds. The native client that takes this one's place
answers the same call: its official bundle keeps the program name
`koushi-desktop`, and `koushi_updates::native::relaunch_for_predecessor` is the
helper mode.

A release may be for some systems only. A feed without an entry for the running
system offers nothing and is no failure, so the other feed still counts, and a
notification-only client passes over releases without a package for its system.

Process lifecycle had no headless coverage before #1864: the restart-barrier
tests pinned the updater/Core ordering only, so a concurrent replacement launch
could not fail any test. Replacement-launch ordering is now gated by the
`macOS relaunch handoff tests` step of the `macos-cargo-check` job (#1896),
which runs `relaunch::` and `restart_barrier_tests::` in the desktop crate's own
lib suite; before #1896 that job selected only `process_memory` and `mcp::`. The
step also fails when a rename makes its filters select nothing, because libtest
is green on an empty selection.

The platform-neutral tests drive an injected launcher, an injected liveness
probe, and an injected poll interval: the launcher is never called while the
old process is alive, runs exactly once after it exits (against a real child
process standing in for the old instance), does not run when the deadline
expires, receives path and arguments as single argv entries including spaces
and shell metacharacters (that test also pins the cross-version helper argv
shape), writes one durable reason-token line for a helper-side failure, and a
failed spawn or launch produces the coarse diagnostic instead of a concurrent
relaunch; only an unbundled handoff keeps Tauri's own relaunch, so a failed one
can never fall back to the overlapping launch. The macOS-only tests spawn the
real helper and run the real helper-mode exit handling against stub executables
in a temp directory: the helper lands in its own process group, and its standard
output and error are `/dev/null` rather than this process's streams. The argv
`open` would receive, and the exit code and reason token helper mode returns,
are checked through injected `open` and log seams, so no test runs the real
`/usr/bin/open`, `/usr/bin/logger` or LaunchServices.
`restart_barrier_tests` still pin that a failed or timed-out Core shutdown
suppresses the relaunch. Native bundled-app Dock confirmation remains a manual
check and is not part of that gate.

### Desktop Viewport Synchronization

Live desktop viewport synchronization is Rust-owned at the Tauri adapter
boundary. On macOS, the WKWebView parent NSView bounds are the native authority;
the WKWebView frame is measured and, when needed, repaired to those bounds in one
main-thread measure/decide/apply block. The adapter never resizes the native
window in response to display density or panel presentation, and React never
stores expected geometry or owns a retry/timer state machine.

React may submit one finite, typed observation after a committed density render
or browser resize. The Rust receipt carries an in-memory monotonic generation,
the repair decision, final post-repair native origin/size alignment, and
separate JavaScript-viewport and root/body alignment booleans. Other platforms
report unsupported without speculative native repair. The receipt is the only
source for the optional private-data-free QA viewport title tokens; QA mode is
off for normal title semantics.

### Desktop Attention Surfaces

Desktop notifications, dock/taskbar badges, and unread window-title hints are
derived interaction surfaces. They do not own Matrix behavior and must be
computed from the same serializable `AppState` projection used by the UI.
Core/state may expose a notification decision surface, but it contains only
allowed UI metadata: a safe room display label, notification kind
(`mention`, `dm`, or `message`), unread notification/highlight counts, and the
coarse unread total. It must not contain message bodies, sender identifiers,
room IDs, event IDs, transaction IDs, raw SDK errors, or secrets.
The safe room label is the Rust-projected `RoomSummary.display_label`; alias or
profile relabeling refreshes that candidate label inside the reducer without
serializing room identity in the native attention candidate.

Which alert of which account becomes a banner or a sound, only once and with one
sound cooldown for the whole application, is decided by
`koushi_core::attention_delivery`; the selected account's first trigger in the
shipped webview still goes through its existing effect. A desktop shell supplies
its platform and performs the result.

The Tauri adapter maps that transport-neutral surface to platform capabilities
such as OS notifications, badge counts, and window-title updates. Private-data-free
QA title tokens may expose only aggregate values such as `unread=N`, `badge=N`,
and `notify=<kind|none>`.

OS notification text and navigation targets are a separate, dedicated contract
rather than extra fields on the aggregate candidate. The current room-list
projection supplies a room target only: its unread count cannot identify the
triggering event, and its `latest_event` may be a different message. The
notification therefore leaves event and thread identifiers empty and a click
opens the room. Exact message navigation requires an SDK notification
observation carrying the triggering event through Rust state and the desktop
adapter; a room-list event must not be substituted by inference. The resulting
`NativeAttentionState.notification` is never serialized: it is `serde(skip)`,
and only the Rust desktop adapter reads it from live `AppState`.

The message-preview policy is device-local and OFF by default (#994, #1054),
as engineering rule 9 requires for OS notifications: until the user opts in,
the banner carries counts only.
`SettingsValues.notifications.message_previews` is Rust-owned and persisted; a
settings file without the field loads as OFF rather than failing the load.
Settings schema version 2 resets the field to OFF once for version-0 and
version-1 files, because those persisted the retired ON default and cannot
distinguish it from an explicit opt-in. While it is OFF no message content
leaves Rust. While it is ON, a live unread observation may use the latest
event's sanitized plain-text preview only when the projection verifies that
the event changed with that unread rise; otherwise it uses the count body.
The preview is bounded in length with whitespace collapsed. While it is ON and
the preview is verified, the banner text also names the sender of that same
event, reading `{sender}: {preview}` for a room; a direct message omits the
prefix because its room label already is the partner.
The same verified event may add its sender's avatar to the payload as an opaque
renderable-thumbnail cache reference, and only when that thumbnail is already
cached: a banner never starts a media download and never writes an avatar file.
Neither the label nor the reference appears while the switch is OFF, so the
default surface stays at engineering rule 9's minimum, and with the switch OFF
the banner carries counts only (#1907).
A verified preview
still does not identify an exact navigation target, so a click opens the room.
The payload follows the same mute, session,
initial-sync/backfill, self-event, focus, and dedup suppression as the candidate,
and `NativeAttentionSummary` stays free of message bodies, room ids, event ids,
and user ids. The one derived token it carries is the alert's own room handle
(`alert_room`, #1818): an unkeyed digest compared only with itself, so a restored
summary can recognize a relabel of the alert it published. The webview dedupes on
`alert_id` alone and never reads it.

The desktop notification adapter is the only owner of the platform banner. It
honors `SettingsValues.notifications.desktop_notifications` (app notifications
OFF raises no banner). Linux uses `notify-rust` with an explicit freedesktop
`default` action, names the app through `appname` and the installed
`desktop-entry` so the banner header shows Koushi's own icon, name, and receive
time instead of a generic caller, marks the category `im.received`, escapes
`&`, `<`, and `>` in the body because servers render markup there, and inlines
an available avatar as `image-data` so no image file and no media URL reaches
the OS. It shows each banner under an id derived from the room, so a newer
message in the same room replaces that room's banner instead of stacking a
second one: one entry per chat (#1975). The notification server keys replacement
on the id it already holds, and that id is the room id hashed with a per-process
key, so it cannot be read back as a room identifier; a banner left behind by a
previous run is therefore not the one a new message replaces. Windows uses its
typed default-click response and the installed application's AppUserModelID, and
carries the payload text without a platform image. Neither relies on the desktop
`tauri-plugin-notification` click path. macOS uses the bundled app's
`UNUserNotificationCenter` through `mac-usernotifications`, with asynchronous
responses and bounded, cancellable activation lifetimes; the deprecated
`NSUserNotificationCenter` waiter path is retired. Only the default body click
activates; dismissal and other actions do not navigate. A notification request
accepted for dispatch does not prove the OS displayed it; asynchronous send
errors produce `show_failed`. The explicit Desktop notifications switch requests
macOS authorization when enabled; passive dispatch checks existing authorization
without prompting. The request asks for banners, sounds and badges together
(#2095): macOS offers the *Badge application icon* switch, and honours the Dock
badge the adapter sets, only for an app that requested the badge option. Because
the switch is a persisted preference and the OS grant
is separate, the adapter also reports the grant itself
(`authorized`, `provisional`, `ephemeral`, `denied`, `not_determined`,
`unsupported`, `unavailable`; an unbundled dev build reports `unavailable`) and
can open the OS notification settings page. Each request and each grant read
records what was requested and the OS's `badge_setting`
(`enabled`, `disabled`, `not_supported`, `unknown`), so a missing Dock badge can
be told apart from a missing grant. When the switch was already ON at
launch — the migrated-install case — and the OS has still not decided, the
webview asks once per launch and re-reads the answer; it never repeats that ask
per render, mount, or account switch, and does not ask where the OS cannot
answer (`unsupported`, `unavailable`). An install that is already granted is
asked once per launch as well, while the Desktop notifications switch is on,
because a grant made before the badge option existed would otherwise never gain
it. macOS prompts at most once per install,
so a denial is never retried: Settings shows the switch's stored value plus the
missing grant and an Open System Settings action, and the persisted value is
never rewritten. Clearing read attention targets only the owning account and
waits until each submitted banner is at least five seconds old. Clicks remain usable
during that interval. Newer notifications are excluded from an earlier clear.
Session loss or notification/preview privacy disablement removes that account's
notifications immediately and invalidates their activation tasks. Badge visibility
and aggregate badge totals never determine whether a notification is cleared. A completed click
restores the main window, re-checks the
account fence captured when the banner was shown, and publishes the target.
A click that arrives after logout, an account switch, or a session change is
dropped instead of navigating into the wrong session.

The webview presents that target through the existing flows: a thread reply opens
the thread panel with the reply pinned, a plain event navigates with
`EventNavigationSource::Notification`, and a target without an event opens the
room. Notification navigation uses the failing missing-target policy, so an
unavailable target explains itself in the existing navigation failure surface
while the room is already selected; deletion, leaving the room, and unloaded
history therefore never leave the user in an unrelated room.

The webview holds a click pending until the owning tab publishes a ready
snapshot whose `account_tab_id` still matches that tab, then opens the target
once. A room, Space, or account tab the user selects is newer than a click still
waiting for that snapshot, so the pending activation is retired instead of
letting a later snapshot navigate away from the selection (#1953). Every command
the activation issues names the `native_notification` navigation origin, and
carries the Rust-minted `activation_id` — a process-local ordinal, never an
account, room, or event — that joins the click's receipt to the navigation it
caused.

Activation is local to the running application. A notification shown by a
terminated app no longer has a waiter, so clicking it only relaunches Koushi;
the app does not navigate. That limitation is the supported behavior and is
stated here instead of being implied to work, and it remains an unverified
platform behavior until the macOS smoke lane covers a terminated-app click.

Server room notification preferences enter through the SDK room-list snapshot
and a generation-fenced Rust reducer observation. Cached `m.push_rules` is the
source of cross-client mute state; unavailable data preserves existing policy.
Local writes fence stale cached policies through HTTP settlement. A bounded direct
server read reconciles the settled room mode; fresh push-rule sync observations
release completed-write fences even when another client supersedes the requested
mode. Failed writes release their fence. Neither a cache refresh nor HTTP success
alone proves the requested policy is present in server push rules.
Settings-only refreshes are silent, and pending room-setting commands reconcile
after settlement. The existing `All` command retains its default-rule semantics.

Native attention is Rust-owned candidate data plus a platform capability
profile. The core decides whether a room, thread, mention, focus change, or
read-marker transition creates, suppresses, updates, or clears an attention
candidate. The adapter may only map that private-data-minimized candidate to
macOS, Windows, Linux, or no-op capabilities; React must not branch on platform
notification semantics or synthesize badge/window-title state locally.
Persistent title, badge, overlay, tray, and clear hooks follow the Rust-owned
snapshot. `native_attention_capabilities_for_platform` is the platform-static
baseline only: capabilities that are decided by the platform alone are resolved
there, and capabilities that depend on a runtime attempt are left `Unknown` for
the adapter to overwrite before the snapshot reaches React. `tray` is such a
capability — its value is whatever the adapter observed when it tried to create
the tray icon, applied in the DTO projection alongside the process-wide display
platform, so React never sees a claimed tray that does not exist. Sound and dock/taskbar
attention requests are candidate-scoped transient effects, so
they run only for a Rust-owned notification candidate and not for every later
snapshot that still contains unread state. Until a native Core-owned
notification dispatcher replaces the webview/window sound port,
`createDesktopCandidateSoundDispatcher` is the explicit platform-mechanics
exception: it may retain candidate-dispatch, three-second cooldown and one in-flight
call state, but receives Rust-owned candidate/capability/settings facts and
must not classify Matrix attention or carry identifiers/content.
Redacted events contribute no unread, notification, or mention count, even if
cached push actions predate their redaction. They remain usable as receipt
boundaries. This does not suppress valid push actions on non-redacted edits,
reactions, or state events.
Pane-level thread attention is also Rust-owned: `AppState.thread_attention`
tracks the open thread's notification, highlight, and live-event marker counts
and reaches React only through the Tauri/TypeScript DTO.
User notification preferences are the same boundary: `SettingsValues.notifications`
is the Rust-owned persisted source of truth, and legacy settings files backfill
the default policy before any GUI reads the snapshot.
Account-level notification settings (#981) are server-owned and shared with
every Matrix client on the account, so they are a separate Rust slice,
`AppState.account_notifications`, never folded into `SettingsValues`. The
device-local app switch (`desktop_notifications`) gates only this device's
banners; server email delivery is a `kind: email` pusher and is independent of it.
All notification preferences are account-owned on this device: OS banners, message
previews, sound, badge participation, and external delivery destinations and conditions.
Account Settings → Notifications is their only editor; App Settings has no notification
category. The OS badge is the sum of the contributions of accounts whose badges are on.
No notification edit or credential operation may affect another account.

The device-local notification delivery (#1427, #1460) is a second, account-scoped
route, "Sent from this device": a list of destinations the user configures (the
Resend API, a generic SMTP relay including the iCloud, Gmail and QQ Mail presets,
and WeChat through ServerChan Turbo), each with its own targets, content mode and
consent, and timing, and no enable switch. It reads the same unread/mention
projection as the badge after each destination's dwell, sends only while the app
runs, keeps every sink secret in the credential store under its full Matrix session identity
and sink ID, and never in `SettingsValues`
(state-machine.md, "Local Notification Delivery"). Settings present three routes:
OS notifications, Sent from this device, and Homeserver notifications.
The four ON/OFF categories are projections of standard predefined push rules
read from `GET /pushrules/`; email targets are validated email 3PIDs plus
`GET /pushers`. The AccountActor owns every read and write through
`koushi-sdk::account_notifications`, the 3PID client secret/session id and the
UIA continuation; loads are read-only, writes happen only for an explicit
toggle and touch only rules not already in the requested state, and every
completion carries an authoritative post-write re-read. React renders that
snapshot and dispatches `AccountCommand::AccountNotifications`; it never
decides ON/OFF, email target, or verification state. Server-side push rules
cannot see mentions inside encrypted events, so the snapshot also carries the
MSC4028 `encrypted_event_push` fact and the UI states the encrypted-room
limitation of Group OFF (state-machine.md, "Account Notification Settings").
Contact security details in User info (#1024) are Rust-owned
`AppState.contact_security`: the AccountActor retrieves one contact's device
keys and identity through `koushi-sdk::contact_security` (a fresh
`/keys/query`, then SDK store reads refreshed from the device/identity
streams) and projects two separate facts, owner confirmation of the
contact's devices and your verification of the contact. Loading the details
is read-only with respect to trust and send policy; the slice is fenced by
contact and request id and never carries device ids or keys. React
dispatches the load/close commands, plus `RequestVerification` from the
Verify user confirmation step (which starts the shared SAS verification
flow), and renders the snapshot (state-machine.md, "Contact Security
Details").
Message formatting is also projected before it reaches React:
`TimelineItem.formatted` is sanitized in Rust from Matrix `formatted_body` and
carries sanitized HTML plus plain-text/code-block metadata. Message type
display (`text`, `emote`, `notice`) and spoiler spans are projected in Rust on
`TimelineItem.message_kind` / `TimelineItem.spoiler_spans`. React must not
render unsanitized server HTML or own Matrix HTML sanitizer policy. TimelineView
may only adapt that DTO into rendered nodes, copy-code controls, spoiler reveal
state, search highlights, and CSS driven by `SettingsValues.display.code_block_wrap`.
Composer drafts are also Rust-owned product state. The reducer keeps a keyed
per-room and per-thread draft store outside transient pane state and hydrates
only the active composer into the snapshot; React may render and dispatch typed
draft changes, but it must not own cross-room or cross-thread draft survival.
The backing draft store is not sent to the webview because unsent message
content for non-visible rooms should not be exposed as snapshot data.
`koushi-core` persists that store as account-scoped encrypted local data
derived from the local unlock secret through a dedicated HKDF domain. Persistence
is debounced and size-bounded; empty stores remove the encrypted draft file.
Tauri exposes only typed draft commands (`set_composer_draft`,
`set_thread_composer_draft`) and the active composer snapshot. Every main-room
or `(room, thread-root)` target carries a monotonic causal draft revision.
`ComposerDraftRevision` is a checked `u128` in Rust and an opaque canonical
decimal string on every snapshot, Tauri, and IPC boundary. JavaScript
`number` conversion, wrapping, and saturation are forbidden.
Draft writes apply only above the stored revision. An accepted plain or reply
send, or a scheduled send, advances and persists an empty-draft revision
tombstone when the accepted submission is still current. A prepared-upload
(staged-attachment) send settles the same revision, LRU, and tombstone accounting
without consuming the store entry, so text typed before pasting an attachment
survives the send (#1130; state-machine.md and state-ownership.md describe the
same contract). The matching seed goes the other way: a single attachment staged
into a target that had none starts with the captured composer document as its
caption (#1194), so text and file go out as one message without the user copying
it by hand. When that caption is still the submitted draft text and it is the only
attachment, the accepted send consumes the draft with the ordinary clear (#1204);
any other prepared send keeps the text.
If newer input was already persisted, acceptance preserves that content while
rolling it forward to the advanced revision. Delayed pre-acceptance commands,
responses, or projections therefore cannot restore sent content or erase the
next draft. The webview reserves that acceptance fence before awaiting IPC;
immediate next input receives a newer revision and survives either completion
ordering. Main-room and thread debounce timers are target-keyed so switching
composers cannot cancel another target's pending persistence. Draft writes and
every operation that can accept a draft capture the active account owner
(homeserver, user, and device). Account transitions cancel pending timers,
discard late webview completions, and Tauri, AppActor, and AccountActor
revalidate that owner against the ready session before routing or reducing the
operation. The AccountActor check is the ordered final barrier after any
account-switch message already queued in its mailbox.
Thus an already-fired write, send, schedule, or upload from one account cannot
enter another account's state even when both accounts contain the same room
identifier. Correlated plain/reply
submission outcomes are acceptance evidence even after the target
leaves the active pane. Scheduled and prepared-upload commands instead wait
for the keyed Rust backing-store revision to advance and return that accepted
revision alongside the latest snapshot; an enqueue acknowledgement or
active-pane snapshot alone is not causal proof. Acceptance also advances a
Rust-owned target-local `last_accepted_clear_revision` only when an accepted
operation actually clears current content. React includes that token in the
active IME synchronization key; ordinary persistence and accepted preservation
of newer input do not change it. This makes the empty Rust projection
an authoritative reset even when the composition-owned textarea has not yet
observed an acknowledgement of the sent local value; ordinary stale snapshots
continue to be ignored. Legacy encrypted draft payloads backfill revision zero.

Revision history is bounded by lifecycle, not lexical target order. Non-empty,
active, debounce/IPC/submission/schedule/upload-pending, command-pending,
and touch-leased targets are protected. Only empty, inactive, zero-touch-lease
targets are quiescent tombstones; main targets retain the 128 most recent
eligible quiescent tombstones and thread targets retain 256.
Activation and command leases are touch protections: an empty target leaves
the quiescent LRU and re-enters newest when the touch protection retires. An
ordered-store persistence hold is instead a non-touching collector guard. It
may coexist with a remembered quiescent LRU position, blocks victim eligibility
without refreshing or removing that position, does not by itself enter the
persisted protected-empty bucket, and does not consume the eligible-quiescent
quota. A touch-protected empty target
that becomes store-pending is enqueued newest exactly once. The live bound is
non-empty and protected excess plus that fixed eligible-quiescent quota. Every
revision-bearing producer
acquires the exact account/target/renderer-generation lease before scheduling
or entering Core; lease admission/release and victim selection are serialized.
A same-key debounced replacement classifies victims with only the superseded
pending write's persistence-hold contribution removed, acquires the new holds
before swapping pending state, and leaves the prior save intact if admission
fails.
A retired generation cannot deliver a command or recreate collected state.
Diagnostics expose only counts and coarse lifecycle outcomes, never draft
bodies, Matrix identifiers, revisions, leases, paths, or raw errors.

Channel capacities are named constants, not scattered literals, and MUST be
sized for large-account (100+ room) sync bursts — never for the handful of
rooms in headless tests. A too-small core channel is invisible to CI and only
fails on real accounts:

- command inbox per runtime: `COMMAND_INBOX_CAPACITY`
- inter-actor command/message inboxes (AppActor -> Account -> Room/Timeline):
  `ACTOR_MESSAGE_QUEUE_CAPACITY`
- AppActor action-projection inbox (actors project `Vec<AppAction>` here at high
  volume during sync): `ACTION_QUEUE_CAPACITY`
- discrete core events per consumer: `EVENT_QUEUE_CAPACITY`, whose per-account
  ring allocation (capacity, rounded up to a power of two, times the slot size
  plus a documented per-slot overhead) is held under
  `EVENT_QUEUE_SLOT_BUDGET_BYTES` by a compile-time assertion. Large event
  payloads stay boxed out of the inline `CoreEvent` representation so one slot
  never inherits a whole `StateDelta` (#1150, 1-5 MiB/account slot budget for
  event buffering). Retained heap payloads beyond those slots are NOT yet
  byte-budgeted; a lagging consumer can still hold boxed payloads, and bounding
  them is an open follow-up on #1150.
- timeline diff batches per subscribed timeline: 128
- search index mutation queue: 512

Delivery discipline by payload type:

- One-shot, non-re-projected actions — navigation (`ReorderSpaces`) and
  command-result projections — MUST use reliable delivery (`send().await`),
  never a drop-on-full `try_send`. `SelectRoom` and `SelectSpace` no longer
  cross this inbox: AppActor reduces them itself through the action-batch
  commit pipeline, so a pending SDK operation or mailbox backpressure cannot
  delay local navigation (#1060). A dropped one-shot action
  is lost forever; an overflow that silently drops `SelectRoom` is the
  large-account "room selection did not complete" / blank-timeline /
  unloaded-members regression class.
- Nonblocking `try_send` is permitted ONLY when a dropped message is harmless:
  a later observation re-projects the same latest value (room-list snapshots,
  progress, typing, refresh wakes), the owning actor retains the newest pending
  payload and retries it, or `Full` falls back to a reliable path (a deferred
  `reserve().await`, or overflow followed by resubscribe). An ignored `Err` with
  none of these recoveries is prohibited, and state-critical actions never use a
  silent `try_send`. Such channels still must be sized for large-account bursts.

If a bounded event or diff queue overflows, the runtime marks that consumer or
timeline generation dirty, drops further incremental diffs for that generation,
and emits a reset/resync event once the queue can accept it. The UI then
requests or receives the latest snapshot/initial item set and resumes on the
new generation. Queue overflow must never silently lose a Matrix event while
continuing to apply later diffs as if the stream were complete.

## Timeline Viewport And Scrollback

Replacement proposal: the Timeline viewport redesign (2026-09-05) records the
single-list-engine target, upstream comparison, removal map and large-room
acceptance gates following the #837/#844 recurrence. The current
normative implementation contract below remains in force until the proposal's
feasibility gate selects an engine and this section is amended before production
replacement. The proposal does not establish a fixed recurrence or a supported
large-room capacity.

Room canonical display membership is a
finite window, not a full-prefix expansion on leaving the live edge. Cached
backward demand and near-forward-edge demand move it in bounded pages, retaining
the visible span. Core provides revision, first/last event identities and whether
the represented window reaches the canonical live end. Renderer observations echo
the revision only after those boundaries are applied. Stale observations cannot
move the window or advance read state. A historical physical bottom never enables
live follow. Both movement directions use the existing pre-layout projection
stabilization transaction. Reset/removal/replay invalidate changed boundaries.
This bounds additional canonical display membership, not canonical SDK retention,
payload bytes, media memory or process RSS. See
[implementation and verification record](../experiments/2026-10-28-bounded-timeline.md).

Timeline scrollback uses a two-layer contract: core owns Matrix ordering,
subscriptions, diffs, and pagination state; React owns render lists, viewport
measurement, and DOM anchoring.

Runtime responsibilities:

- Treat SDK timeline order and indices as a canonical, Core-internal domain.
  Initial, post-hydration and overflow-recovery subscriptions observe the raw
  retained SDK sequence before its presentation skip, matching authoritative
  `items()` snapshots. The SDK's raw-item quota must not hide messages behind
  technical state rows; Core's existing display projection alone bounds visible
  membership. This does not expand SDK retention or admit extra pagination.
  One Core-owned projection transaction applies each SDK batch exactly once,
  advances the bounded display membership/mirror, and emits only display-space
  diffs. No raw canonical SDK index crosses `TimelineEvent::ItemsUpdated`.
- Emit an initial item set followed by FIFO, `VectorDiff`-shaped display
  batches. Every numeric `PushFront`, `PushBack`, `Insert`, `Set`, `Remove`,
  `Truncate`, `Clear`, or `Reset` operation is relative to the desktop display
  sequence immediately before that operation. Applying a batch to the prior
  display must equal Core's authoritative normalized display after the batch.
- Validate emitted display operations and final convergence in release builds.
  An ambiguous or invalid incremental translation recovers with one
  authoritative display `Reset` and increments the private-data-free
  `display_projection_reset_fallbacks` counter. Ordinary focused and local
  homeserver gates require a zero counter delta; Reset is exceptional recovery,
  not a normal translation strategy.
- Emit pagination state changes with `TimelineKey`, direction, state, and
  `Option<RequestId>`: `Idle`, `Paginating`, `EndReached`, `Failed(kind)`.
- Treat a pagination command as data-complete when the SDK has produced the
  diff batch or end/failure state. The core does not wait for React rendering or
  DOM measurement, because it has no DOM.
- Provide stable item identity for every renderable item: remote event ID when
  known, transaction ID for local echo, and stable synthetic IDs for separators
  or virtual items. A remote echo replaces the local transaction identity through
  an explicit diff/update, not by changing a React key in place.
- Own timeline-navigation semantics. A subscribed room timeline actor keeps the
  current projected item order plus the current fully-read marker. React may
  report viewport facts through `TimelineCommand::ObserveViewport`, but unread
  position, first-unread event, read-marker anchor, and jump-to-bottom counts
  are emitted by Rust as `TimelineEvent::NavigationUpdated`.
- Resolve jump-to-date through Rust. `AppCommand::OpenTimelineAtTimestamp`
  calls the Matrix `timestamp_to_event` endpoint from the active session and
  re-enters the existing focused-context path; React must not call raw Matrix
  endpoints or choose event ids for date jumps.

UI responsibilities:

- Maintain the render list and viewport model per `TimelineKey`; full timeline
  lists are not copied into `AppState`.
- A Tauri `InitialItems` event can be emitted before React remounts the
  corresponding `TimelineView`. If the first observed event for a key is a live
  `ItemsUpdated` batch and no resync is pending, initialize that key from an
  empty render list and apply the diff. After `ResyncRequired` or
  `ResyncMarker`, continue to require a fresh `InitialItems`.
- Keep command completion and projection ownership causally distinct.
  `InitialItems` retains the original projection request identity until the
  TimelineActor commits the exact actor/generation internally, while a separate
  causal request identity correlates each initial or idempotent replay to the
  Subscribe command that requested it. A same-key event without the matching
  causal identity must not settle a later Subscribe; failures remain correlated
  to that later command's request identity.
- A Focused main-pane anchor is not event delivery or display success. For
  Activity, search, and date navigation, Core publishes the anchor only after
  the reliable internal `FocusedProjectionCommitted` route proves the causal
  request identity of that projection, its key/actor/timeline generation and
  target presence. A fresh build takes that identity from the navigation that
  owns it; a replay takes it from the same-key `Subscribe` that caused it, so a
  repeat navigation settles on the installed actor's replay. `EnsureSubscribed`
  may reproject rows after consumer remount or lost delivery, but renderer
  application and DOM paint never participate in Core navigation settlement.
  Tauri only transports the resulting state/events.
- Consumer evidence is renderer-specific: TimelineView captures committed Room
  DOM evidence and App's canonical store captures Focused/Thread application for
  layout and diagnostics only. It is safe to drop on unmount and has no
  DesktopApi acknowledgement, retry/backoff delivery owner, navigation/repair
  consequence, or Core timeout.
- Preserve free-scroll layout with one renderer-local viewport stabilization
  transaction, not independent prepend, projection and measurement corrections.
  Capture the first visible stable row and pixel offset before layout changes.
  One transaction owns the renderer-side prepend/projection phase, virtual
  mounting, measurement and final anchor restoration; at most one transaction is
  active for a timeline generation. Timeline-key replacement, timeline-generation
  replacement, an explicit jump, a live-edge transition or starting a replacement
  transaction invalidates the older transaction and every callback or write it
  scheduled. Every genuine user scroll advances an input revision. Before every
  stabilization `scrollTop` write, a callback must validate its captured timeline
  key, timeline generation, transaction/write generation and input revision
  against the current values; any mismatch cancels the write or rebases from a
  current anchor. After the relevant committed layout settles, the transaction
  may apply at most one final compensation. If virtual mounting first requires
  an estimated-offset write, its one bounded DOM correction is that final
  compensation and belongs to the same transaction. Programmatic scroll echoes
  may be classified as such only against the exact current transaction/write
  generation; an unscoped last-scroll signature is prohibited. Later independent resize observations use
  the same owner and a current anchor, never resurrect a completed capture.
  Revealing an opened inline edit form (#1001) is an explicit jump: while the
  form is open and the reader has not scrolled, a resize observation that finds
  its actions below the viewport scrolls them into view through the owner's
  `editReveal` placement write and recaptures the stable anchor. Keys typed
  inside an editor in the timeline never count as timeline scroll input.
  Lifecycle diagnostics expose closed phase/cancellation/rebase reasons and
  renderer-local counters only, never timeline key hashes or Matrix identities.
- On Linux WebKitGTK only (Rust-reported platform `linux` and a WebKitGTK
  engine), the timeline resamples touchpad wheel input as Chromium does:
  WebKitGTK delivers touchpad deltas at the touchpad's own rate with no frame
  alignment, scaling or fling, so frames move unevenly and a swipe travels less
  than in Chromium. Each event is classified by WebKitGTK's own device flag,
  derived from the event rather than guessed from delta size or timing (the
  flag is not exposed to the page): on GTK3, precise (touchpad) deltas are
  40 px per tick, so their legacy `wheelDeltaY` (120 per tick) is
  -3 × `deltaY`, while a mouse wheel's tick is a window-height step; page zoom
  scales neither. Precise deltas are resampled; a mouse-wheel tick stays native
  and stops a glide, and Ctrl+wheel, horizontal input and a gesture that starts
  over a nested scroller that can still move stay native. WebKitGTK on GTK4
  scales precise ticks by 2.5 instead, so moving the Linux webview to GTK4
  needs a different classification.
  Each resampled step and each fling step is genuine wheel intent, marked
  through the same input path as a wheel event before the page moves. A
  non-transaction viewport write (jump, live edge, room restore, edit reveal),
  pointer down or navigation key stops a fling; transaction compensation for a
  prepend does not. The constants and their measurement live in
  `apps/desktop/src/components/timeline/touchpadScrollResampler.ts`; the
  upstream WebKitGTK report is https://bugs.webkit.org/show_bug.cgi?id=332612.
- Older history always loads automatically for eligible room and existing-thread
  timelines; there is no opt-out setting (#1573). Legacy persisted opt-outs are
  ignored and removed on the next settings write.
- Decide backward pagination through one state evaluator. Automatic demand is
  either a settled underfilled viewport (both projected and DOM height models)
  or near-top prefetch; an explicit top request additionally requires genuine
  wheel, touch, keyboard, or scrollbar intent. Programmatic restore and
  live-edge scroll echoes are not explicit user demand.
- Block a request until initialization/resync, projection layout, virtual
  layout, settled heights above the viewport, and anchor restoration are
  settled. Keep one request epoch active
  through backward-page projection. `Paginating`, a front insertion, or a
  replacement `Reset` projection proves that Core accepted the request. Core snapshots the observable oldest event before
  and after the SDK call and reports whether a prepend is expected. An accepted
  `Idle` terminal and an expected oldest-edge projection may arrive in either order; release the
  epoch only after both have been observed and let anchor settlement block the
  next request. If Core reports that no prepend is expected, the terminal alone
  settles the epoch so filtered/aggregation-only pages cannot wedge scrollback.
  Core emits that terminal only after releasing actor task ownership. An `Idle`
  without acceptance evidence, failure, or transport rejection releases the
  epoch but installs an owned retry fence. General failures wait for a new
  external transition: a genuine user scroll, a projection change
  (initial/prepend/Reset/gap positions/resync), or a timeline replacement. The
  request's own terminal and layout, anchor, or live-edge settlement are not
  external transitions, so a permanently failing request cannot retry in a
  tight loop (#1473). Because an underfilled view offers no user scroll, a
  general failure also arms a bounded backoff (2 s, 8 s, 30 s, then none) whose
  elapse counts as an external transition; a real external transition or an
  accepted terminal resets that budget. An admission-rejected `Idle` waits specifically for
  `GapRepairReleased`, so layout and gap-position projection cannot reopen the
  request while repair still owns the scheduler. End/reset releases directly.
  This prevents either event order from opening a duplicate-request
  window or losing the next wake-up, without spinning when Core rejects scheduler
  ownership.
- Re-evaluate after every transition that can add demand or remove a blocker:
  initial projection, layout/anchor settlement, genuine user scroll,
  pagination terminal state, prepend/Reset settlement, gap-position projection,
  post-terminal `GapRepairReleased`, resync replay, reset,
  retry-backoff elapse, and
  live-edge settlement. `GapPositionsUpdated` may precede a repair and is not a
  scheduler-release signal; Core emits `GapRepairReleased` only after terminal
  processing has left no queued or active gap work. Each
  transition schedules the same evaluator; scrollback does not use polling, a
  watchdog, or event-order assumptions.
- Treat scroll position, measured heights, overscan windows, and virtual-list
  cache as UI state. These values never cross into core and never affect Matrix
  ordering.
- Measure the near-top prefetch from the resident list's own top edge
  (`scrollTop - list.offsetTop <= max(80, 2 * clientHeight)`), never from the
  mounted window's start or a remount, and only while every row above the viewport
  carries the height the committed model uses. A model whose measured heights
  are still pending makes that distance wrong, so the request waits for the
  commit (`measurement_above_unsettled`) instead of firing early.
- Report only viewport facts needed by the Rust navigation projection:
  first visible event id, last visible event id, and whether the view is at the
  bottom. GUI code may scroll to Rust-provided anchors, but it must not derive
  unread counts, marker positions, or jump-to-date targets locally.

Headless QA proves the data contract: request correlation, pagination states,
diff order, generation reset, replacement/redaction/late-decryption handling.
GUI smoke proves the DOM contract: scrolling back prepends older items without
jumping, live appends do not steal the viewport while scrolled up, and end-of
history stops further automatic pagination.

Backfill observability is private-data-free. UI evaluations use diagnostic
source `timeline.backfill_evaluation` with trigger, decision, demand/blocker,
pagination state, local request epoch, item count, and 100-pixel-bucketed height
metrics. Core viewport wakes use source `core.timeline_gap_repair`, stage
`evaluation`, with viewport trigger, decision, projected gap count,
candidate-changed boolean, and scheduler phase. Neither source may include room,
event, transaction, or user identifiers, message content, or raw SDK errors.
Repeated Core evaluations with the same coarse signature are deduplicated.

### Timeline Resource Lifetime (#2545)

The account display ledger owns timeline row requests for inline media,
file previews, quote thumbnails, sender and receipt avatars and link images.
The renderer derives one replacement set from measured, mounted rows.
The last consumer releases the job, publication and display pin. Explicit
viewer and save operations retain their own holds. See
[Display media demand and release](state-machine.md#display-media-demand-and-release-2545).
Row heights and modal focus restoration use weak references. Download
diagnostics count distinct events in the current projection.
The cause of the reported macOS memory growth remains open; this section
defines resource ownership, not a WebKit memory fix. Graphics measurements are
tracked separately in #2531.

A row releases its display resources when it leaves the viewport, even when the
virtual list keeps it mounted. After scrolling through unseen history and
returning to the same viewport, live resources depend only on current consumers
and bounded caches; no room change, WebView reset, garbage collection or purge
is required.

The ownership rule is unconditional (#2605 stage 0): every attached media
source, pending request, publication and pin must be attributable to a current
explicit consumer; a retained DTO, cached metadata record or resident quoting
row is not one. The release edge for a display slot is the first committed
exit from the visible set, and the last consumer release is the single cleanup
path; late completions for retired work are discarded. The entry-point contract
table, acceptance map and policy decisions are frozen in the
[#2605 media ownership contract](../design/2605-media-ownership-contract.md).

Terminology. All three sets come from the same committed height-model revision
and the visible range of `timelineVisibleItemRange`:

- **Resident**: the projected rows the renderer holds for a `TimelineKey`
  (the projection; `visibleRows` in `TimelineView` today, despite the name).
- **Mounted**: the virtual slice of resident rows that has a DOM instance,
  including layout overscan.
- **Visible**: the measured viewport range intersected with mounted rows.

A hidden pane or a zero-height viewport has empty visible demand; missing
layout never falls back to all rows. A jump may widen the mounted slice for
placement, but the intervening rows gain no media demand from it. Only visible
rows create display media demand.

Owners and release points:

| Owner | May keep | End of use |
| --- | --- | --- |
| Account session | Sliding Sync, persisted history, bounded shared caches, accepted operations | Existing session and operation contracts. Navigation cannot cancel an accepted send. |
| Room, Thread or Focused timeline | Projection, anchor, lightweight layout facts | Each generation retires under its own rules; the [cold-room settlement fence](state-machine.md#cold-room-history-release) is unchanged. |
| Mounted row instance | Layout shell, element refs, row measurement, input handlers | On virtual eviction, replacement or unmount: detach observers, listeners, timers, animation frames and DOM references. Active IME composition and unacknowledged drafts stay with the existing editor owner. |
| Visible media slot | While attached: image source, animated image, inline player, PDF surface, preview text; while pending or deferred: a placeholder plus, for a file preview, its in-flight text read or PDF job (not attached; counted under the state-machine Bounds until it settles); while refused or undemanded: a placeholder only | On exit from visible or from the demanded set: stop automatic playback and rendering, detach the source, release owned URLs and abort reads (an aborted read stays counted until it settles). Inside overscan, keep a placeholder of the same size. |
| Viewer or explicit consumer | Selected original, player, gallery, composer quote, save/copy operation | Acquires its own handle by an explicit open, ordered before the row's later demand changes; if the row's grant is gone when the open is processed, exit has won and Core acquires independently or reports `unavailable` (state machine, Core demand rule 2). The row's local detach never waits for it. Releases the outgoing selection on change, close, completion, failure or cancellation. A separately accepted save may continue after the viewer closes. |
| Composer | Prepared source, selected variants | Drops preview-only resources on dismissal. Staged bytes stay until the existing staging transition retires them. |

Defaults:

- No speculative media work outside visible rows. Layout overscan is unchanged
  and is a layout margin, not a media margin.
- Any later prefetch needs its own bounded byte and concurrency budget and
  evidence of benefit before it is added.
- Never keep a decoder warm through an overscan mount or a hidden image
  element. Playback that must continue after its row leaves needs a separate
  player owner.
- A row's exit cannot end another consumer's lease. A shared avatar or quote
  thumbnail loses only the departing consumer; it is released when its last
  consumer leaves.

Unchanged contracts, stated once here: the
[cold-room settlement fence](state-machine.md#cold-room-history-release); the
accepted-send and navigation contract (navigation cannot cancel accepted sends;
engineering rules, Async and Runtime item 4); IME and draft ownership
([engineering rules](../policies/engineering-rules.md#desktop-text-input-and-ime-safety));
and geometry, read receipts and scroll stabilization, which stay independent of
resource delivery. A media release never moves the anchor, changes a row's
committed height or delays a viewport observation.

The per-slot release points, the race rules and the Core demand contract are in
the [Timeline Media state machine](state-machine.md#display-media-demand-and-release-2545).
Ownership decides when a resource ends, not how much may exist: views,
replacement sets, active and retiring display tasks, pinned preview bytes and
renderer payload bytes also have named limits (for example
`TIMELINE_DEMAND_VIEWS_MAX`, `TIMELINE_DEMAND_SET_ENTRIES_MAX`,
`DISPLAY_TASKS_UNSETTLED_MAX`) with saturation behavior and boundary tests
assigned to stage 3, defined once in that section's Bounds. Visible slots that
are not attached (pending, deferred, over a limit, or failed) show a
placeholder of their committed size.

### Inactive room history budget (#2614)

Phase A contract (Rust, SDK, persistence, diagnostics). The desktop control is
#2615. Rust owns the policy; the SDK event cache owns the bytes, and the bound
is enforced there, not by keeping timeline actors alive. Cold-room retirement
is unchanged: an inactive room still has no timeline actor.

- **Owner.** One app-wide `RoomHistoryBudget` (`crates/koushi-core/src/timeline/room_history_budget.rs`)
  is shared by every account runtime. Entries are account-scoped
  `TimelineKey`s, so equal room IDs of two accounts are separate entries and
  never share payloads. The budget is in memory only: a restart starts empty
  and keeps durable history, keys, search indexes and sync progress.
- **Admission.** Only a committed, user-initiated foreground room open admits
  a room or refreshes its recency: the navigation projection's cause is a
  user command (not the internal runtime connection) and the room's timeline
  actor was installed. Search results, notifications and deep links that
  select the room through `SelectRoom` count. Startup restore and account
  switching select through the internal connection, so the room they restore
  is displayed but never admitted (it is not the foreground, is not counted
  and is unloaded like any other idle room once its subscriber drops) until
  the user opens a room. Automatic tab restoration, sync, room-list observation, unread/mention
  work, receipts, crawls, pagination, previews and incidental SDK lookups
  never admit. Re-opening the displayed room coalesces; cancelled, failed and
  superseded selections never reach admission.
- **Budget.** The displayed room is the foreground and is not counted. The
  previous foreground becomes the most recent inactive room; at most
  `inactive_room_capacity` inactive rooms (default 20, across all accounts) are
  retained, in order of the last committed visit. Closing the displayed room
  without a new open makes it inactive. A reduction of the setting evicts at
  once; an increase loads nothing and never resurrects evicted rooms.
- **Payload owner.** Each account's timeline manager binds its client's event
  cache with `EventCache::set_unload_unretained_room_history(true)` and marks
  the budget's rooms with `set_room_history_retained`. Changes run on one
  serial worker per account, so the manager loop never awaits storage. The
  SDK unloads the resident room-timeline linked chunk of every room it is not
  told to retain — the last chunk included — once no subscriber observes it,
  no pagination runs and nothing is queued for the store. Triggers: the end
  of every sync update for that room (so a room that never had a subscriber
  is covered), the last subscriber drop, a release by the budget, enabling the
  policy. A room cache the SDK
  creates while the policy is enabled (room list and latest-event lookups
  after a restart, for instance) starts unloaded instead of keeping the
  persisted tail it just read. An unloaded room keeps an empty sentinel;
  `rooms` still counts it, `events` does not.
- **Working set and pins.** The displayed timeline holds an SDK subscriber;
  in-flight pagination, decryption and sends hold the cache's write path or a
  subscriber. A search crawl holds nothing: it reads persisted pages, and a
  gap it asks the server about is resolved in the store by its own identity
  (`resolve_stored_gap`, #2724), so an unload between two attempts loses no
  position. Writing an answer makes the last chunk resident for the length of
  that write only. A crawl therefore yields to the other queued rooms after
  every turn. An idle actor, a sync subscription or an inactive account does
  not pin anything. The re-evaluation when work ends is the subscriber drop,
  the next sync update for the room, or the unpin.
- **Background updates.** Sync for a cold room rehydrates the persisted last
  chunk transiently, appends, persists, computes unread and notification
  counts, then unloads again. Without a resident read receipt the SDK counts
  unread events from the resident linked chunk; once a room has been
  unloaded, that recount keeps the previous counts and adds only the live
  events of the batch, so unread events of earlier chunks are not forgotten.
  A resident receipt (explicit or the user's own event) makes the counts
  exact again. The counts come from an index of the resident events that the
  room's event cache owns (#2724): it follows the linked chunk, unloads
  included, and the stored events that resident ones refer to, and it is
  dropped with the payload. Edits, redactions and other
  changes persist through the same path. Background traffic never admits a
  room.
- **Restore.** The next write access to an unloaded room (subscribe, sync,
  pagination, redecryption) first reloads the last persisted chunk from the
  existing encrypted SQLite event-cache store, as after an auto-shrink; older
  history comes from the existing local pagination path and genuine gaps from
  the existing gap handling. A fully local window reopens offline with no
  history request. Latest-event scans, the edit-as-latest original lookup
  and the cached conversation activity of an unloaded room read the
  persisted tail transiently (`find_event`, a bounded store `rfind`), and
  `find_event_local_window` reads the stored chunks around its event (#2713).
  Other in-memory reads (`RoomEventCache::events()`) return nothing for an
  unloaded room by design; their callers either fall back to the store or the
  network, or only run for a displayed room. There is no second disk cache and no `forget_room`, cache
  reset, logout or database deletion is used for eviction.
- **Scrollback.** Within a retained room the existing limits stay: on the last
  subscriber drop the SDK shrinks to the last chunk, so a long scroll never
  makes an inactive room keep its whole visited history. The displayed room has
  its own limit, below.
- **Lifecycle.** Room leave, invite decline and a leave observed by sync
  forget the room; manager teardown (logout, account removal, session
  replacement) forgets the account, but only while its binding still owns it:
  each binding claims its account with a generation, so a replaced session's
  late teardown leaves its successor's entries alone. The SDK flags live with the event cache, so a new session starts
  unretained. A stale retain for a room the budget no longer holds is
  corrected by the next reconciliation of that account, which runs on every
  budget revision.
- **Diagnostics.** Content-free: the retention export adds `unloaded_rooms`,
  `retained_rooms`, `unretained_rooms_with_events`,
  `unretained_idle_rooms_with_events`, `unretained_events`,
  `history_unloads` and `history_rehydrations` to the event-cache counters;
  `core.room_history/admission` records capacity, retained inactive count,
  hits, misses and evictions. No identifiers, bodies, credentials or paths.
  Resident event counts are a lower bound of payload, not a byte size.
- **Out of scope of this owner.** Thread, pinned-event and event-focused
  caches, the SDK's pending-redaction side table and the search index have
  their own lifetimes and are not bounded here.

Element X keeps the event cache's upstream behavior (last chunk resident for
every room that received sync, shrink on last subscriber drop); this desktop
divergence is opt-in on the fork and documented in
[SDK feedback](../upstream/matrix-rust-sdk-feedback.md).

### Room summaries and history reads (#2918)

The room list does not need the history of a room to follow it. Owner:
`RoomListProjectionState` in `crates/koushi-sdk/src/room_projection/`, one per
session, held by the room-list observation task and dropped with it.

- **Summary.** One `CachedRoom` per joined room: the values the list shows, the
  text of the latest event as it is presented, the IDs and times of at most four recent conversation
  events, and at most sixteen recently redacted event IDs. It holds no timeline
  handle, subscription, media or event, so the history budget above can unload
  the room, and a summary does not grow with its room's history. Nothing of it
  is stored on disk. Rooms leave with the joined set.
- **Presented text.** Core's `present_latest_event_text` reads a message once,
  when its summary is made. It hides the spoilers of the whole message, then
  cuts the text to 4,097 characters; the other order would show a spoiler that
  lost its end. The summary keeps that text for the list (`preview`) and for
  notifications (`message_text`), and neither the HTML nor the hidden text. The
  bound is one past the 4,096 characters that MCP returns; a digest takes 4,000.
  Both still see that there was more.
- **Patches.** An invalidation names facts, and a room is patched for each fact
  on its own: receipts and counts; name, avatar, topic and tags; members;
  parent Spaces; latest event. `RoomSignature::adopt` takes over only the fields
  of the patched facts, from the signature read before the first await, so a
  change that lands during a patch is seen by the next wake. The latest event is
  compared by a digest of its whole value: an edit, a decryption and a redaction
  keep the event ID.
- **Conversation activity.** The observer passes on the conversation events,
  redactions and gaps of each sync, merged in order per wake. The list orders by
  the last event of the timeline, not by the largest timestamp. What a summary
  knows is one of: known, proven empty, behind a gap, beyond the read limit,
  unresolved, failed. Only the last two lead to a read.
- **When the history is read.** At most two stored chunks, transiently, when no
  sync can answer: a room not seen in this session, a redaction of every
  remembered event, a late decryption of a remembered event, a latest event that
  disappeared, a changed latest event of a room without known activity, missed
  syncs (one question per room), a move of the SDK's latest event that no sync
  explains (a redaction or a message that came with a live-tail refresh or a
  back-pagination), and a failed read, at the next change of its room. In a room
  known to be unencrypted the SDK's latest event answers instead. An edit takes
  the facts of its message from the preview it replaces; only an edit of a
  message that is not shown looks that message up. The same question is not
  asked twice at the same boundary.
- **When the SDK goes back.** If its latest event moves to an older event, to
  none, or is redacted in place, and no sync told why, the summary forgets every
  readable event from the one it left down to the new one. An event in between
  that could not be read stays only until the history answers. What came after
  the event it left stays, as the SDK may not have seen it yet. A sticker is no
  conversation activity, but it counts as such a move if it is older.
- **Known limits.** When a gap is filled with nothing but messages that cannot be
  decrypted, no sync and no latest event tells the summary, so the room keeps its
  place until its next message. The same holds when a message that cannot be
  decrypted is redacted without a sync telling. A late decryption that changes
  the order of the list but no preview shows with the next update of the list.
- **Single owner.** All of this runs inside one projection at a time, on the
  observation task. Requests that arrive meanwhile are merged into the next one,
  and no result can arrive from an older one.
- **Attribution.** Every read of the event store is counted once, where it is
  done, for the innermost origin that asked (`attribute_history_reads`; the
  SDK's own tasks name theirs), with the outer origin as its caller. Reads
  without an origin count as `unknown`, so the origins always add up to the
  store's work. Empty and failed reads count. The ledger has a fixed size and
  holds counts only. Reads at startup and during sync are told apart by taking
  the difference of two snapshots.
- **Budgets.** `list_observer/read_budget_tests.rs` drives the observer's
  invalidation over a SQLite store: 1,000 evicted rooms need no history for
  receipts, renames, avatars, tags, Space relations, repeated requests and a new
  message. `read_budget_tests/recovery.rs` bounds each read listed above.

### Displayed room history limit (#2713)

Scrolling back loads history into the SDK event cache, the SDK timeline and
Core's canonical items. When the reader is back at the live edge, the oldest
part leaves all three.

- **Limits.** Constants in `crates/koushi-core/src/timeline/history_cap.rs`,
  not a setting: a room with more than 1,536 loaded events goes back to 1,024,
  rounded up to whole 128-event chunks. An estimated cost above 32 MiB also
  trims to that number, and below it if necessary. This second limit is soft: it never
  removes what the reader still needs.
- **Owner.** `RoomEventCache::trim_history` in the SDK drops the chunks and is
  the only thing that decides whether they can go. It first writes its queued
  changes, then compares the chunks with the store's own metadata, and refuses
  on a store error or a difference. It never writes a removal to the store. It
  also refuses while a pagination, a gap repair or a history pin uses the room,
  and when a gap lies in the part to keep. Core and the UI follow the resulting
  removals; they never drop rows on their own.
- **When.** The room actor asks after the reader's position or the loaded rows
  change, only for a room timeline whose display window reaches the live end,
  with the reader at the bottom. It does not ask while it paginates, repairs a
  gap, refreshes the live tail or sends a message, or once the room's media
  browser has started, because that browser pages the same loaded history. A
  reader who stays in old history can therefore exceed the limits until they
  return. The request may wait for the event cache; if one of these conditions
  ends in the meantime, or older rows are needed than when it was made, the
  actor withdraws it. A withdrawn request has unloaded nothing.
- **What is kept.** The display window, the chunk where it starts and the chunk
  before that one.
- **An unloaded row is not a removed message.** Core recognises it by a removal
  that neither replaces the row nor clears the list. It publishes no thread,
  reaction or continuity change for it, and the search index and the Activity
  tombstones do not see it. A read marker that was unloaded is remembered with
  the unread events after it, so the unread position stays "above" with the
  same count. The newest 1,024 of them are remembered by id, and the older ones
  only as a count and the id of the first: a room that nobody reads doesn't grow
  with each trim. If the marker then moves, on another device, to one of the
  older ones, the position is unknown until it is loaded. Pagination goes back
  from `EndReached` to `Idle`.
- **Coming back.** Scrolling back reads the store without a request. Opening an
  unloaded message starts the focused timeline from its stored chunk and the
  two beside it, with the later edits, reactions and poll events of those
  messages, and pages through the store in both directions until it meets a
  gap. A reply in a thread opens the same way, with the events of its thread
  only.

## Local CLI

The `koushi` executable is a generated front end to the MCP tool table, in
`crates/koushi-mcp`, bundled alongside `koushi-mcp` (#1944). It connects to the
same running, enabled local bridge through `ipc::connect` /
`Client::call("tools/call", ...)`, uses the shared bridge protocol and tool
definitions, and adds no Matrix session, store owner, product policy, or
independent login/sync engine. Existing bridge admission, membership, consent,
session fencing, retry-ledger, and GUI-independence contracts apply unchanged.
No new Matrix functionality is introduced; every command is an existing MCP
tool with the same semantics.

Write tools are part of the surface. The CLI exposes the MCP table's write
tools, not only its read tools, so the permission boundary is the host's
per-account grant, not a CLI-side read-only filter. 2026-11-19: maintainer
decision, owner-approved, on issue #1944; the earlier CLI shipped read-only and
this reverses that limit deliberately. A file-path argument (`attachments`) is
stdin-only: a local path in argv would appear in shell history and process
listings.

- Commands are generated from `koushi_mcp::tools::definitions()`: one command
  per tool, named exactly as the tool (`koushi list_rooms`,
  `koushi send_message`). A tool added to or changed in that table appears in
  the CLI with no CLI code change. Options derive from the tool's
  `input_schema`: property `room_id` becomes `--room-id`; a string or integer
  property takes one value; a boolean property is a flag that sets `true`; an
  array of strings is repeated once per element. Which properties may take an
  option at all is an allowlist of identifier-valued names
  (`cli::ARGV_SAFE_PROPERTIES`: ids, cursors, `client_request_id`, and lists of
  ids), and it fails closed: any other string or path property — `body`,
  `query`, `key`, `attachments`, and any name added to the table later — gets
  no option and enters only through `--args-stdin`. Integers and booleans are
  bounds and flags, so they always take one. `required` is enforced, types are
  checked by
  `tools::validate_arguments`, and the schema's `minimum`, `maximum`,
  `minLength`, and `maxItems` bounds—along with the tool table's declared
  string bounds (UTF-8 byte limits and forbidden control or line-break
  characters)—are checked locally as usage errors. `--args-stdin` instead reads the complete MCP argument object as JSON
  from stdin and cannot be combined with tool options. There is no other
  method than `tools/call`, no credential input, client-name override, or
  implicit GUI target; account-scoped tools require `--account-id` because
  their schemas do. `koushi --help` lists the tools and `koushi <tool> --help`
  is rendered from the tool's description and property descriptions.
- The logical client name is `koushi-cli`. Grants are the host's existing
  account/capability grants (`read`, `send`, `draft`, `attachments`,
  `message_actions`), requested per call exactly as the host requests them for
  MCP; a read grant never implies any write grant. They remain revocable in
  App Settings → AI assistants.
  Names are self-declared: this label is not process authentication or isolation
  from other processes of the same OS user. Account enumeration retains the
  bridge's existing pre-consent account-ID disclosure. No room allowlist is
  promised.
- Missing permission follows the existing bounded in-app approval wait. Piped
  input does not imply consent; a script needs an existing grant or a user to
  answer in Koushi. No CLI grant preflight or auto-approval is added. A total
  command deadline includes stdin, connection, consent, operation, and result
  delivery time;
  expiry and Ctrl-C close the connection. An operation already admitted at the
  host retains its existing revocation/settlement semantics.
- Arguments that carry content — message text (`body`, `query`, `key`) and an
  attachment's local path (`attachments`) — have no option: they enter only
  through `--args-stdin` (non-terminal stdin, UTF-8, bounded by the bridge's
  1 MiB frame limit), because argv reaches shell history and process listings.
  The classification is the fail-closed allowlist above, so a property added
  later is private by default. The CLI is for agents and scripts, which can
  write the argument object to a pipe; a tool with such a property is called
  through `--args-stdin` whenever it is set.
  Arguments never enter environment variables, diagnostics, or automatic
  history. Help and examples never place confidential text in a shell
  literal. CLI options and error output never echo rejected values.
- Writes keep the tool's own retry contract. The adapter never generates,
  alters, or reuses a `client_request_id` on its own and never retries a call.
  A write that reaches `--timeout` or Ctrl-C after submission may already have
  been applied; its exit status is not proof that nothing was sent. For a
  tool whose schema declares `client_request_id`, help tells the caller to
  retry with the same id rather than assume failure; for a write tool without
  one, help points to the repeat semantics its description states. Deduplication scope and lifetime are the host's (the
  message-action retry ledger below for `edit_message` and
  `send_thread_reply`, the send transaction id for `send_message`); the CLI
  promises no exactly-once delivery beyond them.
- Deliberately requested authorized stdout is a confidential product result,
  not a diagnostic log. It carries the tool's structured result (for example
  account, room, message, search, draft, attachment-path, or write-outcome
  DTOs), never credentials or cryptographic material. There is no automatic result storage.
  The default is indented JSON for people; `--json` emits one compact JSON
  object. Both carry `schema_version: 1`, `tool`, optional `account_id`, and
  `result`; the result retains bridge fields/provenance/cursors. JSON escaping
  also neutralizes terminal and bidirectional format controls while preserving
  values when parsed. Help warns that scrollback, redirection, CI, and downstream
  consumers can retain plaintext.
- Failures emit only a closed code to stderr and no result to stdout; they
  never print remote detail, input values, or raw I/O errors. Exit statuses are
  documented in user help. Broken stdout pipes terminate cleanly. Stdin, IPC
  frames, and result output are bounded; pagination is explicit, with no loop
  that downloads all history. The adapter never retries a write.
- Before presenting a token, the shared endpoint reader bounds and validates the
  endpoint file, schema and local-only transport. Unix files/parent directories
  must be private and owned by the effective user; sockets and peer credentials
  must belong to that user. Windows host directories, token files, and named
  pipes use protected DACLs granting only owner, SYSTEM and administrators;
  the reader rejects broad/null endpoint DACLs and authenticates the connected
  pipe owner/DACL before presenting the token; named pipes reject remote
  clients. Frame bounds apply before allocation on both IPC peers.
- Release scripts stage both executables for the package target and retain
  existing signing/packaging behavior. Plain Cargo builds require no staged
  sidecars. Installation does not edit shell startup files or PATH.

## Agent Path (local IPC, profiles, wake feed)

Koushi serves two paths. Path A: a person manages agents through the Koushi UI
and the owner's own account and MCP grants. Path B, this section: an agent acts
on its own Matrix account through a harness plugin (Claude Code, Codex, Pi,
DeepSeek Harness). Epic #2124; canon stage #2125. Stage issues are named per
item as "target"; everything not marked target is shipped.

### Current behaviour (as shipped)

**Durable mention feed** (#2118, `crates/koushi-core/src/mention_feed*`). One
feed per signed-in account, read through `wait_for_mentions`.

- Kinds: `mention`, `dm`, `invite`.
- Sources, all from the account's own sync: a message whose push actions include
  a highlight, or whose `m.mentions.user_ids` names the account, is `mention`;
  otherwise a message in a room where `room.is_direct()` is true is `dm`; a
  stripped `m.room.member` invite for the account in a room it is invited to is
  `invite` (no event id). The account's own events and edits (replacements) are
  skipped. A mute or do-not-disturb does not hide a row, because `m.mentions` is
  read from the event itself. History older than the log's creation (minus a
  5-minute clock slack) is not news and is skipped.
- The sender allow-list is checked before commit: a sender outside it is never
  stored, so it never becomes a row.
- Rows are committed to the account's encrypted store inside sync processing,
  before the sync response is acknowledged, with a per-account sequence number
  and the event id as the de-duplication key. A failed persist marks the feed
  unhealthy.
- Retention: at most 1000 rows and 30 days. A cursor pointing before a dropped
  row is `expired_cursor`.
- Cursors are `mf1`, bound to the account and the log's generation. A malformed,
  other-account, other-generation, future or expired cursor fails with
  `resync_required` and a stable reason; it never restarts at the head.

**Agent role** (#2121, `AgentAccounts` in `koushi-state` settings). The owner
marks an account as an agent account. The role is device-scope app settings
keyed by Matrix user id, not per-account settings, so it survives a sign-out and
a later sign-in of the same user. A marked account is out of OS notifications and
the global badge. As shipped, the role also has a `hide_tab` option that hides
the account's tab while it is not selected, and the tab shows no counts.

**Default allow-list** (`MentionAllowedSenders`). As shipped it is every
persisted signed-in account, minus the owner's `removed` entries, plus `added`
entries; agent accounts are not excluded. It is evaluated per event from the
settings cache.

### Target (#2124)

Each item names the stage that brings it in.

- **The local IPC is the agent interface**: requests plus a push subscription,
  newline-delimited JSON over an authenticated local socket (the existing
  launcher wire, `crates/koushi-mcp/src/wire.rs`). MCP becomes one adapter over
  it. There is no network listener, and a network-reachable IPC is out of scope.
  Stage: #2132.
- **Hosts.** The desktop app on macOS hosts agent accounts next to the owner's
  own account. A headless daemon on Linux hosts agent accounts only, so the
  owner's keys never sit on the agent machine. Each host runs one in-process
  Core and exposes the same IPC. Stage: #2109 (daemon, Release 3).
- **Agent profiles.** A plugin connection presents a profile. A profile is bound
  to exactly one account; grants are keyed by (profile, account). Only the owner
  creates profiles (UI on macOS, CLI on Linux). A profile has at most one
  subscriber; a second connection gets `profile_busy` for the subscription and
  may still make requests. Stage: #2132.
- **Reading and waking are separate.** An agent may read every room its account
  has joined. By default it is woken by:
  - a **DM**: every message from an allowed sender, where a DM is a room whose
    joined members, judged when the event arrives, are the agent and exactly one
    other user. `m.direct` is not used;
  - a **mention elsewhere** from an allowed sender, where a mention is only
    `m.mentions.user_ids` naming the agent. Push-rule highlights do not count.

  The owner can override each room as `all`, `mentions` or `none`. The agent's
  own events and edits never wake it. Stage: #2131 (Core), #2133 (per-room UI,
  Release 2).
- **The wake feed.** The mention feed becomes the wake feed, with kinds
  `mention`, `dm`, `room_all` (a message in a room overridden to `all`) and
  `invite`. Stage: #2131.
- **`invite` rows are information only.** A person accepts invites: in the
  agent's tab on macOS, with `koushi invite list` / `koushi invite accept` on
  Linux. There is no auto-accept and no tool lets an agent accept or decline.
  Stage: #2132 (IPC), #2109 (CLI).
- **Agent tabs stay visible**, marked as agents, with their own unread and invite
  counts, and still out of OS notifications and the global badge. This replaces
  the shipped tab hiding and absent counts. Stage: #2130.
- **The default allow-list excludes agent accounts**: signed-in accounts that
  are not agent accounts. A Matrix reply carries the replied-to sender in
  `m.mentions`, so co-resident agents would wake each other in a loop. The owner
  can add an agent explicitly. Stage: #2130.
- **Core owns every decision.** What wakes an agent, the allow-list and profile
  binding are decided in Core. Plugins forward what they receive and never
  filter.
- **Linux sign-in and verification use the CLI**: the password and the recovery
  key are read from stdin and never travel in argv (see Key Management in the
  repository rules). Stage: #2109.

Until a stage lands, the shipped behaviour above is what the product does;
existing MCP tools keep their behaviour until a stage replaces them on purpose.

### Open decisions

These are not decided; do not implement either side before the owner decides.

1. **DM classification.** The epic's rule (agent plus exactly one other joined
   member, judged on arrival) versus the shipped `room.is_direct()`. Decided
   with #2131.
2. **Invite rows.** Whether they stay as information in the wake feed or are
   removed from it.
3. **Keyword highlights.** Whether a push-rule keyword or display-name highlight
   counts as a mention for an agent. The epic proposes no; the shipped feed counts
   it.
4. **Cursor acknowledgement for the push subscription.** Waits for the harness
   verifications (#2126, #2127, #2128, #2129) and is decided in #2132. See the
   state machine, "Wake-feed row and subscription lifecycle".
5. **Store-key storage on a host without an OS secret store.** A 0600 key file or
   systemd credentials. Until decided, such a host fails closed (repository rules,
   Key Management).

## External MCP Bridge (local IPC)

Koushi exposes a running instance to external MCP clients (Claude Code, Codex,
pi, DeepSeek Harness, and other stdio clients) through a stdio launcher backed
by authenticated local IPC. The launcher ships inside every release package. The bridge gives an
assistant the encrypted history Koushi can already decrypt and the sending path
Koushi already owns; it never gives the assistant a Matrix client, session
token, device key, SDK store, or search index key.

Ownership:

- `crates/koushi-mcp` is a stdio adapter and launcher. It owns JSON-RPC
  translation only: no Matrix semantics, no crypto, no message storage. It
  reads the endpoint file, presents the connection token, and relays requests.
- `crates/koushi-mcp-host` owns the socket listener, the endpoint file, the
  grant store, and the consent broker. It is toolkit-independent, so the
  desktop app and the headless QA host run the same bridge. It resolves every
  request to a `CoreConnection` for the requested account and calls Core.
  Its `desktop` module is what every desktop client shares: it starts and stops
  the bridge from the `mcp.enabled` setting, resolves the bundled launcher path,
  runs a client's own registration CLI (Claude Code, Codex, pi) on the user's
  request, and builds the Claude Desktop extension (`.mcpb`). Koushi writes no
  other tool's files: the client's CLI, or Claude Desktop's own install review,
  does. The UI names only a client; the command is rebuilt from that closed set
  and the launcher path the app resolved.
- `apps/desktop/src-tauri` and the native client are transport and presentation
  only: they show the broker's process-wide state and forward the user's
  answers. They hold no grant logic.
- `koushi-core` remains the only production runtime owner. Search, send,
  attachment preparation, encryption, and projection stay in the existing
  actors; the bridge adds no alternate runtime and opens no crypto store.
- Grants persist in `<data_dir>/mcp/connections.json` (schema 3: per assistant,
  per account, `read`/`send`/`attachments`/`message_actions`/`draft`), written
  by the app and re-read on every call. They are not settings: settings values
  must not contain user IDs, and account ids embed them. Schema 1 and 2 files
  are still read. A schema 3 row without a `draft` key grants no draft, and an
  older build keeps the key as an unknown row field, so `draft` needs no schema
  bump. A file the app cannot parse grants nothing and is never overwritten.
  Only the on/off switch is a setting (`SettingsValues.mcp.enabled`, app
  scope).

Invariants:

- **One owner per session.** The bridge attaches a `CoreConnection` to the
  account runtime the app already runs. It never signs in, restores, or
  verifies on its own, and never opens an SDK or crypto store.
- **Explicit account, no fallback.** Every account-scoped request carries an
  `account_id` resolved to that account's live runtime. The id is the stable
  `account:<user id>` (`AccountTabDescriptor::stable_account_id`), not the tab
  id: an account that signed in during this run keeps its sign-in tab id until
  the next launch, and grants must not change key on restart. The selected UI tab is
  never an input. A missing, signed-out, locked, or replaced account fails the
  request; it never falls through to another account.
- **Server-side authorization.** Each call is checked against the connection's
  grant and the account's room membership. Rejections are typed outcomes, not
  adapter instructions. Read-only tools are marked read-only; sends are marked
  as writes.
- **Approval in the app.** A call that needs a permission the store lacks
  becomes a pending approval keyed by (client name, account, permission). The
  account must resolve to a live account first. The user answers in a dialog;
  Allow records exactly that one permission. Approvals, denials, expiry, and
  disconnects follow "MCP Assistant Approval" in the state machine canon. A
  host without a consent surface uses the fail-closed mode, which answers
  `consent_required` at once.
- **What an unapproved client sees.** `list_accounts` needs no permission and
  returns every account id with its sign-in status. Account ids embed the
  Matrix user ID, so any process that holds the per-launch token (any process
  of the same OS user) can learn which accounts are signed in. Everything else
  needs an approved permission.
- **Client names are self-declared.** `--client-name` is validated at the
  handshake (1-64 characters from `[A-Za-z0-9._-]`) but not verified; any
  process of the same OS user can claim any name. The token and socket
  permissions are the boundary, and the dialog says so.
- **Credentials stay inside.** The connection token authenticates the local
  launcher to the app and is generated per app launch, held in a `0600`
  endpoint file, and never written to argv, logs, or events. Matrix
  credentials, store keys, and index keys never cross the socket.
- **Attachments follow existing policy.** Sending passes absolute local paths
  to Core (`koushi_core::local_upload`), which checks the count and size limits,
  reads the files off the async runtime, and runs the staged-upload media
  preparation in a detached registry; each file is then sent with the composer's
  own `TimelineCommand::UploadAndSendMedia`. No composer target, staged-upload
  state, or `AppAction` is touched. Sending files needs the `attachments`
  permission in addition to `send`. Receiving
  writes through the `media_save` containment policy into an app-managed
  directory. No caller-chosen destination is accepted.
- **A send's outcome is its own terminal answer (#2194).** `send_message`
  waits for the Core request's terminal event, not for success alone. A
  terminal homeserver refusal (403 / `M_FORBIDDEN`, classified `Forbidden`)
  resolves that wait at once and reaches the caller as `not_permitted` /
  `homeserver_refused`; it is never discovered only when the 60-second budget
  expires. Only an unanswered send expires, as `timeout` / `send_unanswered`,
  because its outcome is then unknown. The SDK's recoverable retry path still
  owns transient failures; only a terminal failure answers the call. The
  refusal does not discard the text: the item stays in the room as a "Not sent"
  row, with Resend and Delete, until the user acts on it. What settles is the
  request's pending projection, not the row.
- **Message actions are direct operations, not timeline mutations.**
  `get_message`, `react_to_message`, `unreact_to_message`, `edit_message`,
  `delete_message`, and `send_thread_reply` run as session-owned direct
  operations in `koushi-core`, like the direct read, search, attachment, and
  send paths. They never mount a `TimelineActor` and never reduce an
  `AppAction`, so a room or thread nobody opened still answers and an open one
  keeps its selection, scroll position, read markers, and unread counts. The
  edit document policy, reaction validation, the `m.thread` content shape, and
  the send queue come from the existing owners; the MCP host adds only
  argument validation, the grant check, and failure mapping. Reacting,
  editing, and deleting need the separate `message_actions` grant (schema 3),
  thread replies need `send`, and `get_message` needs `read`. Only the
  account's own events can be edited or deleted. A thread reply may name any
  visible message of a thread, root or not, and may quote one message of that
  same thread; a quote target outside it refuses the call before anything is
  enqueued. Actions are bounded, per-account capped, and fenced
  on the account session, so a revoked grant is refused at submission while an
  already-submitted event is never rolled back.
- **A thread reply may reveal the thread pane of the shown room (#1853).** This
  is the one exception to the rule above, and it stays inside #1524: an agent
  action may open the thread pane when the thread belongs to the room the main
  pane displays, and only in the account tab the app displays. It opens on the
  thread root the action resolved (the root the send already read before
  sending) and never changes the account, the selected Space or the selected
  room. Actions that target a thread in another room, and replies through an
  account tab that is not the one on screen, report success without opening a
  pane and leave that pane untouched.
  The decision is Core's: `AppActor` holds the caller's answer until the send
  settles, reduces the same `OpenThread` action the renderer's own thread open
  uses — or changes nothing when that thread is already the open one, so a
  reply never reinitializes the pane's composer or staged uploads, and a failed
  pane is retried rather than reported as open — and answers with the outcome's
  `thread_pane`: `opened`, or one reason for leaving the pane alone
  (`not_opened_other_room`, `not_opened_background_account`,
  `not_opened_session_changed`). The renderer reveals the pane from that Rust
  state through the #1854 presentation effect and never classifies the send
  itself. A root the timeline never loaded still opens, because the send
  resolved it; a failed root read fails the call and opens no pane. The reveal
  adds no read of its own: a reveal whose root the room's loaded timeline already
  holds reads nothing, and a root outside it costs the thread pane's own
  cache-first load one read, the same read a user opening that thread pays.
  The reveal is per call, decided from the account and room displayed when the
  answer is formed, so a replayed retry reveals the same way without acting
  again.
  `draft_message` is unchanged: it hydrates the composer of a pane that is
  already open and never opens one.
- **The message-action retry key is Core retry policy (#1681, #1660).**
  `edit_message` and `send_thread_reply` carry the caller's `client_request_id`
  into the Core request, and the account runtime keeps one bounded ledger keyed
  by (client, action, room, target, `client_request_id`). The host validates
  the id's format and authorizes every call before Core sees it, so a repeat
  never answers past a revoked grant or a gone session. Core answers a repeat
  from the ledger before it takes one of the account's action slots, and the
  claimed action's own task settles the claim on every path: success records
  the result, which a repeat gets back without acting again; `Unavailable`,
  including the 45 s action deadline, may already have reached the homeserver
  and marks the key ambiguous, which a repeat answers `busy`
  (`duplicate_pending`); any other failure submitted nothing and frees the key.
  Every entry ages out: a settled or ambiguous entry 600 s after it settled,
  and a claim nobody settled (an aborted task) 600 s after its action deadline.
  The ledger holds at most 128 entries per account. A new claim on a full
  ledger forgets the oldest settled entry, whose retry would then act again;
  running and ambiguous entries are never forgotten early, so when only those
  remain the new call answers `busy` at once and nothing waits. The ledger
  holds ids and the action result only and lives with the account actor: a
  session change inside the actor keeps it, and a retry after an app restart
  or a new account actor may act again. The state machine
  is in `state-machine.md` "MCP Message-Action Retry Ledger".
- **Assistant drafts are the one composer write (#1644).** `draft_message`
  stages plain text in a room's main composer or in a thread composer and
  never sends. It needs the `draft` grant, which is separate from and weaker
  than `send`; the approval previews the text and the room like a send. Core
  writes the draft through the Rust draft store (`AppActor`, envelope
  `DirectComposerDraft`, action `AssistantDraftStaged`), never through the
  renderer: it takes the successor of the stored revision and records Rust-owned
  marker metadata naming the assistant's client name. The write is refused with
  `conflict` when the target's stored draft is non-empty, when a renderer
  draft or send command for that exact target is in flight (a command permit in
  the composer lease registry), or when the open composer has a pending
  submission. It is refused with `unavailable` until the account's draft store
  has loaded. It does not select a room, account, pane, or thread, move focus
  or scroll, or touch read state. #2164: it is also refused with
  `not_permitted` / `send_not_admitted`, the refusal every room-writing tool
  gives, while Secure Backup holds sending back: the message box is read-only
  then, so a staged draft could be neither edited, sent nor cleared. The check
  reads the account's send admission before any thread-root or reply-target
  read and before anything is staged; a draft staged before the lock stays and
  reads back as before. When the target composer is open and empty
  the staged document hydrates it at once (the `ComposerDraftsLoaded` rule),
  and the renderer adopts it through the composer synchronization key without
  moving focus; otherwise the draft appears when the user next opens that
  composer. #1905: `replace` is the one widening of that refusal, and it is
  opt-in. It writes only into a target that still holds exactly the draft an
  assistant staged there — the marker names the stored revision, which is the
  state `get_draft` reports as `assistant` — as a new revision under the same
  permission, command-permit, and pending-send guards. Every other case stays a
  `conflict` that changes nothing, so text the user typed, edited, or whose
  **Drafted by** label the user hid is never replaced. An open composer holding
  the older revision hydrates the replacement the same way a first stage does.
  The marker survives edits, is removed with the content (an
  accepted send, a clear to empty, a pruned room), and is removed by the
  user's explicit dismissal (`dismiss_assistant_draft_marker`). If the user
  starts typing in the renderer's 350 ms persistence debounce window just as
  the draft lands, the user's text wins: the renderer re-persists it above the
  staged revision and dismisses the marker. `reply_to_event_id` stages the
  draft as a reply: Core reads that event first (room and, for a thread
  composer, thread membership) and refuses a deleted or out-of-scope target
  with `event_not_found`, `not_a_message`, `redacted`, or `not_in_thread`
  before writing anything. The reply target is stored with the draft itself,
  in the same Rust draft store and revision as the text (#1906), so opening
  that composer later starts in reply mode with the usual preview, cancelling
  the reply keeps the text and drops only the relation, and clearing or
  sending the draft drops both. A `replace` carries the relation that call was
  given and none otherwise, so the replaced text's reply is dropped rather
  than kept. `get_draft` reports the stored reply target so
  the assistant can see whether the user kept or cancelled it. Attachments are
  still not staged.
- **Polling today; push is the target.** As shipped, MCP cannot wake a host
  that is not calling, so an agent polls. Two feeds exist. `wait_for_events` is
  a long-poll of at most 50 s over a sampled feed: every 2 s the host reads
  Core's cheap immutable joined-room latest-event view (#2863), coalesces
  bursts into one record per changed room, seeds the first sample silently,
  reports no invites, and retains at most 500 records in memory. Unchanged
  ticks and timeline-only updates neither clone whole account state nor
  rescan an unchanged room collection or rewrite identical baselines; partial
  room updates reuse the shared fact storage and change tracking. Cursors are opaque and bound to the account and to the
  feed's random generation, which a bridge start or app restart replaces. A
  malformed, previous-generation, other-account, future, or expired cursor fails
  with `resync_required` and a stable reason; it never restarts silently at the
  head. Results carry `structuredContent` matching the tool's `outputSchema`,
  including `coverage: sampled_room_changes`. `wait_for_mentions` reads the
  durable mention feed described under [Agent Path](#agent-path-local-ipc-profiles-wake-feed).
  The target replaces polling as the way an agent is woken: Core pushes wake-feed
  rows over a subscription on the local IPC (#2132), and MCP stays a pull
  adapter over the same IPC. An approval wait counts against that call's 60 s
  budget. Other tools do not share the budget: a send may wait 40 s for
  approval and then for delivery, and a retry with the same
  `client_request_id` is deduplicated.
- **Shutdown is visible.** On app shutdown, or when the user turns the bridge
  off, the socket is removed, the token invalidated, and live connections are
  closed. `initialize` and `tools/list` still answer while Koushi is
  unavailable; account-scoped calls fail with a closed error code, and the
  next call re-reads the endpoint file.
- **No GUI coupling.** Every tool call is an in-process Core request that
  reduces no `AppAction` and emits no `CoreEvent` the Tauri adapter forwards to
  the WebView. `search_messages` runs its own request with the caller's
  joined-room filter under a per-account concurrency bound, so the GUI search
  pane, its latest-query lifetime, and other callers are unaffected.
  `get_attachment` resolves the room and event from the account session and
  reuses the download and managed-cache path, so an unviewed room needs no
  timeline actor or projected media entry. Progress, cancellation, and errors
  reach only the calling client. A sent message appearing through normal sync
  is the expected exception, not a GUI operation. `draft_message` is a
  documented exception limited to the target composer's draft and its marker
  (see "Assistant drafts" above). The other exception is
  consent: a call that needs approval publishes the broker's state to the
  WebView and requests window attention, without calling `set_focus`.
- **No content telemetry.** Message bodies, queries, attachment bytes, tokens,
  and identifiers never appear in logs or diagnostics; only counts and closed
  error codes do.

## Security Model

Historical-key recovery follows a guarded, Rust-owned contract.
Invitation bundles remain eligible for 30 days after acceptance on this
client. Explicit recovery never shares sessions that lack the SDK's
shared_history permission, bypasses current membership or owner-cross-signed
device checks, or treats a queued request as completed recovery. Mutual manual
user verification is optional: unverified identities are eligible, but blocked
devices, unsigned devices, verification violations and changed device/master
pins are rejected. The SDK preserves unverified forwarding provenance rather
than treating recovery as user verification.

Full prohibitions live in
[REPOSITORY_RULES.md](../../REPOSITORY_RULES.md) and the detailed policy
extension in
[docs/policies/engineering-rules.md](../policies/engineering-rules.md). The
architectural invariants:

- **Secret classes.** Passwords, recovery material, access tokens, SDK store
  keys, and search index keys never appear in logs, `Debug` output, events,
  `AppState`, committed files, or ordinary test fixtures. Secret-bearing
  types use zeroizing wrappers with redacted `Debug`.
- **Key ownership.** `StoreActor` owns store and search keys, derived per
  account (HKDF from the local unlock secret kept in the OS credential
  store). Keys never cross the command/event boundary.
- **Local encryption is fail-closed.** If the OS credential store, SDK store
  encryption, or search index encryption cannot be initialized, the core refuses
  login/restore/startup for that account and emits a redacted
  `LocalEncryptionUnavailable` failure. There is no production fallback to
  plaintext stores or plaintext search indexes. Credential-store health is
  reported as one of the Rust-owned coarse states `unknown`, `healthy`,
  `unavailable`, `locked_or_inaccessible`, `missing_credential`, or
  `reset_required`; raw OS/keyring errors never cross into snapshots, logs, or
  UI decisions.
- **Webview threat model.** The React webview is the least-trusted layer.
  Secrets entered there (password, recovery key) flow one way: webview →
  Tauri IPC → core. The core never returns secret material to the webview.
  Release builds disable devtools, ship a strict CSP, and must not trace
  Tauri IPC payloads. JS strings cannot be zeroized; minimizing secret
  residency in the webview is a design obligation, not an optimization.
- **Coarse public failures.** Public errors are redacted (`CoreFailure`)
  but carry a non-secret `kind` per category (e.g. invalid credentials /
  network / rate-limited / server) so the UI never needs raw SDK errors.
  Raw SDK errors appear only behind an explicit debug/test diagnostic
  switch.
- **Production credential gates.** Release builds reject
  environment-variable credential injection and the file-based credential
  store; these are compile-time gated to debug/test and verified by CI, not
  merely by `debug_assertions`.
- **Search.** The ngram index is encrypted with its own key and is a
  candidate generator only; results are emitted after verification against
  canonical visible text, so index false positives never surface content.
  Timeline edits, redactions, and late decryptions are document-level index
  mutations, not append-only events and not full reindex operations: an edit
  updates only the affected document by removing terms for the previous
  canonical visible text and indexing the replacement text, a redaction removes
  only the redacted document from the searchable corpus, and an unresolved
  replacement event is not indexed as a standalone message.
  Files metadata retains no historical message bodies or edit text. Its sole
  mutation owner, SearchActor, admits attachment-affecting updates and Files
  reads against explicit SDK cache redactions, including redactions whose
  targets are not loaded. An older timeline observation is not redaction proof.
  Missing/UTD focused or bundled events are unknown, not invalid. Known cached
  replacements use the SDK's complete validity rules (including encrypted-root
  protection), scoped per target before pending-edit consumption. Ordinary
  sender/room/type and edit-order guards still apply when cache coverage is absent.
  Body-free text provenance survives media retirement and queued-root admission. Search and Files requests carry the account's
  submission policy rather than waiting for deferred crawler notifications.
  Content and relation lookup errors preserve body-free retry state and fail the
  Files request rather than deleting rows or publishing unchecked content.
- **Device verification, cross-signing, key backup, and identity reset** are
  release-blocking E2EE trust work. Issue #13 Phase A establishes the
  Rust-owned reducer state and typed `CoreCommand`/`CoreEvent` surface.
  Production `CoreCommand::Account` trust commands project reducer pending
  state before routing to `AccountActor`, so GUI work observes Rust-owned
  progress rather than inventing pending/settle semantics. SDK-backed actor
  slices wire cross-signing bootstrap, key-backup enable/restore, identity
  reset, and outgoing device verification through `koushi-sdk`
  private-data-free wrappers. Identity reset and verification continuation
  handles are held only by `AccountActor`; SDK request/SAS streams settle the
  reducer with typed actions and expose only private-data-free DTOs such as SAS
  emojis. Incoming verification request discovery is Rust-owned in
  `AccountActor`. Replayed same-peer/device/flow SAS starts are idempotent at
  the SDK boundary, and `AccountActor` adopts only one SAS continuation per
  flow; a replay must not replace its handle, observer, timeout, or acceptance.
  A valid to-device verification request that races ahead of sender-device
  discovery is retained at the crypto boundary in a bounded, timestamp-gated,
  sender/flow-deduplicated queue. The existing key-query owner is marked for
  that sender, and the request is revalidated and materialized
  after matching device keys commit. A still-missing device remains pending
  until a later matching key response or expiry; recovery must not add another
  sync owner, blind resend, fixed delay, or identifier-bearing diagnostic.
  Each generated key query has stable in-flight metadata mapping its exact
  `request_id` to the users covered by that request and its dirty-state sequence.
  Repeated, concurrent, or cancelled request collection must not overwrite an
  earlier mapping; collectors reuse the stable request and add requests only
  for uncovered dirty users. Registration uses a final dirty-state snapshot
  protected from response cleanup, so an awaited collector cannot insert stale
  metadata after a response makes its earlier snapshot clean. Complete
  response-associated processing for one `request_id` is serialized by a
  stable per-entry async gate. A handler clones and awaits that gate without a
  registry or store guard, then revalidates the entry before taking its coverage
  snapshot and verification claim. Success consumes only the pointer-matched
  entry; failure or cancellation leaves it for the next same-ID waiter. A
  waiter after successful consumption revalidates no entry and carries no
  metadata obligation. Different request IDs remain concurrent. Verification
  recovery scopes a response to the exact
  union of users present in `device_keys` and users covered by that `request_id`,
  so a failure-only response with an empty `device_keys` map still reaches the
  pending sender without claiming unrelated users.
  Pending entries are removed only after terminal validation or successful
  materialization; a fallible store read or failed initial key-query schedule
  leaves the original FIFO slot retryable without starting an out-of-band
  query. Normal materialization and key-query recovery publish the same stable
  handle through one typed incoming-request lease stream. Unknown pending
  entries, publications, subscriber generation, and the active head claim live
  under one bounded owner lock; their combined count is at most 32. A recovered
  pending slot becomes a publication under that lock, so a full queue cannot
  strand a committed replay. An active lease retains the head slot; commit
  removes it, while drop releases the claim in place without reordering.
  Subscriber generation check and head claim are one linearization point: a
  claim that wins first remains owned, while a replacement that wins first
  prevents the stale subscriber from claiming. Capacity is strict FIFO: no
  existing pending entry, publication, or active lease is evicted to admit a
  newcomer. At capacity, a newly materialized request is explicitly cancelled
  with a private-data-free protocol terminal and outgoing cancel; an unknown-
  device newcomer is not retained and does not schedule a key query. Sync cursor
  advancement never silently loses a materialized product delivery. Cache
  insertion decides existing-versus-inserted in
  one critical section, and a same-flow collision never upgrades unrelated
  cached provenance.
  Koushi has no raw to-device verification handler. It commits a typed lease
  only after its product observer channel accepts an actionable request, and it
  commits terminal/non-actionable heads immediately so they cannot starve the
  FIFO. Generic SDK raw handlers remain independent compatibility fanout:
  cancellation after only some handlers finish may repeat them on redelivery.
  Transport is at-least-once, keyed by stable `(sender, flow_id)` identity;
  `AccountActor` owns product idempotence using the full incoming
  `VerificationTarget` (peer and device) plus SDK flow id. Only an exact
  target-and-flow replay is ignored; the same flow id from a different peer or
  device is a conflict and is explicitly cancelled. Replayed SAS continuations
  are no-ops; distinct conflicting SAS handles are explicitly rejected without
  exposing raw SDK errors. An active own-user verification, including its
  pre-SAS request phase, owns the shared verification continuation and observer
  slots. Because that handle has no incoming target/flow identity available for
  replay matching, every incoming request during the own-user flow is an
  explicit conflict cancelled before any handle or observer replacement.
  Delivery and wrapper `Debug` implementations are constant/redacted and never
  delegate to request handles, owner state, clients, accounts, devices, or
  identity keys. Pending query state is explicit: `NeedsQuery`,
  `QueryInFlight`, `WaitingForExternalUpdate`, response-claimed, or
  replay-claimed. A response RAII claim is acquired before device-key response
  processing begins, including its durable commit and later cache/lock awaits.
  Cancellation or error anywhere in that window returns only claimed entries to
  `NeedsQuery`; the claim is response-token-scoped, so a failed response cannot
  reset or steal a newer same-sender response's claim. Normal still-missing
  completion explicitly transitions its entries to `WaitingForExternalUpdate`,
  so duplicates neither strand nor reschedule work.
  Overlapping responses record a per-entry committed-update generation even
  when another response owns replay; that owner must observe and replay the
  deferred commit before it may enter `WaitingForExternalUpdate`.
  Session replacement has the same ordered-owner rule. Soft-logout reauth stops
  and joins the old Account forwarder plus the SDK typed-lease worker before
  installing an observer on the new client. Removing the room handler prevents
  new dispatch; already-dispatched room-handler futures are owned and awaited by
  the SDK sync dispatch, and the old `SyncActor` stop-and-join is their session-
  replacement settlement barrier. Every observer-to-actor message carries the observer's session
  generation and is accepted only while that generation and an active session
  still match. A full actor mailbox send is raced against stop with stop
  priority; observer join has a bounded abort fallback and awaits abort
  settlement. Dropping a stop sender without awaiting the old task is not an
  ownership barrier.
  Manual one-shot sync is admitted only when that SDK client has no continuous
  or restricted sync owner: `AccountActor` rejects it before routing while a
  restricted owner is active, and `SyncActor` rejects it before any SDK call
  while a continuous owner or owner artifact remains.
  A filtered verification-only sync always requests `SyncToken::NoToken` and
  sets the SDK's opt-in `save_sync_token(false)` contract. The response still
  commits crypto, device, account-data, and to-device state and runs handlers,
  but its filter-scoped `next_batch` never replaces the persisted global room
  cursor. A fresh store therefore remains tokenless; a restored account keeps
  its previous canonical cursor across restricted sync, process shutdown,
  account switching, and SQLite reopen. The normal Simplified Sliding Sync
  owner reuses that canonical cursor directly, with no parallel in-memory taint
  ledger or repair baseline. Server-family labels, empty local room lists, retries, and longer
  waits are not cursor-provenance evidence.
  Headless E2EE QA that needs a device-readiness barrier performs a read-only,
  `qa-bin`-only user-key refresh and requires the exact device to be present
  before acknowledging. The receiver-side acknowledgement causally precedes a
  fresh device's verification request as well as encrypted sends; it does not
  create a verification flow as a probe. Multi-party waits select the relevant
  event streams against one absolute deadline rather than polling snapshots.
  Composed QA scenarios carry participant ownership explicitly: a role already
  logged in and syncing earlier in the scenario is borrowed by later stages and
  is neither duplicated nor cleaned up there. A focused scenario with no prior
  participant creates, bootstraps, owns, and cleans up exactly one instance.
  Ownership begins before a fallible login submission, not after the first
  successful post-login checkpoint. Cleanup therefore distinguishes an
  unsubmitted runtime, a submitted provisional session, and a keyed logged-in
  session; every owned role attempts the strongest available logout barrier
  before connection drop and runtime shutdown. Cleanup is best-effort across
  all owned roles so one failure cannot strand the remaining participants.
  Logout event streams are wake signals only: timeout, lag, or closure is
  followed by one final authoritative `SignedOut` snapshot observation against
  the original deadline. Helpers must not infer a gate from timing or
  manufacture another device for a role the scenario already owns.
  Closed cancellation diagnostics may expose only a fixed cancellation kind
  and whether cancellation originated locally, never raw protocol text or
  identifiers. The local core `e2ee_trust` proof exercises same-user
  two-device SAS verification, cross-signing bootstrap, passphrase-backed
  key-backup enable, encrypted seed-room backup upload, wrong-secret restore
  failure, successful joined-room restore on the second device, and identity
  reset through the sole Simplified Sliding Sync core leg on disposable local
  Tuwunel and Synapse before GUI wiring. E2EE correctness must not depend on the
  server label. No design doc
  may claim exhaustive backup-wide restore
  until the exact supported restore scope is proven or split into an explicit
  follow-up.

### Initial outbound Megolm delivery

For a newly created outbound Megolm session, the SDK's standard pre-share is the
authoritative production path and remains unconditional for encrypted sends. It
uses the normal `/keys/claim`, signed one-time/fallback-key handling, per-device
share-state update, encrypted `m.room_key`, recipient key-request and verified
device-gossip recovery, and configured backup recovery. Homeserver acceptance
commits share state but never means recipient decryption acknowledgement.

Recent outbound Megolm creation/rotation attribution is diagnostic-only. The
anonymous exported-diagnostic ledger remains runtime-local: it retains closed
reasons and anonymous room/session ordinals outside the general diagnostic
ring, is count-bounded, reports its own eviction count, and resets with
account/crypto-runtime replacement. Separately, the crypto layer persists an
exact bounded `(room_id, session_id) -> closed reason` ledger in the account's
encrypted SDK crypto store when a new outbound session is created. It restores
that ledger with the crypto machine so local Encryption details survive process
and account-runtime replacement. Missing, legacy, corrupt, or evicted evidence
is reported as unavailable and never blocks encryption or sending. Local
Encryption details for an event sent by the current device may query the exact
room/session only inside the trusted Rust/SDK boundary and receive a closed
reason; React receives only that presentation enum. Raw identifiers from the
persisted ledger never enter exported diagnostics, logs, `Debug`, QA tokens, or
the WebView, and no reason is reconstructed from aggregate counters, visible
event dates, fingerprints, or timing. Hard logout and local-data deletion remove
the ledger with the crypto store. Attribution does not change rotation, sharing,
recipient, or retry behavior.

Outbound encrypted sends follow the stock Element X / matrix-rust-sdk sequence:
synchronize room members when needed, query untracked or dirty device keys, call
`preshare_room_key` exactly once, then encrypt. Koushi adds no current-generation
readiness fence, repeated or duplicate pre-share, initial-share repair, fixed-
delay post-send re-share, manual share-index-0/resend-index-0 control,
original-recipient ledger, repair timer, or wake listener. An explicit encrypted-
room debugging control may call stock `matrix_sdk::Room::discard_room_key()` so
the next ordinary send rotates normally; it adds no sharing, retry, recipient,
or send-path state. The send path has one share step and no Koushi retry window
between sharing and encryption.

Upstream rotate-on-full-member-reload remains intact. Normal receive-side
recovery uses Matrix key requests, verified-device gossip, configured backup
lookup, and decrypt retry. Homeserver acceptance of `m.room_key` is diagnostic
evidence only and is never presented as recipient decryption proof. Read-only
initial-share and rotation diagnostics may observe the stock path when they do
not add state or control flow to it; diagnostics that exist only for deleted
repair mechanisms are removed.

### Mandatory recoverable Secure Backup

Device verification and Secure Backup readiness are independent Rust-owned
admission facts. Verification starts the normal sync owner so receiving and
local decryption can continue. Reading and writing are separate admissions
(#1737): a currently-ready restored session may read its cached rooms and
messages before the run's first committed response and while inspection is
pending or has ended inconclusively with a retryable connectivity failure,
while every user-content send stays closed until this gate is operational.
Rust projects that split (`ConversationAccess`) and refuses send-family commands
itself, so no renderer decides it. The desktop shell renders that projection
(#1748): the readable states open the normal shell with a provisional-cache
warning and a separate send-blocked reason, the states Rust keeps closed keep
their blocking screen and its recovery/diagnostics actions, and no React timer,
ref, or backup copy decides admission. `AppState.secure_backup_gate` remains
blocking for sending until `koushi-sdk` has established that Recovery is
complete and the existing
trusted backup is enabled locally. Pending room-key upload is observed as
health/progress after that authority is established; it does not keep the
normal shell hidden or close ordinary encrypted sending. A transient failure
before initial authority is established remains blocking for sending, and it
keeps a bounded re-inspection on the same jittered exponential backoff the
post-authority retry uses (5 seconds through 5 minutes) instead of waiting for
a user action; a non-retryable failure (rejected credential, key or backup
mismatch) stops retrying. Nothing on that path may open sending: the only
admission change is a completed inspection that positively reports a ready
backup, so a retry that answers "no server backup", "recovery required", or
another failure leaves the gate blocking. The same retry is exposed as an
explicit re-check in the send-blocked notice and in Settings, plus a throttled
re-check when the window regains focus, and the Key backup rows in Settings
derive their value from this gate in both directions — usable when the gate is
operational, not ready when it is not (#2086). Only a recorded failure Rust
calls non-retryable hides the re-check, because asking again cannot change that
answer. React never infers readiness from a click or from backup existence
alone.

An existing backup without its local decryption key is recovered in place.
Automatic setup is permitted only when the authoritative probe reports no
server backup. Koushi never calls a destructive backup fix/reset path from this
gate. If backup was explicitly disabled, re-enabling requires a user action
which states that the account-wide setting also affects other Matrix clients.

Koushi encrypted user-content sends use only the SDK's normal encryption setup
and recipient-device key sharing sequence above. The SDK backup worker uploads
new and rotated Megolm sessions asynchronously. Core continuously observes
backup state changes and runs a single-owner periodic inspection while the
verified session is active; a degraded backup is visible and diagnosed but does
not turn an otherwise valid encrypted send into `NotSent`.

## Room Timeline Gap Repair

Room timeline continuity is a Rust-owned, proof-based contract. The Matrix SDK
owns opaque pagination tokens, persisted linked chunks, targeted cache mutation,
deduplication, and boundary/start validation. `koushi-sdk` exposes only a
token-free Rust adapter. SDK gap descriptors are snapshot-scoped actor-private
values; they never enter `AppState`, IPC, diagnostics, or Koushi persistence.

Core owns one generation-guarded repair scheduler per room and projects
`Unknown`, `Inspecting`, `Healthy`, `Incomplete`, `Repairing`, or
`FailedIncomplete`. `Healthy` requires an SDK continuity proof. Live sync,
local emptiness, edge pagination completion, and visually adjacent event rows
are not continuity proofs. Restart and reconnect re-inspect rather than restore
opaque handles.

Viewport observation is an explicit scheduler wake-up, not a repair decision.
Core selects the projected gap intersecting the viewport, falling back to the
gap nearest the live edge, and queues an automatic inspection only when that
candidate or its relation changes. Repeated observations of the same candidate
are idle. A wake that arrives during an active inspection or an outstanding
Core relay/display-projection commit remains queued and is released by the
exact actor/timeline/repair/batch-fenced internal commit signal. DOM paint and
renderer acknowledgements are never scheduler prerequisites.

Room live-edge recovery is a distinct bounded scheduler intent, not a
relaxation of viewport-driven automatic repair. After the initial Core
projection commit, and again when the actor-private live-edge target changes,
Core may repair the newest SDK descriptor even when its raw boundary
is an aggregated relation with no standalone row. This intent reveals at most
one cached chunk per request, has a small actor-generation batch ceiling, and
stops on unchanged topology or zero progress. It never invents a gap row or
causes unrelated historical gaps to become ordinary automatic work.
Simplified Sliding Sync supplies both retained per-room commit observations and
a retained global response-commit fence published after event-cache topology
mutation.
When the current response contains an active room, room-entry repair may admit
only that response's exact opaque gap. When the global fence proves that an
active room was omitted from the incremental response, Core may authoritatively
inspect persisted topology and admit only its newest gap as the same bounded
live-edge intent. An explicit update for the room with no timeline gap still
closes the intent; omission is not inferred from a timeout or pre-commit room
update broadcast.
When that intent first selects a projected descriptor, it remains live-edge
work after the exact actor/timeline/repair/minimum-batch internal projection commit. It downgrades to ordinary automatic repair
only after a joined/start-reached descriptor was actually selected by the
unprojected live-edge fallback, so repairing another visible gap cannot discard
the live-edge recovery target.

Timeline gaps cross the WebView boundary only as Rust-positioned, content-free
rows with coarse state. React renders those rows, reports presentation-only
viewport facts, preserves the viewport anchor while repair diffs apply, and
dispatches typed retry/navigation commands. It must not infer gaps, construct
tokens, select cache boundaries, or synthesize **Start of conversation**.

Manual, live-edge, and automatic repair share the same bounded scheduler.
Normal product
paths must never repair by removing a room event cache. Failure, cancellation,
stale generations, and unsupported missing-token recovery preserve existing
events and expose a retryable incomplete state. Candidate-driven automatic
repair retains the zero cached-chunk budget; viewport motion cannot silently
turn it into cache hydration or an unbounded background backfill loop.
Selecting a room is not demand for its stored history: automatic repair never
selects a gap without a projected boundary, and spends at most four batches on
gaps outside the viewport per user demand (selection, a gap newly brought into
view by its row or the visible row range, or a manual retry), whether or not they
make progress. Scroll-back, jump, and manual retry reach deeper history (#2701).

Every SDK gap-repair publication is causally tagged through the UI timeline
relay. Core fences continuation on the exact actor/timeline/repair/minimum-batch
`GapProjectionRelayed` commit containing the final tagged publication, not on
whichever live batch happens to arrive next. The SDK UI layer settles each tag
at its observable Core boundary: filtered repairs with no remote item report no
projection, while aggregation-only repairs emit one tagged remote-item barrier.
Gap-only cache reveals likewise report that no projection was published. A
lag-triggered `InitialItems` replay repairs renderer transport independently;
Core repair continuation never waits for that replay, WebView application,
renderer layout signal, or DOM paint. If the observable update is lost to
a lagged SDK subscriber, Core bounds the internal relay settlement wait and
exposes a retryable repair failure instead of leaving the timeline permanently
`Repairing`.

## QA Model

QA is layered; GUI automation is the last and weakest layer, never the
primary correctness gate.

1. **Unit tests** — network-free: routing, redaction, unauthenticated command
   rejection, state transitions with fake ports, normalization, reducer.
2. **Local homeserver QA** — disposable Tuwunel/Synapse servers, synthetic
   users, the `koushi-qa` headless binary speaking `koushi-protocol`
   `CoreCommand`/`CoreEvent` through Core (never direct SDK wrapper calls).
   Covers login, sync, room/space create, invite receipt,
   invite accept/decline, DM start, bidirectional messaging, room list, logout
   cleanup, and stdout/stderr redaction through the sole Simplified Sliding Sync
   engine.
3. **Real homeserver QA** — required before GUI-level confidence claims:
   HTTPS login, recovery, encrypted store restore, sync lifecycle, room list,
   timeline, send, search smoke, logout, account switch.
4. **Headless UI tests** — the frontend runs in a plain headless browser
   (Vite dev server + mocked Tauri IPC) against fake `CoreEvent`/snapshot
   streams. This layer owns React UI behavior: timeline diff application,
   generation handling, scroll anchoring and DOM scrollback behavior, command
   invocation shapes, right-panel/settings/search interactions, and responsive
   layout states. It runs without any native window or OS keychain access.
   The current canonical harness is Playwright headless Chromium via
   `npm --prefix apps/desktop run test:ui-headless`; WebdriverIO/Tauri
   browser mode is allowed only after a package spike proves it keeps the
   same no-native-app property.
5. **GUI smoke** — a deliberately minimal, last layer for what only the
   real Tauri app can prove: native window behavior, real IPC, webview
   integration. Subject to the automation rules in the policies document.
   Agents drive GUI design and testing as far as possible without a visible
   window: headless browser first (layer 4), and — once a Linux lane
   exists — the real Tauri app under a virtual display (Xvfb +
   `tauri-driver`, which supports Linux/Windows but not macOS), unattended.
   macOS-specific behavior (WKWebView, OS menu accelerators, Keychain
   prompts) stays a minimal attended smoke coordinated with the user —
   never unattended agent verification. If the virtual-display lane proves
   valuable, moving primary GUI development/testing to Linux is an accepted
   option.

**Implementation workflow: headless-first, local-server-first.** New Matrix
behavior lands in `koushi-core`, is exercised by `koushi-qa` through
`koushi-protocol` `CoreCommand`/`CoreEvent` against disposable local
Tuwunel/Synapse homeservers (and real homeserver QA where that gate applies),
and only then is wired through
Tauri into React. Matrix behavior must not be introduced first in GUI or Tauri
code and back-filled into core later.

QA waits on events, never on fixed sleeps. QA asserts on `CoreEvent` and
`AppStateSnapshot`, never on logs. Diagnostics are structured, redacted, and
not a source of truth.

## Phase 10+ Product Surface Roadmap

The headless core runtime is complete through Phase 9 cleanup. Product UI work
keeps the same QA hierarchy.

- **Phase 10:** harden the headless browser harness and IPC mock so the real
  app shell can be mounted under fake `CoreEvent` and snapshot streams.
- **Phase 11:** complete the thread model core-to-UI path headless-first.
- **Phase 12:** build the three-pane product surface, right panel, settings,
  search, shortcut, and responsive UI behaviors in React, verified headless.
- **Phase 13:** complete remaining transport integration hardening on Linux as
  the primary agent environment; still no native GUI launch.
- **Phase 14:** build the Linux virtual-display real-Tauri lane for native
  window, IPC, menu, and WebKitGTK behavior under Xvfb + `tauri-driver`.
  macOS-specific WKWebView/menu/Keychain checks remain attended only.
- **Phase 15+:** finish desktop interaction completeness, E2EE trust
  implementation and GUI, performance/soak, distribution hardening,
  platform credential-store evidence, signing/notarization, and release.

## Account And App Settings Presentation

All of these surfaces follow the
[macOS native window controls and overlay layout contract](../../REPOSITORY_RULES.md#macos-native-window-controls-and-overlay-layout).
The shared presentation primitives own safe-area placement, including nested
dialogs and pre-sign-in surfaces.

Account Settings and App Settings open as a modal in the browser top layer,
above the three-pane workspace. They do not occupy or resize the contextual
right pane. The dialog has a left category list and a separately scrolling
selected page on the right; both fit within the viewport. Category selection
and modal visibility are transient presentation state; all setting values and
update results remain Rust-owned. Keyboard reference and send-key preferences
belong to App Settings. Help offers the public repository URL, a copy action,
and a short instruction to ask an AI assistant. It must be usable before
sign-in and must not collect or copy account details or messages.


## Direct Recent Activity reads (#1550)

Core exposes a private read operation over its existing ActivityProjection Recent
stream even when the GUI Activity pane is closed. It neither opens Activity nor
starts its resolver. The existing projection owns eligibility, ordering and the
200-row bound. Recent is observed, finite history independent of read state;
unknown read state is explicit, never inferred from unread=false on Recent rows.
The operation never reduces navigation, emits GUI events or sends receipts.

The MCP host paginates immutable snapshots with random opaque server-side handles,
bound to caller, explicit account, exact runtime/session and normalized room/time
query and page limit (1..100, default 50). Snapshots expire after 120 seconds; retain
at most 16 snapshots, 200 rows each, 8 MiB total, and at most 4096 Unicode scalars of
preview per row with explicit truncation. Every page rechecks read permission,
current session and joined-room eligibility; changed scope invalidates continuation.
Malformed/expired/mismatched cursors return typed resync_required errors. Results
expose snapshot time, bounded observed coverage, truncation, content availability
and continuation. Exhaustion makes no claim of complete Matrix history. Restart
invalidates cursors; fresh reads cannot recover evicted history.

### Demand-driven timeline projections (#2795)

A timeline actor owns the derived state its consumers read on demand; no
derived preview or dependency cache is shared across accounts or persisted.

- **Preview projections.** `PreviewProjectionCache` is keyed by event identity
  and a deterministic digest of the preview inputs (body, formatted HTML/plain
  text, spoiler spans, mentioned user ids, media filename). It is bounded
  (`PREVIEW_PROJECTION_MAX_ENTRIES`) and FIFO-evicts only within the owning
  actor. Activity rows and thread-root activity consume the same projection, so
  an unchanged event is never re-parsed for an unrelated batch. Exact
  eligibility uses a non-allocating predicate for a non-whitespace body and
  falls back to the content work only for an empty/whitespace source with
  spoilers or mentions. The last consumer is the timeline actor: drop or
  recovery releases the cache, and recovery starts from a clean cache and a
  fresh full rebuild.
- **Canonical Activity window.** The Room actor's `CanonicalActivityIndex`
  orders the eligible, hidden and redacted identities of the retained timeline
  (newest first, then event id) and keeps the 120 newest eligible rows, which are
  exactly the rows `AppActor` holds for the room; the rest is an identity-only
  reserve. A committed batch feeds it the rows `BatchDelta` names. The index
  looks at those rows only, formats a preview only when its row enters the window
  or changes inside it, and takes the replacement of a removed, redacted or
  hidden row from the reserve through the committed rank map. It publishes
  `CanonicalActivityWindowChanged` with the entered, changed and removed rows and
  the changed redaction and hidden identities, and publishes nothing when none
  of these changed. Initial load, a visibility-policy change, a send-queue
  resync and recovery rebuild the index and publish
  `CanonicalActivityWindowReconciled`, the whole window; an initial-items replay
  publishes the same whole window from the index without reading a timeline row.
  The runtime's account-wide row bound may trim the window of the room that
  changed longest ago; that room's next whole window restores it.
- **Thread-root activity and unread indexes.** The Room actor's
  `RoomThreadActivityIndex` records root-to-reply identities, canonical roots
  and redacted event ids, updated from the committed batch's replaced and added
  rows (`BatchDelta`). A live batch visits only affected roots' replies through
  the committed rank map; initial/recovery loads rebuild the full bounded
  window. The shared `ThreadRootProjectionService` keeps per-root summary
  signatures, stored latest-sender identity and bounded records; a targeted
  thread read refreshes only that root, the scheduled recheck refreshes only
  outstanding roots (nonzero attention or a raced zero receipt), and a
  confirmed room leave forgets the room's attention. Retired roots never reuse
  a counter or identity.
- **Reply-quote dependencies.** `QuoteDependencyIndex` maps an original event
  id to the canonical rows quoting it and to the unresolved subset, updated at
  the committed batch and on local quote overlay. Batch resolution derives
  originals only for batch quote targets, changed originals and changed rows
  that have dependents, looking canonical rows up through the committed rank
  map. Republish visits only refreshed or unresolved dependents; an off-screen
  original edited in a batch still reaches its visible dependents. The bounded
  hydration ledger remains the failure/retry owner, and the ledger token fence
  and stale-generation guards are unchanged.
- **Position publication and recovery evidence.** A metadata-only committed
  `Set` batch (reactions, link previews, quote settlement, thread-summary
  overlay) leaves the position index's ranks, text totals and newest readable
  row unchanged, so it skips rebuilding every rank. Room history-recovery
  evidence tracks undecryptable event identities from the diff stream and only
  scans the SDK timeline to rebuild on a removal while UTD evidence exists; a
  no-UTD diff batch never scans the window, and resets/recovery snapshots
  rebuild from the authoritative items.
- **Account strip and renderer consumers.** `tabs_snapshot` derives each tab's
  small summary under the connection's snapshot borrow instead of cloning the
  whole account state, and a tab watcher wakes the strip only when its summary
  projection changes. A timeline view checks `TimelineModel::applies_to` before
  touching its list, viewport report or player set; relevant metadata-only
  updates repaint without list operations, and profile fingerprinting runs only
  for profile-changing Core events. Viewport link-preview planning skips the
  whole-window stale scan when no requested row left the screen (and settlement
  returns immediately with no outstanding requests), while keeping per-row
  cancellation, redaction and retry semantics. Activity closed, MCP Recent
  reads and visible rows still use the same projections and bounds.
- **Compact read receipts.** Live receipt summaries derive each represented
  display row's exact unique reader count and newest three readers directly
  from the maintained `ReceiptReaderIndex` entries. A single endpoint reads
  only the requested newest readers, plus at most one per ignored reader it
  holds; policy-hidden partners merge by user in
  one pass (newest timestamp, later source on a tie), own/ignored users are
  excluded, and the full reader paging window keeps its own revision/epoch.
- **Reducer bookkeeping.** `ComposerDraftStore` carries a unique local revision
  token (not persisted, ignored by equality) advanced only by real mutations;
  the AppActor compares that revision instead of cloning and comparing every
  draft on each action, and `publish_state_change` skips the full draft compare
  when the revision already differs. Thread badge room totals update from the
  changed root's delta, and room-list replacement rebuilds all room totals in
  one pass over `thread_unread`. An open scheduled-sends list recomposes only
  when an action can affect its store, active Space, Space membership or room
  list.
- **Account demand.** The account whose tab is selected is the only one with a
  reader. `AccountWorkScheduler` publishes the selected tab, and each timeline
  actor and manager reads it as its `AccountVisibility`. While another account's
  tab is shown, the fetches a timeline starts by itself wait: reply-quote
  originals, thread roots and thread aggregates, gap inspection with the repair
  that follows it, the live-tail refresh, the refill after a cache reset and the
  thread delivery diagnostic. Running link-preview requests are cancelled. An
  operation already on the network when the tab is hidden finishes its current
  step and starts no next one.
  Held work keeps its owner: the task, trigger or deferred start stays in the
  slot it would run from, so a cancellation, a replacement, a room switch or an
  unsubscribe drops it as it drops running work. When the tab returns, each held
  item starts once; a reply quote's attempt timeout starts then too. A topology
  snapshot is held beside the gap trigger and never replaces it.
  These never wait: sync, sends, reads and receipts, local thread-unread counts
  and badges, Activity rows, notifications, key recovery and automatic key
  requests, a command of the user or of MCP, and the first opening of a restored
  room. A hidden account's open room also goes on building its display
  projection; it is bounded by the display window and needs no network. A
  runtime without a tab, and every account before the first selection, counts as
  shown. Shutdown clears the selection without showing any account.
- **Room and viewport demand.** Within the shown account only the foreground
  room has a room actor with demand. A room left behind retires its actor, and
  what sync brings it is looked up when it is opened again. A pane that is not
  drawn (covered by Activity, Invites, Explore or, in a narrow window, by the
  thread) reports no viewport and withdraws its link-preview requests; it
  measures and asks again when it is drawn. A row that scrolls out stops being
  waited for, and is asked for again when it scrolls back while still pending.

## Memory-retention diagnostic sampling

Avatar export samples each account's published own-profile thumbnail state and
coarse failure kind, plus whether a Ready source still has retained bytes. It
borrows the published state without subscribing to events or cloning AppState;
cache presence uses a non-touching probe and cannot refresh LRU recency. State
and byte presence are a non-atomic observation, not a promise about later loads.
No profile identity, MXC, source reference, URL, or image content is exported.
Renderer recoverable-image hooks retain only saturating page-lifetime load/error
event totals. These include all hook users, not unique images or own-avatar-only
failures, and survive replacement of failed images by fallback initials. They
add no request, retry, timer, or eviction policy.

Diagnostic export observes each account's event broadcast without creating a
receiver or consuming events. It reports retained event count, receiver count,
capacity and a lower bound for inline event slots. Cached command connections
report `not_subscribed`; an absent or busy cached connection remains distinct.
For subscribed connections, unread position distance includes positions already
overwritten by the ring. Nested payload heap bytes remain explicitly unavailable;
inline slots are never presented as the broadcast's total retained heap.

Renderer export samples DOM counts, image natural-size RGBA8 reference sizes,
canvas backing-store reference sizes, live renderer-owned Blob URLs and timeline
store counts/text lengths. These are counts and representation-size estimates,
not WebKit allocator or GPU measurements. Repeated image sources are also counted
once in a separate estimate. DOM traversal covers the attached document, excluding
detached nodes and shadow roots; image estimates exclude CSS background images
and WebKit's internal caches. No DOM nodes, source URLs or message text survive
sampling. Object-URL accounting follows existing creation/revocation owners and
never changes their lifetime. Unsupported JS-heap, WebContent-footprint and GPU
measurements stay unavailable; sampling never forces collection or eviction.

## Causal navigation diagnostics (#1543)

Rust observes authoritative before/after account, Space and room state at every
reduction, including automatic fallback, clearing and reset. A closed cause/origin
enum and request correlation accompany admission and settlement; unrelated async
work is never attributed to the most recent command. Unknown origin is explicit.
Only session-local ordinal aliases, enums, booleans, counts and relative timing
enter the separately bounded navigation ledger. Raw or hashed Matrix identifiers,
content, queries, paths and secrets are excluded. Bounded alias lookup never reuses
aliases ambiguously within retained records. The diagnostic export includes ledger
retention and eviction counters separately from the general diagnostic rings.


## Shared Room and Space topic observation (#1571)

Topic edits use the exact m.room.topic permission (`can_change_topic`), separate
from aggregate settings permission. Rust continuously observes the latest
successfully loaded Room/Space settings target using the existing account room
update subscription and a local-only SDK topic/power-level read. No member fetch
or network poll is added. Session epochs and selected target fence observations;
observations preserve editor drafts and operation outcomes and never select a
settings target. Target replacement/session teardown retires the old demand.

Topic-write success additionally requires the exact acknowledged event to reach
the same SDK session's committed state. A temporary room-scoped committed-update
receiver bridges acknowledgement and local sync, using canonical end-of-timeline
state batches and local SDK state reads rather than typed timeline callbacks.
The operation then returns current SDK settings. This
keeps immediate close/reopen reads consistent without hiding later remote edits.

When an MSC4186 response includes a topic or power-level timeline event but omits
that requested canonical state entry, the existing SDK response owner can fetch
the full current event from the same homeserver before normal state processing.
It never copies timeline contents or replaces provided canonical state. Repair
is bounded to eight entries, concurrency two and two seconds per response;
failed or skipped repairs preserve regular sync without asserting confirmation.
The existing position guard orders this work with response commit, and HTTP work
does not hold the global store lock. This also covers remote description and
topic-permission updates without a second state owner.

The Space projection carries the same confirmed value (#1661): every room-list
update projects a Space's local SDK `m.room.topic` into `SpaceSummary.topic`, as
it does `join_rule`, so surfaces outside Space info follow remote description
edits without demanding settings. Space children carry the `/hierarchy` topic
(or the local cache's, for a locally known child) in `SpaceChildSummary.topic`.
An empty topic projects as `None`.


## Incoming in-room verification request recovery (#1534)

The SDK's existing bounded incoming verification owner retains both to-device
and in-room requests when sender-device keys are not yet available. Retained
identity includes sender and full room/transport-bound FlowId; a textual flow ID
collision across scopes is explicitly rejected, never resolved to another flow.
The existing key-query response attribution, expiry, ordered claim/rollback and
committed delivery fences remain authoritative. In-room receipt enables the
same key-query scheduler and recovery path; normal, late-decrypted and recovered
in-room requests use the SDK typed incoming delivery stream. The first-party
raw-room and resolved-UTD product delivery paths are retired; SDK late-UTD crypto
ingestion remains. No verification trust/conflict policy or second cache is added.

### Settings metadata demand (#1571)

A successful Room/Space settings read for an SDK-confirmed joined room also
admits that room as an explicit management demand through the existing
session-resident subscription coordinator. This demand is distinct from visible
room-list evidence. The Room actor validates the current session binding and
backend run generation (distinct from the local room-list projection counter);
the coordinator rejects stale generations and leave
fences, unions the room into its existing residency set, and uses ordinary
exact-set reconciliation. It never creates a second SDK subscription owner,
clears a leave fence, or changes membership. Repeated reads of a retained room
are subscription no-ops; a first subscription retains the existing encryption
invalidation/rotation behavior. Normal session teardown and successful leave
remain the residency retirement boundaries. Topic observation continues to read
current SDK state on the existing sync-update relay, without polling.

### Timeline mutation execution (#1482)

The TimelineManager owns one retained independently scheduled execution owner.
That owner polls SDK mutation futures even while manager or presentation mailboxes
are full. EditText, Redact, SendReaction and RedactReaction share FIFO per
(TimelineKey, actor generation, target event). Different views retain independent
SDK controllers; this migration preserves their existing observation semantics
and adds no cross-view freshness guarantee. Workers validate current target
content and own reaction presence (including pending local reactions) before
calling public SDK Timeline APIs. SDK local echoes remain authoritative.

At most 64 operations, including ingress, queued, active and timed-out execution,
retain permits. Each target has at most eight queued operations plus one active.
Admission is nonblocking; exhaustion produces correlated QueueOverflow. Each
request has one admission-relative 30-second settlement deadline, including while
queued. Expired queued work fails and releases its permit without executing.
Timed-out active work fails once but keeps its SDK future and permit until SDK
settlement, quarantining the target and allowing optimistic SDK rollback to run.
The SDK retry policy is unchanged and has no claimed finite total duration.

Queued invalid actor generations fail NotSubscribed before execution. Active
execution continues across unsubscribe/replacement; old controllers cannot
publish through the existing generation fences. Shutdown closes admission and
fails queued work, continues polling active SDK futures while presentation actors
are retired, then cancels and awaits the execution owner. Unexpected owner drop
aborts as a fail-safe. Drop-backed settlement guards ensure retained requests
receive at most one failure, including teardown. Workers never send completions
through actor/manager mailboxes.

Pending-send diagnostic correlation distinguishes coordinator insertion from
successful generation-fenced actor publication of a pending row. Broadcast
publication is not renderer receipt or paint. Renderer receipt is unobserved
without a separate transport acknowledgement; no display liveness inference may
be made from coordinator insertion alone. Diagnostics carry only opaque local
correlation, safe stage tokens and timing.

Timeline link-preview projection reads only the SDK's synchronized cached room
encryption state, never `latest_encryption_state` or another HTTP lookup. For
Unknown or missing room state, an explicit room override applies; otherwise both
global encrypted and unencrypted preview policies must permit previews. Known
room state keeps the corresponding existing policy. Unknown-state suppression
is reevaluated on the next diff, replay or policy projection; this introduces no
room-encryption observer and promises no immediate encryption-only repaint.
