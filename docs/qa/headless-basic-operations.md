# Headless Basic Operations QA

> Current contract (Issue #412, 2026-08-04): this document is retained as a
> historical record for the older multi-backend QA design. Real-server QA is
> retired. The active runner uses one Element X-compatible Simplified Sliding
> Sync engine only. Use
> `--server=tuwunel`, `--server=synapse`, or `--server=both`; `conduit`,
> `--core-backend`, `KOUSHI_QA_FORCE_SYNC_BACKEND`, and legacy fallback
> scenarios are rejected. For current commands, use the package scripts and
> `scripts/lib/local-homeserver-qa.test.mjs` contract.

The current QA contract covers two lanes:

- Local headless QA, verified through `CoreCommand`/`CoreEvent` only.
- Linux virtual-display client QA, using the real Tauri client under Xvfb.

Current GUI-operation policy: room creation, space creation, replies,
media/file sends and downloads, and other destructive Matrix operations are
iterated only against disposable local Tuwunel/Synapse homeservers.

## Local homeserver binary search path

Local homeserver runners start `conduit` and `tuwunel` by command name, using
the sanitized child process `PATH`. They do not probe a hidden absolute-path
list. The effective search order is the child process `PATH` order after any
agent-added prepends. Put disposable QA binaries in front of `PATH` before
local runs:

```text
/tmp/koushi-desktop-local-qa-bin        host fast lane, preferred
/tmp/koushi-desktop-local-qa-bin-test   host fallback/test binaries
/usr/local/bin                          Docker lane inside the committed image
%TEMP%\koushi-desktop-local-qa-bin      Windows/manual equivalent
existing PATH entries                   searched after the QA bin directories
```

The paths are operational search locations only; they are not product state,
not secrets, and not committed artifacts.

## Local headless lane

Run:

```bash
npm --prefix apps/desktop run qa:headless-basic:local
```

This lane runs against disposable local homeservers and must prove the full
basic-operations scenario set.

The `directory` lane additionally requires `room_address_preview_create_share=ok`,
`room_address_collision=ok`, `room_address_availability=ok`, and
`room_address_space_prefix=ok`: ordinary Core
room creation must match the Rust preview, its SDK sharing URL must join the
intended room, and duplicate creation must retain the typed alias-collision
failure. The advisory check must report the taken address in use with a
different, unchecked alternative, report an unused address available, and
clear back to idle. From a Space, the unedited suggestion must be `<space>-<room>`; reusing
the room-only address taken outside the Space must fail as `AliasInUse`, and the
Space-prefixed address must create a room with the same display name that is
linked to the Space (#1006). It also requires the #1023 tokens
`room_public_space_default=ok`, `room_unnamed_public_space=ok`,
`room_unnamed_alias_name=ok`, `room_unnamed_alias_conflict=ok`,
`room_unnamed_rename=ok`, and `room_public_space_private_choice=ok`: in a Space
made public, the Rust create-room default is public; an unnamed room with no
entered address is created public without `m.room.name` or an alias, linked to
the Space, and shown under the SDK-calculated name in the room list and the
Space's rooms; an entered address becomes the canonical alias that names an
unnamed room (the SDK shows its localpart); reusing it fails as `AliasInUse`;
naming the room later replaces the calculated name; and explicitly choosing
private creates a restricted Space room. The `live_signals` lane additionally
requires `ignored_user_history_recovery=ok`: both ignore and unignore must show a
Clear followed by the existing event's return, without a new message, restart or
viewport request. Both additions are also mandatory for `all`. The shared Node
QA token contract rejects missing checkpoints even when the child exits zero.

Required success tokens:

```text
safety=ok
login_sync=ok
credential_health=ok
fail_closed=ok
notification_candidate=ok
badge_state=ok
suppress_focus=ok
clear_badge=ok
invite_recv=ok
invite_accept=ok
invite_decline=ok
dm_start=ok
room_space=ok
directory_query=ok
directory_join=ok
room_settings=ok
moderation=ok
permission_guard=ok
space_access=ok
space_add_existing=ok
space_leave_children=ok
timeline=ok
hide_redacted=ok
activity_recent=ok
activity_unread=ok
activity_markread=ok
reply=ok
reply_quote=ok
anchored_backward_history=ok
anchored_forward_live_end=ok
anchored_live_tail=ok
pin_event=ok
pinned_state=ok
unpin_event=ok
mention_send=ok
markdown_send=ok
slash_command=ok
ime_guard=ok
thread_hidden=ok
thread_summary=ok
thread_recv=ok
thread_paginate=end_reached
send_media=ok
media_caption=ok
image_compress=ok
upload_staging=ok
media_gallery=ok
recv_media=ok
read_receipt=ok
fully_read=ok
typing=ok
presence=ok
live_signals=ok
edit_redact_search=ok
scheduled_capability=matches_server
scheduled_create=ok
scheduled_reschedule=ok
scheduled_cancel=ok
scheduled_fire=ok
send_fail=ok
resend=ok
cancel_send=ok
fifo=ok
unsent_restart=ok
e2ee_trust=ok
restore_cleanup=ok
```

`thread_summary=ok` is a strict Phase 11 signal: local core QA fails if the
server/SDK path does not surface a root `thread_summary` for the threaded
reply.

`reply_quote=ok`, `pin_event=ok`, `pinned_state=ok`, and `unpin_event=ok` are
the Phase A message-interaction proof. The core lane projects reply quote DTOs
and routes pin/unpin through Rust-owned room state before any GUI affordance is
considered. `anchored_forward_live_end=ok` (#1668) proves that the focused
timeline opened by the reply-quote jump paginates forward through more than one
`/context` page until the SDK reports its end, with the newest message in its
projection. `anchored_backward_history=ok` (#1675) proves that a jump into that
history paginates its focused timeline backward until a page adds the first
seeded message, which the target's `/context` page does not hold.
`anchored_live_tail=ok` (#1676) proves that once the forward end is reached,
Core reports `FocusedLiveTailReached` naming the newest seeded message, and that
a live message sent afterwards neither moves that tail nor closes the anchored
view; the renderer owns the return to live.

`directory_query=ok` and `directory_join=ok` are the Phase A public-directory
proof. The core lane creates a disposable public alias room through a Rust core
command, queries the homeserver public directory through `RoomCommand`, and
joins by alias/server through Rust-owned directory state. The lane must not
print room IDs, aliases, server names, query text, pagination tokens, or raw SDK
errors as success output.

`room_settings=ok`, `moderation=ok`, and `permission_guard=ok` are the Phase A
room-management proof; `space_access=ok` adds a Space's join-rule change and
its member-side refusal and sync (#935). `space_add_existing=ok` adds an
existing room version 12 room that only claims the Space as its parent through
Core `SetSpaceChild`, then reads the Space's `m.space.child` from the
homeserver with a disposable auditor device of the same user and requires
nonempty routing; a room created inside the Space must be linked the same way
(#1007). `space_leave_children=ok` leaves a disposable Space together with two
of its three joined rooms through Core `LeaveSpace`; the unselected child and a
room outside the Space named in the command must stay joined. The core lane creates a disposable management room,
loads Rust-owned settings/permission facts, updates a setting through
`RoomCommand`, rejects an unauthorized moderation command before SDK mutation,
and performs an authorized moderation action. The lane must not print room IDs,
user IDs, room names/topics, reasons, avatar URLs, or raw SDK errors as success
output.

`mention_send=ok`, `markdown_send=ok`, `slash_command=ok`, and `ime_guard=ok`
are the Phase A composer-semantics proof. The core lane sends typed
`MentionIntent` data through `TimelineCommand::SendText`, builds markdown/html
and `/me` emote content in Rust before SDK send, and verifies composing Enter
resolves to `CommitImeCandidate` rather than send or autocomplete acceptance.
The composer stage prints only these tokens and must not print mentioned Matrix
IDs, message bodies, raw SDK errors, or composer transaction/event IDs.

`send_media=ok`, `media_caption=ok`, `image_compress=ok`,
`upload_staging=ok`, `media_gallery=ok`, and `recv_media=ok` are the Phase A
media/file state-machine signals. The core lane sends a synthetic file through
`TimelineCommand::UploadAndSendMedia`, carries an optional caption on the same
media event, observes Rust-owned upload progress and local-echo media metadata,
verifies the Rust-owned image compression policy/variant/metadata-strip/
thumbnail-refresh contract without writing image data, proves Rust-owned
multi-file upload staging and room media-gallery projections, receives the
event on the second account timeline, and downloads it through a Rust-only
effect that emits only byte-count completion. The lane must not print
filenames, captions, MXC URIs, room IDs, event IDs, media bytes, encrypted
media keys/hashes, or raw SDK errors.

`read_receipt=ok`, `fully_read=ok`, `typing=ok`, `presence=ok`, and
`live_signals=ok` are the Phase A live-signal state-machine proof. The core
lane sends a read receipt, sets the fully-read marker, sends a typing notice,
and records a Rust-owned presence value through `CoreCommand`/`CoreEvent` and
`AppState.live_signals`. The current presence proof is a Rust-owned command and
snapshot contract; full network presence propagation stays in the Rust sync
backend policy when the SDK API path is finalized. Browser-headless GUI coverage
also seeds the Rust-shaped live-signal snapshot for receipt reader avatars and
asserts capped readers, initials/image fallback, overflow, and tooltip details
without React joining profile state locally. This stage must not print Matrix
room IDs, event IDs, user IDs, reader display names, avatar MXC URIs, message
bodies, or raw SDK errors. On
local SyncService homeserver legs, the typing check may use one bounded
debug/test `SyncOnce` on the observer account after `SetTyping` is acknowledged
because local sliding-sync typing delivery does not reliably wake the SDK room
typing observer. That nudge is part of the headless QA harness only; product
sync policy remains Rust-owned.

`activity_recent=ok`, `activity_unread=ok`, and `activity_markread=ok` are the
Phase A account-wide Activity proof. The core lane opens Activity through
`CoreCommand`, verifies Rust-owned Recent and Unread streams from timeline
observations plus room unread facts, and clears an unread room only by marking
that room read, which is the affordance the UI offers. This stage must not print Matrix room IDs, event IDs,
sender IDs, message previews, pagination tokens, or raw SDK errors.

`send_fail=ok`, `resend=ok`, `cancel_send=ok`, `fifo=ok`, and
`unsent_restart=ok` are the Phase A outbound send-queue proof. The core lane
inserts a local TCP proxy between the Rust runtime and the disposable
homeserver, drops proxy traffic to create recoverable SDK send failures, then
proves Rust-owned `TimelineItem.send_state`, guarded retry/cancel commands,
FIFO completion, and unsent local-echo survival across runtime restart. This
stage must not print Matrix room IDs, event IDs, SDK transaction IDs, message
bodies, raw SDK errors, or proxy connection details.

The Phase B browser-headless proof lives in
`apps/desktop/e2e/composer-send-queue-upload.spec.ts`. It seeds Rust-shaped
`TimelineItem.send_state` values through the app harness CoreEvent stream,
clicks the inline resend/delete/cancel controls and room-level resend bar, and
asserts only typed IPC dispatch plus later CoreEvent-driven DOM changes. React
must not relabel a `TimelineItemId::Transaction` row as failed/sending without
`send_state`, nor repair the row after a command response.

`invite_recv=ok`, `invite_accept=ok`, `invite_decline=ok`, and `dm_start=ok`
are the Phase A invite/DM state-machine proof. The core lane proves incoming
room/space invite projection into Rust-owned `AppState.invites`, accept/decline
commands, and direct-message creation/invite projection through
`CoreCommand`/`CoreEvent` only. This stage must not print Matrix room IDs, user
IDs, invite display names, or raw SDK errors. The SyncService room-list observer
must consume non-left entries so invited-room diffs wake the Rust projection
loop; joined-only observation can leave the invite snapshot stale.

Before PR2 removes Legacy Sync, both positive Sliding Sync invitation lanes
must finish green. These PR1-only lanes explicitly select SyncService through
the debug/test-only `KOUSHI_QA_FORCE_SYNC_BACKEND=sync_service` bypass. This is
solely to prove the real unfiltered `all_rooms` invitation path while the known
obsolete invite-only capability probe still misclassifies supported servers;
release builds cannot honor the override. PR2 deletes the probe, the override,
and the backend selector. Reproduce the CI matrix locally with these exact
commands:

```bash
npm --prefix apps/desktop run qa:headless-invites:tuwunel
npm --prefix apps/desktop run qa:headless-invites:synapse
```

`e2ee_trust=ok` is the Phase A E2EE trust signal. The core lane proves
cross-signing bootstrap, encrypted seed-room backup upload, passphrase-backed
key-backup enable, wrong-secret restore failure, successful joined-room restore
on a second same-user device, SAS verification, and identity reset through
`CoreCommand`/`CoreEvent` only. `e2ee_second_device_decrypt=ok` additionally
proves that a newly sent encrypted event can decrypt on the same user's second
verified device after recovery. `e2ee_multi_user_multi_device_decrypt=ok`
proves a new encrypted event can decrypt for the original sender's second
device and for another user in a fresh encrypted room. The runner must not
print account keys, verification target user/device ids, backup versions, room
ids, event ids, recovery secrets, or raw SDK errors for this stage. It is a
separate Rust-owned trust proof and runs after the ordinary room/timeline/search
operations in the aggregate local lane. The local runner registers separate
synthetic users for each core backend leg so the trust proof is not affected by
devices created by the SDK smoke lane. Until a broader SDK/public API path
exists, "successful restore" means recovery secret import plus currently
joined-room key hydration; the token must not be described as exhaustive
backup-wide restore.

The stricter recipient-device lane is opt-in:

```bash
npm --prefix apps/desktop run qa:headless-core -- --server=conduit --scenario=e2ee_trust --core-backend=probed --e2ee-recipient-second-device --timeout-ms=360000
```

That lane logs `e2ee_recipient_second_device_decrypt=ok` only after the
recipient user's second verified device decrypts a fresh encrypted event. It is
currently a Conduit proof. As of 2026-06-21, the same strict lane on Tuwunel is
a known local-server failure: the SDK send queue reports a recoverable send
failure after `/_matrix/client/v3/keys/claim` times out. Use
`KOUSHI_QA_RUST_LOG=matrix_sdk::send_queue=warn,matrix_sdk::room::futures=trace,matrix_sdk_crypto::session_manager::group_sessions=trace`
only for private local diagnostics; the runner writes raw logs under
`.local-secrets/headless-local-qa/` before rejecting public output that contains
SDK diagnostics.

For room/space checks, the core lane performs bounded `SyncOnce` refreshes
before asserting `rooms` vs `spaces`. Local homeservers can briefly report a
newly created or joined space as a plain room until the create state is folded
into the room-list projection.

### Timeline Stress Focused Gate

Use this opt-in local lane when changing timeline pagination, room-list
projection, space filtering, search-crawler backpressure, or any code that could
make room bodies disappear under load. It creates multiple spaces, multiple
rooms per space, two synthetic users, and multiple messages per room, then
asserts:

```text
stress_counts=spaces=2 rooms=4 messages=32
stress_space_scope=ok
stress_no_blank=ok
timeline_stress=ok
```

Successful Conduit procedure verified on 2026-06-20 JST:

```bash
npm --prefix apps/desktop run qa:headless-local -- --run --server=conduit --scenario=timeline_stress --core --core-backend=probed --timeout-ms=180000
```

Successful local Synapse procedure verified on 2026-06-20 JST:

```bash
npm --prefix apps/desktop run qa:headless-local -- --run --server=synapse --scenario=timeline_stress --core --core-backend=probed --timeout-ms=240000
```

Use the Synapse lane to approximate matrix.org homeserver semantics without
touching real accounts. The probed lane should initially report
`sync_backend_a=SyncService`; if Synapse later rejects the SDK SyncService stream
with an MSC3575 HTTP capability error, the product path must fall back to
LegacySync and still finish the stress tokens. Do not replace this with a forced
LegacySync-only pass.

Synapse stress diagnostics are split into seed and replay modes. The normal
run above creates the synthetic users/rooms/messages and writes an ignored local
fixture manifest under `.local-secrets/headless-local-qa/<run>/fixture.json`
next to the Synapse `data/` directory. When investigating timeline loading,
space filtering, or search-crawler contention, prefer replaying that fixture so
Synapse room-creation rate limits do not contaminate the read-path signal. The
local Synapse harness explicitly relaxes `rc_room_creation` for synthetic
seed generation, but matrix.org and other real homeservers must still be
treated as rate-limited compatibility targets.

```bash
npm --prefix apps/desktop run qa:headless-local -- \
  --run \
  --server=synapse \
  --scenario=timeline_stress \
  --core \
  --core-backend=probed \
  --fixture-run=<local-headless-qa-run-directory-name> \
  --timeout-ms=90000
```

`--fixture-run` copies the saved Synapse `data/` directory into a fresh ignored
run directory before startup and logs in with the saved synthetic fixture
accounts. It does not mount the source fixture directly. The core binary then
sets `KOUSHI_QA_STRESS_REPLAY_EXISTING=1` and performs a read-only replay:
existing spaces are selected, their scoped room lists are checked, room
timelines are subscribed, and backward pagination scans for blank visible event
rows. Replay must not create rooms, create spaces, invite users, or send
messages.

The lane is intentionally `--core` only. It must not print room IDs, event IDs,
message bodies, Matrix user IDs, transaction IDs, or raw SDK errors. A failure
with `remaining_body_count` or missing `stress_space_scope=ok` is a product
regression candidate, not a silent skip. Fix the core/runtime path or the
homeserver harness root cause before claiming the stress gate is green.

Known successful root-cause shape for the 2026-06-20 blank-timeline/space-scope
regression:

- The SDK snapshot must read direct `m.space.child` state from spaces and expose
  child room IDs.
- Core normalization must union direct space child IDs with rooms'
  `m.space.parent` IDs for both `SpaceSummary.child_room_ids` and
  `RoomSummary.parent_space_ids`.
- The stress waiter must keep paginating backward while expected bodies are
  missing; one pagination batch is not enough on every homeserver/backend.
- The stress lane must wait for live sync projections (`RoomListUpdated`,
  `StateChanged`, timeline diffs) and must not mix manual `SyncOnce` calls with
  the running SyncService backend.

Focused local proof:

```bash
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=e2ee_trust --core --core-backend=probed --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=invites_dm --core --core-backend=probed --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=directory --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=room_management --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=media --core --core-backend=probed --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=live_signals --core --core-backend=probed --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=activity --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=composer --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=credential_health --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=native_attention --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=scheduled_send --core --core-backend=probed --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --server=conduit --scenario=send_queue --core --core-backend=both --timeout-ms=240000
npm --prefix apps/desktop run qa:headless-local -- --run --server=conduit --scenario=timeline_stress --core --core-backend=probed --timeout-ms=180000
npm --prefix apps/desktop run qa:headless-local -- --run --server=synapse --scenario=timeline_stress --core --core-backend=probed --timeout-ms=240000
```

Core Batch A adds focused Phase A token contracts before the aggregate lane is
expanded. These tokens are private-data-free and become required only in the
slice that implements the corresponding state machine:

```text
credential_health=ok
fail_closed=ok
notification_candidate=ok
badge_state=ok
suppress_focus=ok
clear_badge=ok
activity_recent=ok
activity_unread=ok
activity_markread=ok
ja_catalog=ok
cjk_normalize=ok
cjk_collation=ok
joined_room_restore=ok
scheduled_capability=matches_server
scheduled_create=ok
scheduled_reschedule=ok
scheduled_cancel=ok
scheduled_fire=ok
```

`credential_health=ok` / `fail_closed=ok` prove StoreActor-fed, Rust-owned
`LocalEncryptionState` transitions and kind-only credential-store failure
projection. The headless lane runs under the debug/test file credential-store
guard and must refuse to touch the OS keychain.
For Settings/Security Phase B, the browser-headless harness seeds Rust-shaped
`AppState.local_encryption` snapshots and Linux/macOS/Windows platform profiles.
It proves credential-store label/status rendering, recovery/reset affordance
visibility, and `probe_local_encryption_health` / `reset_local_data` dispatch.
React must not read OS/keyring errors, infer fail-open behavior, repair health
locally after a click, or clean stores through a React-local logout path. The
typed Rust reset command is the only GUI path for clearing current-account local
persistence and returning to a local signed-out snapshot.
`notification_candidate=ok`, `badge_state=ok`, `suppress_focus=ok`, and
`clear_badge=ok` prove Rust-owned native attention candidates and platform
capability mapping without message bodies or identifiers.
`activity_recent=ok`, `activity_unread=ok`, and `activity_markread=ok` prove the
Rust-owned Activity projection and room mark-read without leaking event identity
or previews. `ja_catalog=ok`, `cjk_normalize=ok`, `cjk_collation=ok`,
and `ime_guard=ok` prove Japanese/CJK catalog, normalization, ordering, and IME
send-vs-commit contracts.
`joined_room_restore=ok` proves the explicit #30 MVP restore scope from
Rust-observed joined-room hydration progress. It must not be described as a
backup-wide restore token.
`scheduled_capability=matches_server`, `scheduled_create=ok`,
`scheduled_reschedule=ok`, `scheduled_cancel=ok`, and `scheduled_fire=ok` prove
the Rust/core-owned scheduled-send queue. The lane selects an unencrypted room,
checks that Core projects the path the homeserver advertises in `/versions`
(printed as `scheduled_path=server_delayed_events` or `local_fallback`),
schedules/reschedules/cancels a future message, schedules a due message, and
observes Rust state removal plus timeline delivery without printing message
bodies, room IDs, transaction IDs, server handles, or raw SDK errors. Tuwunel
2.0 advertises `org.matrix.msc4140`, so it covers the AccountActor-owned
delayed-event path, including retiring the item once the server sends it
(#1973); the Synapse fixture does not, so it covers the local fallback timer.

### History export

The `room_history_export` core scenario is part of `all`. The Node QA token
contract also requires these tokens when the scenario runs alone:

```text
history_export_full=ok
history_export_period=ok
history_export_period_fallback=ok
history_export_utd_counted=ok
history_export_cancel=ok
history_export_space=ok
history_export_attachments=ok
history_export_resume=ok
room_history_export=ok
```

`history_export_full=ok` means the Rust-owned export of a fresh encrypted
room wrote Element's top-level object in Element's key order. Every sent
message is decrypted, no edit, reaction, or redaction event appears, and the
counts in `AppState.history_export` match the room's `messages.json` in the
export folder.
`history_export_period=ok` means a `[start, end)` export equals the full
export restricted to that range. `history_export_period_fallback=ok` means a
period after the room, where `timestamp_to_event` finds no event, falls back
to reading the whole visible history and writes an empty file. A period
before the room also writes an empty file; the informational
`history_export_period_bounded=true` means the seek and the margin cutoff read
fewer events than the full export (`false` means the server could not seek).
`history_export_utd_counted=ok` covers
disposable user C, whose device is denied one room key: C's export contains
that message as `m.bad.encrypted`, keeps the messages sent after C joined
decrypted, and the Rust result counts every placeholder. `history_export_cancel=ok`
means a stopped export settles as stopped and leaves no partial room folder.
`history_export_space=ok` means a Space export lists its joined rooms,
completes them, writes a table of contents naming them, and leaves out a
direct message added as a child. `history_export_attachments=ok` means an image
uploaded to the encrypted room is saved byte-for-byte decrypted with a JPEG
thumbnail. `history_export_resume=ok` means exporting the same folder after a
room joined the Space exports only that room and leaves the earlier rooms'
files untouched. Export folders hold only synthetic QA messages
in the per-run QA data directory and are deleted when the stage ends. No path,
identifier, or body is printed.

## Headless browser IPC-contract lane

Run the full headless browser tier:

```bash
npm --prefix apps/desktop run test:ui-headless
```

Focused E2EE trust GUI proof:

```bash
cd apps/desktop && npx playwright test e2e/security-e2ee.spec.ts -g "E2EE trust controls"
```

Focused E2EE key-management GUI proof:

```bash
cd apps/desktop && npx playwright test e2e/security-e2ee.spec.ts -g "security settings drive Rust-owned room-key transfer"
```

This browser-headless proof drives the real Account Settings key-management forms
over mocked Tauri IPC. It asserts typed `export_room_keys`, `import_room_keys`,
`bootstrap_secure_backup`, and `change_secure_backup_passphrase` dispatch,
Rust-shaped key-management snapshot updates, and recorded IPC redaction for
file paths, passphrases, and recovery secrets. React must not parse room-key
files, synthesize the Matrix/Element key-export envelope, keep passphrases in
state, or display recovery-key material.

Focused scheduled-send GUI proof:

```bash
cd apps/desktop && npx playwright test e2e/composer-send-queue-upload.spec.ts -g "scheduled send UI"
```

This browser-headless proof drives the real Composer `Send later` control and
the scheduled-message list over mocked Tauri IPC. It asserts typed
`schedule_send`, `reschedule_scheduled_send`, and `cancel_scheduled_send`
payloads, then waits for Rust-shaped `TimelinePaneState.scheduled_sends`
snapshots before rows appear, change time, or disappear. React must not keep a
scheduled-message map, run a browser timer, call Matrix delayed-event APIs, or
remove scheduled rows locally after a cancel/reschedule click.

Focused media/file GUI proof:

```bash
cd apps/desktop && npx playwright test e2e/composer-send-queue-upload.spec.ts -g "attach control"
```

This lane mounts the full React app over mocked Tauri IPC. For E2EE trust Phase
B, it seeds a Rust-shaped `e2ee_trust` snapshot, drives Account Settings controls,
and asserts that the UI invokes the typed Tauri commands (`accept_verification`,
`enable_key_backup`, `bootstrap_cross_signing`, `reset_identity`,
`submit_identity_reset_password`) with Rust-owned flow ids. The test then checks
the returned snapshot state, not React-local state. The mocked IPC recorder must
redact password fields, and visible assertions must avoid verification target
user/device ids.

For media/file Phase B, the harness uses a plain hidden `<input type="file">`
and Playwright `setInputFiles()`; do not open a native file dialog in headless
tests. The GUI proof asserts file selection invokes `stage_upload_bytes`, caption
edits go through the Rust-owned Upload attachments staging dialog, and one Send
invokes `send_prepared_uploads` with the staged caption and the renderer
admission tokens, leaving the typed composer draft in place (#1130). There is no
direct renderer upload command and no separate `send_text`
dispatch; `download_media` keeps its typed command shape. It also covers
paste/drop staging and the Rust-owned room
media gallery/viewer projection. It then injects Rust-shaped `TimelineEvent` payloads to
render media metadata, caption body, and progress. Local echo rows use the
canonical transaction DOM id prefix from `timelineItemDomId`, e.g.
`data-item-id="txn:desktop-media-1"`. Do not assert on or render MXC URIs,
encrypted media keys/hashes, downloaded bytes, real filenames, room IDs, or
event IDs.

For Activity Phase B, the harness seeds Rust-shaped `AppState.activity`
snapshots. It proves the Activity rail entry, Recent/Unread tabs, row order as
provided by Rust, pagination cursor dispatch, focused-context row opens, and
mark-read command shapes. Viewing Unread must not dispatch mark-read, and rows
must remain visible after `mark_activity_read` until a later Rust-shaped
snapshot removes them. React must not sort, filter, synthesize unread
membership, or locally repair Activity streams.

For timeline navigation Phase B, the browser-headless harness seeds
`TimelineEvent::NavigationUpdated` and drives the real `TimelineView` DOM. It
asserts `observe_timeline_viewport`, first-unread/bottom pills rendered from the
Rust snapshot, and `open_timeline_at_timestamp` dispatch from the date picker.
The Linux virtual-display lane is `--scenario=local-timeline-navigation`; it
uses a disposable local homeserver, a helper user, and the real WebView to prove
the unread jump, bottom jump, and timestamp-to-focused-context path:

```bash
PATH=/tmp/koushi-desktop-local-qa-bin:$PATH \
  npm --prefix apps/desktop run qa:linux-gui -- \
    --scenario=local-timeline-navigation \
    --server=conduit \
    --skip-build \
    --artifact-dir=artifacts/linux-gui-local-timeline-navigation-fast \
    --timeout-ms=180000
```

Success tokens are `gui_local_timeline_unread_jump=ok`,
`gui_local_timeline_bottom_jump=ok`, and `gui_local_timeline_date_jump=ok`.
The lane must not print Matrix room IDs, event IDs, user IDs, message bodies,
or raw SDK errors.

## matrix.org compatibility lane (retired)

This lane is retired. Use the disposable local Tuwunel/Synapse lanes above.

## Linux virtual-display client lane

This lane exercises the real Linux Tauri client on a virtual display and uses
the local homeserver setup for product-integration verification.
The committed Docker lane image bundles the runnable `conduit` and
`tuwunel` binaries plus `zstd`/`unzstd`, so the local-homeserver scenarios can
run entirely inside the container.

Run the local-client lanes:

```bash
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-login --server=conduit --artifact-dir=artifacts/linux-gui-local-login --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-send --server=conduit --artifact-dir=artifacts/linux-gui-local-send --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-create-room --server=conduit --artifact-dir=artifacts/linux-gui-local-create-room --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-create-space --server=conduit --artifact-dir=artifacts/linux-gui-local-create-space --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-logout-relogin --server=conduit --artifact-dir=artifacts/linux-gui-local-logout-relogin --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-spaces-nav --server=conduit --artifact-dir=artifacts/linux-gui-local-spaces-nav --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-invites-dm --server=conduit --artifact-dir=artifacts/linux-gui-local-invites-dm --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-reply --server=conduit --artifact-dir=artifacts/linux-gui-local-reply --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-media --server=conduit --artifact-dir=artifacts/linux-gui-local-media --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-room-tags --server=conduit --artifact-dir=artifacts/linux-gui-local-room-tags --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-room-management --server=conduit --artifact-dir=artifacts/linux-gui-local-room-management --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-activity --server=conduit --artifact-dir=artifacts/linux-gui-local-activity --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-explore --server=conduit --artifact-dir=artifacts/linux-gui-local-explore --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-message-actions --server=conduit --artifact-dir=artifacts/linux-gui-local-message-actions --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-pins --server=conduit --artifact-dir=artifacts/linux-gui-local-pins --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-saved-messages --server=tuwunel --artifact-dir=artifacts/linux-gui-local-saved-messages --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-stickers --server=tuwunel --artifact-dir=artifacts/linux-gui-local-stickers --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-polls --server=tuwunel --artifact-dir=artifacts/linux-gui-local-polls --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-composer --server=conduit --artifact-dir=artifacts/linux-gui-local-composer --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-scheduled-send --server=conduit --artifact-dir=artifacts/linux-gui-local-scheduled-send --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-rich-formatting --server=conduit --artifact-dir=artifacts/linux-gui-local-rich-formatting --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-alias --server=conduit --artifact-dir=artifacts/linux-gui-local-alias --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-cjk --server=conduit --artifact-dir=artifacts/linux-gui-local-cjk --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-settings --server=conduit --artifact-dir=artifacts/linux-gui-local-settings --timeout-ms=180000
npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-e2ee-key-management --server=conduit --artifact-dir=artifacts/linux-gui-local-e2ee-key-management --timeout-ms=180000
```

`local-login` proves the Linux client can boot against a disposable local
homeserver, complete FIFO-driven login, seed exactly one synthetic room on the
server side, and reach a ready synced UI with an active room. `local-send`
proves the actual composer can send one message through WebDriver and the QA
title reports `send=sent` with no errors.

`local-create-room`, `local-create-space`, and `local-reply` exercise the real
basic-operation controls through WebDriver against a disposable local
homeserver: clicking `Create room`/`Create space`, submitting the dialog, and
replying to a real timeline event. They assert the Rust-owned snapshot reacts
(`rooms`/`spaces` counts grow; a `data-reply="true"` row renders) rather than
relying on React-only state. These destructive operations stay local-only.

`local-logout-relogin` proves the real GUI session can transition through
logout and back to a ready synced state before Mac dogfood. The first login is
driven through the debug/test-only login FIFO; logout uses the same gated QA
control FIFO as the Mac cleanup lane and dispatches the normal Core logout
command; relogin uses the visible auth form fields. The lane prints only
`gui_local_logout=ok` and `gui_local_relogin=ok`.

`local-spaces-nav` creates a disposable space, then drives the real workspace
rail: it selects Home, selects the new space, opens the Space info panel, and
waits for Rust-shaped snapshot/panel state instead of inferring local React
state. It prints only `gui_local_spaces_home=ok`,
`gui_local_spaces_nav=ok`, and `gui_local_spaces_info=ok`.

`local-media` writes a synthetic fixture file under the ignored scenario
artifact directory, sets that path on the Composer's hidden file input through
WebDriver, falls back to a browser `DataTransfer` file list when WebKit does not
populate `input.files`, waits for `timeline_room=true`, confirms staging does
not create a media timeline row before Send, fills the Rust-owned staging
caption field, waits for a Rust-owned `TimelineItem.media` row plus caption to
render in the real Tauri WebView, then clicks Download, opens the room media
gallery, opens the uploaded item in Media viewer, uploads a synthetic inline
image, checks the image hover details action, and opens the inline image
viewer. It prints only `gui_local_media_stage=ok`, `gui_local_media=ok`,
`gui_local_media_caption=ok`, `gui_local_media_viewer=ok`, and
`gui_local_media_inline_image=ok`; it must not open native file dialogs, use
real/private filenames or captions, print MXC URIs, expose downloaded bytes,
monkeypatch Tauri internals from WebDriver, or synthesize upload/download
lifecycle state in React.

`local-room-tags` opens the seeded synthetic room row's real context menu in the
Linux Tauri WebView, clicks `Add to Favourites`, waits for the row to move from
the Rooms section to Favourites from the Rust-owned `RoomSummary.tags` snapshot,
then clicks `Remove from Favourites` and waits for the row to return to Rooms.
The lane prints only `gui_local_room_tag_set=ok` and
`gui_local_room_tag_removed=ok`; it must not monkeypatch Tauri IPC, synthesize
React-local room-list membership, or print Matrix room IDs / raw SDK errors.

`local-room-management` seeds a helper member in the disposable local room,
opens the real Room info panel, edits the room topic through the right-panel
form, waits for the Rust-owned `AppState.room_management.settings.topic`
snapshot row to update, changes the helper's role through the real role
select and waits for the Rust-owned `settings.members[*].role` /
`power_level` snapshot to update, then clicks the Kick control and waits for
the room-scoped `settings.members` snapshot to remove the member row. The lane
prints only `gui_local_room_topic=ok`, `gui_local_room_role=ok`, and
`gui_local_room_kick=ok`; it must not monkeypatch Tauri IPC, synthesize
React-local settings/member state, or print Matrix room IDs, user IDs, room
names/topics, avatar URLs, moderation reasons, or raw SDK errors. Room avatar
URL editing is covered by the browser-headless command/snapshot test because
the local homeserver lane should not depend on reusable synthetic MXC media.

`local-activity` opens the real Activity entry in the Linux Tauri WebView and
switches between Unread and Recent tabs through the Tauri command path. Row
ordering, focused-context row jumps, and mark-read behavior are covered by the
browser-headless Activity proof and Rust core Activity scenario. The Linux lane
prints only `gui_local_activity_open=ok`, `gui_local_activity_unread_tab=ok`,
and `gui_local_activity_recent_tab=ok`; it must not monkeypatch Tauri IPC,
synthesize Activity rows in React, or print Matrix IDs, event IDs, message
bodies, pagination tokens, or raw SDK errors.

`local-explore` registers a synthetic helper account on the same disposable
homeserver, has that helper create one public room with a synthetic alias, then
drives the real Explore pane through WebDriver. It searches public rooms, waits
for Rust-owned directory results to render, clicks Join, and waits for the
joined room to appear in the Rust-owned room list. The lane prints only
`gui_local_explore_query=ok` and `gui_local_explore_join=ok`; it must not
monkeypatch Tauri IPC, synthesize directory results or joined rooms in React, or
print Matrix aliases, room IDs, server names, pagination tokens, or raw SDK
errors.

`local-message-actions` sends one synthetic message, opens the real hover-gated
message action menu in the Linux Tauri WebView, clicks View source, waits for
the Rust-owned `MessageSourceLoaded` DTO to render the Message source dialog,
then forwards the event to the Rust-snapshot destination room. It also redacts a
separate synthetic message, opens **App Settings → Preferences**, toggles the
`Hide deleted messages` switch, and waits for the Rust-owned hidden projection to
remove the redacted timeline row from the WebView. The lane prints only
`gui_local_message_source=ok`, `gui_local_message_forward=ok`, and
`gui_local_hide_redacted=ok`; it must not monkeypatch Tauri IPC, generate Matrix
permalinks in React, copy message bodies through React for forwarding, derive
redacted visibility in React, or print Matrix IDs, message bodies, generated
permalinks, or raw SDK errors.

`local-pins` sends one synthetic message, clicks the real hover-gated Pin
message affordance in the Linux Tauri WebView, waits for the Rust-owned pinned
messages projection to render the pinned region, then clicks Unpin message and
waits for that projection to clear. The lane prints only
`gui_local_pin_set=ok` and `gui_local_pin_removed=ok`; it must not monkeypatch
Tauri IPC, maintain a React-local pin list, clear failed pin state from React,
or print Matrix room IDs, event IDs, message bodies, or raw SDK errors.

`local-saved-messages` sends one synthetic message, opens the real hover-gated
message action menu in the Linux Tauri WebView and clicks `Save message`, opens
the `Saved messages` rail panel and waits for the Rust-owned `saved_messages`
projection to render the saved row, jumps to the source message, reopens the
panel, and clicks Unsave until the row clears. The lane prints only
`gui_local_saved_message_save=ok`, `gui_local_saved_message_jump=ok`, and
`gui_local_saved_message_unsave=ok`; it must not monkeypatch Tauri IPC,
maintain a React-local saved-messages list, or print Matrix room IDs, event IDs,
message bodies, or raw SDK errors.

`local-stickers` opens Account Settings in the Linux Tauri WebView, creates a
personal `im.ponies.user_emotes` pack, uploads a synthetic PNG image, renames
its shortcode, and exports canonical MSC2545 JSON; it then returns to the room,
picks the sticker from the Sticker Picker and waits for the `m.sticker` event to
render in the Rust-projected timeline, types `:shortcode:` in the composer and
verifies custom-emoji resolution to its pack image in both the composer and the
sent timeline item, and picks the custom emoji from the reaction picker to
verify the custom-emoji reaction image renders on the message. The lane prints
only `gui_local_stickers_pack_crud=ok`, `gui_local_stickers_send=ok`,
`gui_local_stickers_composer_shortcode=ok`,
`gui_local_stickers_reaction_shortcode=ok`, and `gui_local_stickers=ok`.

`local-polls` opens the composer `+` menu in the Linux Tauri WebView, clicks
`Create poll`, submits a synthetic disclosed poll, waits for the Rust-owned
`TimelineItem.poll` projection (`m.poll.start`) to render the poll bubble,
clicks an option button and waits for the Rust-owned tally (`m.poll.response`)
to update to `1 vote` with `aria-pressed="true"`, then clicks creator-only
`End poll` and waits for the poll (`m.poll.end`) to finalize, mark the winner,
and lock all option buttons. The lane prints only `gui_local_poll_create=ok`,
`gui_local_poll_vote=ok`, and `gui_local_poll_end=ok`; it must not monkeypatch
Tauri IPC, aggregate votes in React, or print Matrix room IDs, event IDs, voter
IDs, poll text, or raw SDK errors.

`local-composer` registers a synthetic helper account, gives it a synthetic
display name, joins it to the seeded local room, and sends one helper seed
message so the Rust-owned `ProfileState.users` projection can populate member
mention candidates. The lane drives the real composer controls in the Linux
Tauri WebView: type `@`, select the member autocomplete option, send the
mention, select text and click Bold, then send a slash command. It prints only
`gui_local_mention=ok`, `gui_local_markdown=ok`, and `gui_local_slash=ok`; it
must not monkeypatch Tauri IPC, synthesize `m.mentions` or formatted HTML in
React, print Matrix IDs, or treat DOM-local text insertion as enough evidence
before the Rust-owned send state reaches `send=sent` and the composer clears.

`local-scheduled-send` drives the real Composer `Send later` affordance in the
Linux Tauri WebView, fills the `datetime-local` control through the shared
WebDriver setter, submits Schedule send, edits the scheduled item, and cancels
it. The lane waits for Rust-owned scheduled-send snapshots to create, retain,
reschedule, and remove the row; it does not monkeypatch IPC, run a browser-local
timer, or remove scheduled rows in React. It prints only
`gui_local_scheduled_create=ok`, `gui_local_scheduled_reschedule=ok`, and
`gui_local_scheduled_cancel=ok`.

`local-alias` registers a synthetic helper account, joins it to the seeded local
room, sends one helper message, opens the real hover-gated message sender menu,
sets a local alias through `set_local_user_alias`, waits for the Rust-projected
timeline sender and room-member labels to update, clears the alias from the real
Room info member list, and waits for both surfaces to revert to the upstream
label. It prints only `gui_local_alias_set=ok` and
`gui_local_alias_clear=ok`; it must not monkeypatch Tauri IPC, synthesize
profile/member/timeline labels in React, or print Matrix IDs, event IDs, alias
values, upstream display names, account-data payloads, or raw SDK errors.

`local-cjk` creates a synthetic local room with a long Japanese/CJK display
name, sends a long Japanese/CJK message through the real composer, and inspects
the Linux Tauri WebView DOM/CSS under Xvfb. It verifies strict CJK line breaking,
normal word breaking, disabled hyphenation, room-name ellipsis, message-body
wrapping without horizontal document overflow, and prints only
`gui_local_cjk=ok`; it must not rewrite CJK text, compute sort keys, normalize
queries, or repair highlights in React.

`local-invites-dm` registers a synthetic helper account on the same disposable
homeserver, has that helper create and invite the QA user to a synthetic room,
then drives the real Invites pane through WebDriver. It accepts the invite and
waits for the pending invite list to clear, then submits New DM to the helper
user and waits for a `data-room-kind="dm"` room-list row to appear. The lane
prints only `gui_local_invite_accept=ok` and `gui_local_dm_start=ok`; it must not
print Matrix IDs, room IDs, or raw SDK errors. This virtual-display smoke forces
the legacy sync backend for determinism; the local core `invites_dm` QA remains
the SyncService/legacy correctness gate for invite projection semantics.

`local-settings` opens the real Settings UI, changes the composer send shortcut,
switches the theme to dark, and verifies the E2EE trust settings section renders
inside the real Tauri WebView. It waits for the controls to reflect the
Rust-owned settings snapshot (`aria-pressed="true"`), for `data-theme="dark"` to
be applied from that snapshot, and for the trust section's localized labels to
appear without seeding React-only state.

`local-e2ee-key-management` opens the real Settings UI, exports room keys
through the Rust/SDK path to a synthetic Matrix/Element-compatible key-export
file, imports that same file, and starts secure-backup setup with one-shot
recovery-key artifact delivery. It prints only `gui_room_key_export=ok`,
`gui_room_key_import=ok`, and `gui_secure_backup_setup=ok`; it must not print
file paths, passphrases, recovery keys, Matrix IDs, device IDs, room IDs, event
IDs, message contents, or raw SDK errors. If secure-backup setup moves the
session to `needsRecovery`, the Rust-owned recovery panel in the QA title is
valid GUI evidence for setup completion; the Settings panel may no longer own
the right panel.

For fast iteration, build the debug app once and reuse it with `--skip-build`
(optionally `--app-binary=PATH`):

```bash
npm --prefix apps/desktop run tauri build -- --debug --no-bundle
PATH=/tmp/koushi-desktop-local-qa-bin:$PATH npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-create-room --server=conduit --skip-build --artifact-dir=artifacts/linux-gui-local-create-room-fast --timeout-ms=180000
PATH=/tmp/koushi-desktop-local-qa-bin:$PATH npm --prefix apps/desktop run qa:linux-gui -- --scenario=local-rich-formatting --server=conduit --skip-build --artifact-dir=artifacts/linux-gui-local-rich-formatting-fast --timeout-ms=180000
```

The combined Linux lane is exposed through the shared release aggregator:

```bash
npm --prefix apps/desktop run qa:linux-gui
```

Required target tokens:

```text
gui_local_login=ok
gui_local_send=ok
gui_local_create_room=ok
gui_local_create_space=ok
gui_local_logout=ok
gui_local_relogin=ok
gui_local_spaces_home=ok
gui_local_spaces_nav=ok
gui_local_spaces_info=ok
gui_local_invite_accept=ok
gui_local_dm_start=ok
gui_local_reply=ok
gui_local_media_stage=ok
gui_local_media=ok
gui_local_media_caption=ok
gui_local_media_viewer=ok
gui_local_media_inline_image=ok
gui_local_room_tag_set=ok
gui_local_room_tag_removed=ok
gui_local_room_topic=ok
gui_local_room_role=ok
gui_local_room_kick=ok
gui_local_activity_open=ok
gui_local_activity_unread_tab=ok
gui_local_activity_recent_tab=ok
gui_local_message_source=ok
gui_local_message_forward=ok
gui_local_hide_redacted=ok
gui_local_saved_message_save=ok
gui_local_saved_message_jump=ok
gui_local_saved_message_unsave=ok
gui_local_poll_create=ok
gui_local_poll_vote=ok
gui_local_poll_end=ok
gui_local_settings=ok
gui_local_trust_settings=ok
gui_room_key_export=ok
gui_room_key_import=ok
gui_secure_backup_setup=ok
```
