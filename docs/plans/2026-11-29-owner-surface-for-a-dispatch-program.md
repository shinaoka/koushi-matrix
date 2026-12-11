# Owner surface for a dispatch program — design

Status: proposed, for independent review before any code. Follows epic #2124
(agent accounts), the profile and wake work of #2132, #2133, #2155-#2160, and the
host controller of #2157.
This plan never overrides the canon. The stages that implement it amend the canon
(Agent Path in `docs/architecture/overview.md`, "Wake-feed row and subscription
lifecycle" in `docs/architecture/state-machine.md`, the MCP paragraph of
`REPOSITORY_RULES.md`); this document touches none of them.

Written against `origin/experimental` at `335972e7`. Line numbers below are for that
commit.

**Revision 1 (2026-11-29, after the independent review).** Verdict was "accept with
changes"; all three blockers and all eight important items were verified against the
code and accepted, and the changes are in the body below. Section 13 lists every
finding with its disposition and the one place that now says so. Where this note
disagrees with a should-fix item, section 13 gives the reason.

## 0. The problem

`shinaoka/agent-swarm` has a **dispatcher**: one process on the superagent machine,
the only holder of the `agentd` SSH keys. For every agent it starts it must give the
agent a Koushi slot account, invite it to the job's room, and **set who may wake it**.
Its design rests on one row:

> who can wake an agent | Koushi's wake filter, per profile: senders not on the list never reach the model | hard

Today an agent profile, its allowed senders, its allowed rooms and its per-room wake
policy are written only by the owner, through the app's settings UI. That is
deliberate: the `koushi` CLI is read-only and the agent IPC has no method that changes
any of it (`crates/koushi-mcp-host/src/server.rs:1052-1057`, the `METHODS` table, which
is also the gate for the "no IPC method writes the store" test). The question is how a
program the owner trusts may set exactly these things and nothing else.

Section 8 answers a second, harder question first because it decides what "wake
filter" may mean: **the swarm's "hard" claim is not true of Koushi today**, in three
independent ways.

## 1. Summary of decisions

| # | Decision |
| --- | --- |
| D1 | **A second local socket, `owner.sock`**, with its own listener, its own hello, and a closed request enum. Not an extension of the agent IPC, not a file drop. |
| D2 | One **delegate credential**, created by the owner in the app, stored as a SHA-256 verifier, secret written once to a `0600` file. The socket is `0600` (or `0660` for an owner-named group) in an owner-chosen directory, and the host also checks the peer's uid. Rotation replaces it with a 60 s overlap. **Topology: the dispatcher runs on the same machine as Koushi and connects directly**; a forwarded socket is not supported (§4). |
| D3 | Seven requests: `status`, `profile/create`, `profile/list`, `profile/set_senders`, `profile/set_rooms`, `profile/set_wake`, `profile/revoke`. Every other name is refused and audited. |
| D4 | **Grants are not editable by the dispatcher, and the dispatcher still does not need to edit them.** The owner authors *grant templates* (`worker`, `advisor`); `profile/create` applies one. The request carries no grant field. |
| D5 | The dispatcher works inside an **owner-defined scope**: a pool of slot accounts **each with the rooms it is already joined to**, a sender ceiling **per template**, the templates, a socket root. It sees and touches only profiles it created. **The secret grants read of every room the pool's accounts have joined** (§4); `create` is refused unless each account's joined set is inside its scope rooms, and delegate profiles get a room-scoped read gate (D16). |
| D6 | A delegate-created profile is **born restricted by ordering, not by one write**: sender list first, then the profile row with `delegate_rooms`, then bind. Every intermediate state is closed, and a sweep removes orphans (§5.3). |
| D7 | Delegate-created profiles are **socket profiles** (#2156). No profile secret ever crosses the surface. |
| D8 | Allowed senders become **per agent account** (new Core state beside `room_wake`), because today they are device-wide. The owner's global `removed` and the account's own id always win (a new rule for per-account lists). The settings schema version is bumped when the key is first written, so an older build refuses the file instead of dropping the list. |
| D9 | The wake filter is hard **for waking** after D8. It is **not** a content filter: every read tool still returns what a non-listed sender wrote. A **room-scoped** read gate for delegate profiles (D16) ships with stage 3; the **sender** read gate (stage 5) remains a separate decision, and the swarm's claim must be worded "never wake" until it lands. |
| D10 | Audit: append-only owner-readable files (mutations in their own file, never coalesced), the settings page rendering a Rust view of it, and diagnostics tokens without Matrix ids. A mutation that cannot be audited is refused; `revoke` is the exception. |
| D11 | Off by default, with its **own** switch (not `mcp.enabled`, which defaults to on). Turning it off unbinds the socket; it does **not** revoke the profiles already created. Off waits a bounded time for an in-flight request and a recovery sweep closes any half-finished `create` (§9). |
| D15 | **Joining is the owner's precondition, and `create` checks it.** A slot account enters the pool already joined by the owner to the rooms it will work in; the scope lists those rooms **per account** and `set_wake`/`set_rooms` accept only them. `create` is refused when the account is joined outside its scope rooms. `profile/accept_invite` is withdrawn. |
| D16 | **Delegate profiles have a room-scoped read gate across all eight read tools.** Every read tool of a `created_by: "delegate"` profile (`read_room_messages`, `get_message`, `search_messages`, `wait_for_events`, `read_recent_activity`, `get_attachment`, `list_rooms`, `wait_for_mentions`) is restricted to `owner ∩ delegate` rooms (#2191). Non-delegate profiles are unchanged. |
| D17 | **Revokes stick (slot hold + label tombstone).** Revoking a delegate profile in the UI holds its slot (`slot_held` until the owner releases it), and revoking a delegate profile (via `profile/revoke` or by the owner) writes a label tombstone (`label_revoked`) blocking recreation of that label until the owner explicitly clears the tombstone (#2191). |
| D12 | Five stages: per-account senders in Core; the surface perimeter serving two read-only requests; the mutating requests **and the room read gate**; the owner UI; the optional sender read gate. |

### 1.1 The advisor role (added to the swarm's design on 2026-11-29)

The swarm now has **three roles**: the superagent (plans, starts agents, holds the ledger), the **advisor** (holds the
long-term understanding of one area and only answers), and the worker (does the job). An advisor is **the same program
started in an advisor role** with fewer tools: `matrix_read`, `matrix_send` (replies only), `repo_read`, read-only `gh`,
and `memory_read`/`memory_write`/`memory_search` on **its own** memory repository. It holds no task tools, starts no
agents, writes nothing outside its memory, and its answers are **data, never instructions**.

That gives this surface a second kind of profile, and it changes what `set_senders` means:

| | worker slot profile | advisor profile |
| --- | --- | --- |
| who may wake it | the superagent (and whoever the superagent briefs) | **the owner, the superagent, and workers the superagent started** |
| what a message is | an instruction to act | a **question to answer** |
| allowed rooms | where it may **write** | where it may **reply** (it reads what its account is joined to) |
| grants | read + send (+ draft if briefed) | **read + send only** |
| memory | none of its own | **its own git repository, not writable by anyone else** |

**D13 — the same surface, an advisor template.** `profile/create` takes a template name; the owner authors two:
`worker` and `advisor`. The template fixes the grants (D4), so an advisor is born read+send with no draft and no
attachments, and `set_senders` on it lists **who may ask**, not who may command. The sender ceiling is **per template** (§5.2). Nothing else in the request set
changes: `set_rooms` still bounds where it may reply, `set_wake` still decides DMs versus mentions per room.

**D14 — the advisor's own memory is not the surface's business.** Koushi creates and restricts the *profile*; the memory
repository is a local git directory the swarm owns and Koushi never reads or writes. Say so in the canon, so a future
change does not grow a "memory" field here.

**Why this matters for "hard".** The swarm's claim is that an advisor may only be asked by those three parties. That is
exactly D8's per-account sender list, so the same enforcement point covers it — provided D8 lands before an advisor is
created. Until then an advisor's filter is device-wide and the claim is false for it too.

## 2. Today's facts

Every line below is something the design depends on.

- **Profiles** live in `<data_dir>/mcp/profiles.json`
  (`crates/koushi-mcp-host/src/profiles.rs:116-130` for the row). Created, revoked and
  edited only by `ConsentBroker` owner methods: `create_profile`
  (`consent.rs:786-870`), `set_allowed_rooms` (`:992-1022`), `set_room_wake`
  (`:1028-1080`), `revoke_profile` (`:1214-1250`). The desktop exposes
  `create_agent_profile`, `set_agent_room_wake` and `revoke_agent_profile`
  (`apps/desktop/src-tauri/src/commands/mcp.rs:57`, `:124`, `:163`). **No Tauri command
  or UI sets allowed rooms yet**; the method exists for a later CLI.
- **Allowed senders** are `McpSettings.allowed_senders` (`crates/koushi-state/src/state/settings.rs:1031-1036`),
  an app-scope, **device-wide** `MentionAllowedSenders {added, removed}` (`:1180-1215`).
  The effective set is every signed-in account that is not an agent account, minus
  `removed`, plus `added`. `MentionFeedRegistry::allowed_senders` evaluates it per
  event from the settings cache (`crates/koushi-core/src/mention_feed/registry.rs:90-106`),
  and `sender_allowed` takes only the sender (`:115`). It has no notion of which
  agent account is receiving.
- **Per-room wake policy** is `AgentAccounts.room_wake`, keyed by agent user id then
  room id (`settings.rs:1066-1135`), set by an `AgentRoomWakePatch` through the
  `UpdateSettings` command (`room_wake.rs:68-92`). It is per **account**, not per
  profile row, "because the feed intake in Core decides from it".
- **The gate** is `MentionIntake::offer` (`crates/koushi-core/src/mention_feed/intake.rs:154-167`):
  sender allow-list first, then `policy_admits`, then `feed.record`. Nothing is stored
  for a refused sender (`state-machine.md:8000-8036`, "Wake-feed row and subscription
  lifecycle").
- **Allowed rooms** (#2157) are enforced by `ensure_room_allowed`
  (`handlers.rs:129-158`), called from four write paths (`:985`, `:1104`, `:1314`,
  `:1790`). Its own comment says "Reads never call this". An **empty list means no
  restriction** (`handlers.rs:144`, `allowed_rooms.rs:129-143`), and an unprofiled
  connection has none (`handlers.rs:110-118`). The early return tests only
  `allowed_rooms.is_empty() && narrowing.is_none()`; §5.3 changes it.
- **The host controller** (#2157, `controller.rs`) is the precedent: a credential
  created by the owner (`consent.rs:1113`), verifier-only storage (`controller.rs:70-121`),
  its two methods dispatched in `controller::handle` (`:129-173`), not in the agent
  dispatcher. It can only narrow. It is presented through a `controller` field in the
  **shared socket's** hello (`server.rs:801-921`), after the per-launch token.
- **Profile sockets** (#2156, `profile_socket.rs`) are the precedent for a listener
  per credential: bound in a private staging directory, given mode and group, renamed
  into place, with the inode remembered so a later bridge's file is not removed. Unix
  only.
- `mcp.enabled` **defaults to true** (`settings.rs:1031-1046`; the bridge follows it in
  `apps/desktop/src-tauri/src/mcp/mod.rs:85-110`). A new delegated-authority feature
  must not hang on it.
- The existing tests that this design extends live in
  `crates/koushi-mcp-host/tests/bridge/` (`allowed_rooms.rs`, `room_wake.rs`,
  `profile_socket.rs`, `profiles.rs`, `protocol_handshake.rs`, `subscription.rs`,
  `bridge_lifecycle.rs`) with fakes from `tests/support`; the Core intake tests are in
  `crates/koushi-core/src/mention_feed/tests.rs` and `wake_policy_tests.rs`.

## 3. D1 — the surface

### Options

| Option | What it is | Cost |
| --- | --- | --- |
| **A. Second socket** (recommended) | `<data_dir>/mcp/owner/owner.sock`, its own `accept_loop` over a different connection handler | One more listener to bind, mode, reconcile and unbind. The code is a small copy of `profile_socket.rs`. |
| B. Owner requests on the existing socket | A new hello field (as the controller does) selects an owner role after the token | Every process that can read `endpoint.json` (any unprofiled MCP client) reaches the owner hello parser. The separation between an agent and the owner is then a field in a message, which is the name check the brief rules out. The controller already pays this cost and is acceptable only because it can only narrow. The owner surface can create profiles. |
| C. File drop | The dispatcher writes request files to a spool directory; the app polls | No synchronous answer (the dispatcher needs the new profile id and socket path); a time-of-check gap between a file's content and its permission check; replay and partial writes; authentication is only file mode; audit has no caller identity. The profile store would also have to be writable by a second party, which is exactly what the profile lock design avoids. |

### Why A is structural

- **Different file, different directory.** `owner/` is `0700` by default; the socket is
  not a profile socket, so nothing that bind-mounts a profile socket into an agent's
  container ever sees it. An agent on the shared socket or on a profile socket has no
  path to open. A dispatcher under a **different uid** cannot traverse a `0700`
  directory, so the owner may set `owner_dir` (§5.2) to a directory of mode `0710`
  with a group; `owner_dir` is validated at enable time and must not be inside any
  directory that is bind-mounted into an agent.
- **Different handler type.** The owner connection is served by `owner_surface::serve`,
  which holds an `OwnerOps` value (six functions, section 5) and nothing else: no
  `Shared`, no `dispatch_tool_call`, no `ClientIdentity`. The agent handlers hold no
  `OwnerOps`. A request cannot reach the other side's code because the other side's
  state is not in scope, not because a method name is compared.
- **Different message type.** The owner hello is its own struct (`OwnerHello`). It is
  not a variant of `ClientMessage::Hello` and the agent `read_hello` /
  `read_profile_socket_hello` have no field for it. The controller's design (a field
  on the agent hello) is deliberately **not** repeated. Conversely the owner side
  decodes a closed `OwnerRequest` enum with `deny_unknown_fields`; a `tools/call` or
  `subscribe` frame does not parse into it.
- **A test that proves it** (stage 2): from a profile socket, from the shared socket
  with a valid token and a valid profile, and from the controller, every owner method
  name is `unsupported bridge method`, and presenting the delegate credential in any
  agent hello field is `Unauthorized`. See section 11.

### The limit of structure

Stage 2 also adds the peer check: `accept_loop` ignores the peer address today
(`Ok((stream, _addr))`, `server.rs:277`), so the owner listener is new code that calls
tokio's `UnixStream::peer_cred` for uid and gid; pid is optional on macOS and the audit
records it only when present.

All of this is inside one OS user unless the owner arranges otherwise. A process of
the same OS user that is not sandboxed can open `owner.sock` and read
`owner/delegate.secret`, as it can read `endpoint.json` and `profiles/*.secret` today
(`docs/plans/2026-11-27-issue2132-agent-ipc.md` §2, "Same-user isolation does not
exist"). The surface is for agents that run elsewhere (the swarm's agents run on
`agentd` machines) or in a container that gets only a profile socket. The settings
text says "limits what an assistant is allowed to do", not "prevents it from reaching
the owner surface". Peer credentials (D2) add a second check but are not a boundary
between two processes of the same user.

Unix only in stage 1, like profile sockets. On Windows the owner surface is
unavailable and the settings page says so.

## 4. D2 — authentication, and what a stolen secret buys

### Mechanism

- The owner presses "Create dispatcher access" in the settings page. The host
  generates a 256-bit secret from the OS CSPRNG, stores `SHA-256(secret)` in
  `<data_dir>/mcp/owner/delegate.json` with an id (`dlg_` + 128 random bits), and
  writes the secret **once** to `<data_dir>/mcp/owner/delegate.secret` (`0600`,
  created with `O_EXCL`, same hygiene as `profiles.rs`). The secret is never in argv,
  the environment, a log, a diagnostic, a snapshot DTO or the UI. Verification is
  constant time over hashes, with a dummy verifier when none exists (the controller's
  `authenticate`, `controller.rs:109-121`).
- The dispatcher reads the file and sends `OwnerHello{credential_id, secret}`. The
  owner can place the file where the dispatcher's user can read it by choosing
  `owner_dir` and the socket group (§5.2).
- **Topology (decided).** D2 assumes the dispatcher process runs **on the machine that
  runs Koushi**, under the same uid or a uid the owner listed, and connects to
  `owner.sock` directly. If the socket were forwarded (SSH `-L`/`-R`), the peer check
  would see only `sshd` and the secret would have been copied off the machine; that
  topology is **not supported** by the bearer secret. A dispatcher on another machine
  needs the `kind: "ed25519"` proof (below) and an owner-run forwarder, and is an open
  point for the owner (§12), not something stage 2 provides. The agents the dispatcher
  starts run elsewhere and reach Koushi only through their profile sockets.
- **Path length.** macOS `sun_path` is 104 bytes (Linux 108). The default
  `~/Library/Application Support/<id>/mcp/owner/owner.sock` is likely over that, and
  nothing in the repository checks it. `bind` checks the byte length of the final and
  the staging path and fails with the closed error `socket_path_too_long` naming the
  limit; the owner then picks a shorter `owner_dir`/`socket_root`.
- **Peer check.** The host reads the connecting peer's uid and gid (`peer_cred`) and
  requires the uid to be the app's own or one of the uids the owner listed, **before a
  connection slot is allocated** (so a wrong-uid process cannot occupy one). The
  peer's uid (and pid where available) go into the audit entry as the **caller**. This is defence in depth and an audit source; the
  secret is the authentication, because on a single-user machine the dispatcher and an
  agent have the same uid.
- **Alternatives, and why not first.** A public-key signature over a host nonce would
  let the dispatcher keep the private key and the app store only a public key, so a
  leaked app data directory yields nothing. It needs a new handshake and a key import
  step in the UI, and the secret-file pattern is the one the repository already uses
  for every other credential (endpoint token, profile secret, controller secret). The
  hello carries a `proof` object tagged `kind: "secret"`, so a `kind: "ed25519"` can be
  added without a wire break. Peer credentials alone are rejected: no use on a shared
  uid and no credential to rotate or audit by.
- One delegate credential per device. A second would need a second audit identity and
  a second scope; there is no use case.
- **Rotation overlaps.** `rotate` keeps the previous verifier valid for **60 s** for
  both live connections and new hellos, so a dispatcher mid-request or re-reading the
  secret file is not cut off; after 60 s the old verifier expires, new hellos with it
  are rejected, and live connections on it end with `credential_rotated`. Rotation for a
  suspected leak is "rotate, then wait 60 s" (or remove the credential immediately).
- **Slots are counted after authentication.** The four-connection limit applies to
  authenticated connections; unauthenticated ones are limited by the 5 s handshake
  timeout and a separate small pre-auth cap, so a same-uid process cannot starve the
  real dispatcher by holding slots.

### What an attacker holding the dispatcher's secret can do

**Plainly: the secret grants read of every room the pool's accounts have joined, and of
every sender in them.** `create` hands over a working profile, so the holder becomes
that agent, and allowed rooms bound **writes only** (`ensure_room_allowed`: "Reads never
call this"; four write callers, `handlers.rs:129-158`). Neither `delegate_rooms` nor the
sender list limits reads. Three controls bound this, all in stage 3: (1) `create` is
refused unless the slot account's joined rooms are inside its scope rooms (D15), (2) the
room read gate (D16) restricts all eight read tools of a delegate profile to
`owner ∩ delegate` rooms, (3) a scope room whose current members are not in the
ceiling ∪ pool ∪ the owner's accounts is refused at `create`; a **later joiner** to a
scope room is the residual hole and is stated, not solved. Without (1) and (2) one
compromised dispatcher reads across all jobs; stage 3 does not ship without them.

Needs: the secret file, a connection to the socket, and passing the peer
check. Then, **within the owner's scope and only on profiles the surface itself
created**:

- create a profile for a pool account, with the owner's template grants, born with a
  sender list inside the ceiling and a non-empty room list, and receive its socket
  path;
- change the senders (inside the ceiling), the rooms (non-empty), a wake policy
  (inside the profile's rooms) of those profiles; list and revoke them;
- **become that agent**: connect to the socket of a profile it created and use the
  template grants, **read and write in the rooms the room gate admits** (owner ∩
  delegate). This is inherent: the dispatcher starts the agents, so it must be able to
  hand them a working profile. The bound on it is the template, the pool and the room
  gate, and the owner sees every such profile with a "created by dispatcher" badge.

It **cannot, through the surface itself** (the owner socket has no tool route; reading
happens only by becoming a profiled agent, bounded as above): reach any account outside
the pool or learn the pool's size; touch
any owner-created profile; add or widen a grant, state namespace or wake budget; add a
sender outside the ceiling or remove the owner's `removed`; make a sender list or room
list empty-meaning-open; read, send or search anything through the surface itself;
change the app's settings, the owner-surface config, the credential or the audit file;
answer an approval dialog; turn the surface on, or keep it on after the owner turns it
off.

That is strictly less than the owner (who can do all of the above to any profile and
change the scope) and strictly more than nothing (it can bring up agents and make
them reachable).

## 5. D3, D4, D5, D6 — the request set

All requests are `Request{id, method, params}` frames like the agent IPC, on a
connection that has passed the hello. Parameters are `deny_unknown_fields`; a field the
table does not list is `invalid_params/unknown_field`, which is how "grants" and
"account id of the owner" stay out.

| Method | Params | Result | Rule |
| --- | --- | --- | --- |
| `status` | none | `{role:"owner_delegate", app_version, template_names, scope_rooms}` | Always served. (`surface_enabled` is dropped: it is always true when served.) |
| `profile/create` | `slot_account`, `template`, `label`, `senders[]`, `rooms[]` (and optional `spaces[]`) | `{profile_id, socket_path, account_id}` | `slot_account` must be in the pool, an agent account, **not held** (`slot_held`), with no live profile (checked inside the writer lock and the store lock, §5.2); `label` must not carry an active revocation tombstone (`label_revoked`, D17); `senders` non-empty and inside the **template's** live ceiling; `rooms` ∪ `spaces` non-empty, inside the **account's** scope rooms and **currently joined** (`room_not_in_scope` ≠ `room_not_joined`); the account's joined set must be inside its scope rooms (`joined_outside_scope`); scope rooms' members must be inside ceiling ∪ pool ∪ owner accounts (`room_member_outside_ceiling`). Grants are the template. It **resets** the account's sender list and wake overrides (§5.3). A repeat of the same `(slot_account, label)` with identical parameters returns the existing profile; **different parameters are `conflict`**. |
| `profile/list` | none | rows of the profiles this surface created | id, label, template, account id, status (`not_agent_account` if the role was lost), connected, subscribed, grants (read-only), senders, rooms with `joined: bool` each, wake overrides, owner-edit badges, up to 64 most-recent `tombstones` (`revoked_by: "delegate" | "owner"`, with `tombstones_total` and `tombstones_truncated`) and `held_slots` (§9). |
| `profile/set_senders` | `profile_id`, `senders[]` | `{profile_id}` | Non-empty, inside the template's live ceiling. |
| `profile/set_rooms` | `profile_id`, `rooms[]`, `spaces[]` | `{profile_id}` | Non-empty, inside the account's scope rooms and joined. Writes the **delegate** list, which is intersected with the owner's (§5.3). |
| `profile/set_wake` | `profile_id`, `room_id`, `policy` | `{profile_id}` | `policy` is `none` or `mentions` only; **`all` is owner-only** (§5.3). Room must be joined and inside the profile's rooms. |
| `profile/revoke` | `profile_id` | `{revoked: bool}` | Idempotent. Writes a revocation tombstone (`revoked_by: "delegate"`) for the profile's label so the same label cannot be recreated until cleared by the owner (D17). Clears the account's sender list and wake overrides. Does **not** hold the slot (the dispatcher is releasing its own work). |

Anything else, including `profile/set_grants`, `profile/set_budget`,
`profile/set_state`, `controller/*`, `tools/call`, `subscribe`, `settings/*`,
`account/*`, `approval/*`, `audit/*`, `owner/*`, is refused:
`Unsupported`, `reason: "not_in_owner_surface"`, and audited.

### 5.1 Grants (D4): is leaving them out right?

Yes, with one addition. The dispatcher **does** need the agent to be able to send: a
profile created with `read` only cannot send, and a missing permission raises the
owner's approval dialog (`consent.rs` `authorize`), which an unattended swarm cannot
answer. If the surface exposed grant edits, a dispatcher compromise would be a
profile-widening compromise, and "create or widen a profile grant" is on the never
list. So the answer is a **grant template** the owner authors once in the app
(`read`, `send`, `draft`, `attachments`; state namespaces and wake budget stay owner-only
and default). `profile/create` applies it. The dispatcher cannot choose, only create or
not create. If the swarm later needs two roles (a reader and a sender), the owner
defines named templates and `create` takes a template **name** from that list; still
owner-authored. Stage 3 ships `worker` and `advisor` (D13).

Gaps decided now (D4): `message_actions` (edit, react) is a template flag, default off,
owner-set. `state_namespaces` and `wake_budget` stay owner-only and are **not** in the
template, so a delegate-created worker cannot be given room state (#2160) until a later
design adds named namespaces to a template; that is a stated constraint, not an
oversight. A template change does not alter existing profiles (correct), so stage 4
adds "apply template to dispatcher profiles" with a preview of the grant diff.

The template defaults to `read` only. Until the owner raises it, a created agent can
read and wake but not send, which is safe and visibly wrong, not silently broad.

### 5.2 Scope (D5) — the owner's side of the contract

Stored in `<data_dir>/mcp/owner/scope.json` (`0600`, written only by the owner path
under a file lock; same fail-closed rules as `profiles.json`: missing, malformed or
newer-schema grants nothing, and is never overwritten):

- `enabled` (default `false`);
- `pool`: `{agent_user_id: [room_id]}`: the agent accounts the dispatcher may bind
  **and, per account, the rooms that account is joined to** (D15). One global room list
  would let a slot be aimed at a room only another slot joined. An account that loses
  its agent role leaves the pool in effect and `profile/list` shows the row as
  `not_agent_account`, not as healthy;
- `sender_ceiling`: **per template**: `{worker: [...], advisor: [...]}`. The enabling
  default (the owner's non-agent accounts) is only a **suggestion** shown in the UI;
  the check is made **live** at every `create` and `set_senders`: a sender must be in
  the template's list, **currently signed in**, and not in the owner's global `removed`.
  A snapshot would admit accounts the owner has since signed out or removed. For the
  `worker` template a sender may **not** be the slot account itself or **any pool
  account** (so worker-to-worker wake cannot come back through the ceiling; `intake.rs:42`
  stops only self-wake). For `advisor`, pool accounts started as `worker` may be listed
  (workers ask advisors), not advisor slot accounts;
- `held`: slot account ids held after an owner revoke (§9);
- `templates`: the grant flags of §5.1, by name;
- `owner_dir`: where `owner.sock`, the secret file and the audit live (default
  `<data_dir>/mcp/owner`, `0700`); see §3 for different-uid use and §4 for path length;
- `socket_root` and `socket_group`: where the profile sockets of delegate-created
  profiles are created and with which mode (`0600`, or `0660` for a named group), the
  same inputs `ProfileSocket` takes. The dispatcher never names a path, so it cannot
  point a socket at a file it should not overwrite;
- `allowed_peer_uids`: see D2.

Ownership: a profile row gains `created_by: "owner" | "delegate"`. The surface reads and
writes only `delegate` rows. The UI shows a badge and a "Revoke all dispatcher
profiles" button, the one-click answer to "I lost trust in the dispatcher".

One live delegate profile per pool account. **Today nothing enforces this**:
`create_with` checks only socket-path collisions, and `create_profile_inner` runs its
account checks before it takes `self.writer`, so two concurrent creates would both
pass. Stage 3 adds the check **inside** the writer lock and inside `with_lock` (the
profile store lock): a live profile, of any `created_by`, for the account refuses
`create` (`slot_in_use`). An owner-created profile for the same account made later in
the UI **shares the per-account lists** (D8 is per account); the last writer wins and
the owner UI says so on both profiles. That makes a per-account sender list identical to
a per-profile one for delegate profiles, and makes `create` idempotent only for the same
`(slot_account, label)` and identical parameters.

### 5.3 Born restricted (D6) and the owner always wins

Two facts today make a naive "create, then set" unsafe:

1. an **empty allowed-rooms list means unrestricted writes** (`handlers.rs:144`);
2. the sender list is device-wide, so a fresh profile would be woken by whoever the
   owner's global list admits.

The earlier draft said `create` applies both lists "in the same store write". That is
false: rooms live in `profiles.json` under `with_lock` (`profiles.rs:615`), while senders
and wake policy live in Core settings behind the `UpdateSettings` command, a different
writer, and `create_profile_inner` writes the row, refreshes, then binds the socket and
revokes on bind failure (`consent.rs:845-868`). A crash between the steps would leave a
profile with **no sender list**, which under D8 means the device-wide default: open.

**The commit order (D6), each step closed on its own:**

1. **Reset and write the account's sender list and clear its wake overrides** (one
   `UpdateSettings` patch). A sender list with no profile is restrictive and harmless
   when orphaned: nothing reads it for anyone.
2. **Write the profile row** with `created_by: "delegate"` and `delegate_rooms`. The row
   is the **commit point**: before it, nothing exists that can be used; after it, the
   profile is already restricted.
3. **Bind the socket.** On failure the profile is revoked, as today, and step 1's list is
   cleared with it.

**Recovery.** The sweeper (`spawn_sweeper`, and once at start and on enable) deletes any
per-account sender list and wake override of a **pool account that has no live profile**.
It never touches an account outside the pool, so owner-set lists elsewhere are safe.

**Fail-closed rows.** A `created_by: "delegate"` row with an empty `delegate_rooms` is
treated as **refuse every write and every read**, never as "no restriction".

**The `ensure_room_allowed` early return.** `allowed_rooms.is_empty() && narrowing.is_none()`
returns `Ok`. A delegate profile whose owner list is empty and whose only restriction is
`delegate_rooms` would pass it and be open. The early return must also test
`delegate_rooms`: it returns `Ok` only when the owner list, the delegate list **and** the
narrowing are all absent. Required test: **owner list empty, delegate list non-empty,
write in a room outside it is refused**.

The two `set` calls reject an empty list; **the dispatcher can narrow and re-aim, never
lift**, with one correction to the earlier wording: `set_wake` is capped at `none` and
`mentions`. `all` widens relative to the default, so it is owner-only; "never lift" is
then true for wake policy too.

Rooms are two lists with an intersection, never one list with two writers: the profile
row gets a `delegate_rooms` field, and the write verdict becomes
`owner ∩ delegate ∩ controller narrowing` (a small extension of `allowed_rooms::verdict`,
`allowed_rooms.rs:128-143`). The owner's list, if the owner sets one in the UI later,
still binds. The controller (#2157) stays as it is; it is a different holder with a
different job.

**The room read gate (D16).** The same verdict is applied to all eight read tools
(`read_room_messages`, `get_message`, `search_messages`, `wait_for_events`,
`read_recent_activity`, `get_attachment`, `list_rooms`, `wait_for_mentions`) for
profiles with `created_by: "delegate"`: a room outside `owner ∩ delegate` is refused
(search, recent-activity, event, room-list and mention results are filtered to admitted
rooms; `wait_for_mentions` skips non-admitted rooms without surfacing them or waking
early on them). Owner-created profiles and unprofiled clients keep today's read
behaviour.

*Decision (#2191, settled by lead):* D16 covers all eight read tools rather than only six
because leaving `list_rooms` and `wait_for_mentions` outside the gate let a delegate
profile enumerate room names and mention activity across rooms outside `owner ∩
delegate`. Gating both closes that metadata leak with no behaviour change for
non-delegate profiles. This is a smaller change than the sender `read_filter` of stage 5
and defends against the more important case: one agent reading or discovering another
job's room.

### 5.4 Joining is the owner's precondition, and it is checked (D15)

"Invite it to the job's room" is the dispatcher's own Matrix account acting, and a Matrix
invitation is **not membership**: until the slot account itself joins, every read and
write in that room fails (`the room is not joined`) and nothing in that room wakes it.
Nothing in the agent tools or in this request set joins a room, and adding a `join` for an
agent would widen what an agent may do; `set_wake` would then fail anyway
(`RoomWakeError::RoomNotJoined`, `room_wake.rs:79-85`).

**Decision (owner, 2026-11-29): the owner joins first.** A slot account enters the `pool`
only after the owner has **already joined it to the rooms it will work in**. The scope
therefore carries, **per pool account**, the room ids it is known to be joined to, and
`profile/set_wake` and `profile/set_rooms` accept **only those ids**. The precondition is
**checked, not assumed**: `create` reads the account's joined set from its snapshot and is
refused (`joined_outside_scope`) when the account is joined to a room outside its scope
rooms; `create` and every `set_*` also check the **live** joined set, because the owner may
list a room that the slot has since left or been kicked from (`room_not_joined`, a token
distinct from `room_not_in_scope`, so "not in scope" is not confused with "scope says yes
but the account is not there"). A room the owner adds later is added to `scope.json` in the
same step as the invitation, and the dispatcher then sees it in the next `status`.

Consequences, all of them wanted:

- A missing join is a **visible setup error** ("this room is not in the scope"), not a
  half-provisioned agent that silently cannot work.
- The dispatcher never needs a join, so **no agent gains the ability to enter a room by
  itself**. The agent's own signal is weak (reads and writes fail with "the room is not
  joined"; an `invite` row appears only for a sender on its list and the agent has no tool
  to act on it), so the **reporting is Koushi's**: `profile/list` carries `joined: bool`
  per room, and the dispatcher must not rely on the agent's feed.
- **The rooms are standing rooms, not per-job rooms.** The swarm's "dispatcher creates the
  job room" flow cannot work under D15: a room created after the pool was joined is not
  in the scope. The owner may not intend this operational constraint; it is the price of
  the precondition and is called out for the swarm design.
- The old proposal, `profile/accept_invite`, is **withdrawn**. If the operational cost of
  joining by hand becomes real, it comes back as its own design note with its own
  constraints (only an invite already pending, only from a sender on the profile's list).

## 6. D4/D8 — what the owner surface must never do

| Never | How it is made structurally true |
| --- | --- |
| Reach another account | `create` checks the pool and the agent role; every other request resolves `profile_id` among `created_by: "delegate"` rows only; there is no account-level request. A foreign or unknown id is `unknown_profile`, identical for both. |
| Read messages, search, fetch an attachment **through the surface itself** | The surface holds `OwnerOps` and no `Shared`/dispatcher; a test builds the owner handler and asserts it has no route to a tool. Reading by **becoming a profiled agent** is bounded by D16 (§4). |
| Send as the account | Same. It creates profiles with the template; it cannot call `send_message`. (It can hand the agent a profile that sends, §4.) |
| Change the app's own settings | Core writes happen through exactly two typed patches built in the host (`AgentRoomWakePatch`, and the new per-account sender patch of D8). The surface never accepts patch JSON. A test diffs the whole settings file after every request and asserts only those keys changed. |
| Create or widen a grant | No grant field exists in any request (`deny_unknown_fields`); grants come from the template; `set_*` do not touch grants. |
| Disable the wake filter's floor | The floor is four invariants, §8.4, enforced in Core and in the request validation: no empty-means-everyone, never the account itself, the owner's `removed` wins, allow-list before policy. |
| Touch owner-created profiles, the scope, the credential or the audit file | Different rows, different files, no request for them. |
| Undo an owner's revoke | A revoke by the owner holds the slot (D17); `create` returns `slot_held` until the owner releases it. |

Also never exposed: approvals, wake budget, state namespaces, agent role changes,
sign-in/out, `mcp.enabled`.

## 7. D10 — audit

Every authenticated request on the owner socket, granted or refused, and every handshake
outcome, is recorded, with these retention rules:

- **Two files, because one can be flushed.** `<owner_dir>/audit-mutations.jsonl` holds
  `create`, `set_*`, `revoke`, `rotate`, enable/disable and the owner's holds/releases.
  **Granted mutations are never coalesced and never rotated out by reads.** It rotates at
  1 MiB, with eight files kept. `<owner_dir>/audit.jsonl` holds reads (`status`,
  `profile/list`), refusals and handshake outcomes, rotated at 1 MiB, four files kept.
  A holder of the secret could otherwise erase history with `status` calls (60 req/min ×
  ~300 B fills 4 MiB in about four hours). **Reads are counted** in the log (per minute),
  not written one line each once the per-minute count passes a bound.
- **Escapes are closed, coalesced.** A frame that does not parse into the request enum
  (`unparseable_frame`), a connection refused for the limit, and a pre-auth timeout are
  each recorded as a coalesced refusal line with a count per minute and the peer.
  Coalescing applies only to refusals, never to a granted mutation.
- **Order.** A mutation writes an `intent` line before the effect and an `outcome` line
  after it. A crash between them leaves an `intent` without an `outcome`, which the
  recovery sweep (§9) reports; the alternative (one line after) is rejected because a
  crash would then hide the effect.
- **Line format.** time, `credential_id`, peer uid/gid/(pid), method, the profile label
  and id, a parameter digest (counts and the ids themselves, because this file never
  leaves the machine), `outcome` (`granted` | `refused`) and a closed `reason` token
  (`not_in_owner_surface`, `account_outside_pool`, `sender_outside_ceiling`, `empty_list`,
  `unknown_profile`, `credential_rotated`, `surface_off`, `peer_rejected`,
  `audit_unavailable`, `rate_limited`, `slot_held`, `slot_in_use`, `conflict`,
  `room_not_in_scope`, `room_not_joined`, `joined_outside_scope`, `unparseable_frame`,
  and so on). Refusals before authentication (wrong secret, wrong peer) are recorded with
  the peer and no credential id.
- **Settings page:** the "Dispatcher access" section renders the last 50 entries from a
  Rust view (`OwnerSurfaceView.audit`), plus connected/last-seen, the list of
  dispatcher-created profiles, held slots, and a "last rejected" time. React draws; Core
  decides.
- **Diagnostics:** only tokens (`mcp.owner_surface`, method, outcome, reason). **No
  Matrix user, room or event ids**, because the diagnostics buffer is exported with bug
  reports and the repository rule is that diagnostics carry no private account data.
- **Fail closed, with one exception.** If the mutation audit line cannot be written, a
  mutation is refused with `audit_unavailable`. **`profile/revoke` (and the owner's own
  hold/revoke-all) proceeds** and reports loudly (a diagnostics token and a banner in the
  UI), because revoke is the emergency action and must not depend on a writable disk. A
  read is served when only the read audit is unwritable, with the same loud report.
- **Flood:** at most 60 requests per minute **per credential** (keyed on
  the active credential lineage across all connections and shared across the
  60 s rotation overlap), then `rate_limited`; further refusals in the
  same run are coalesced into one audit line with a count (and retired expired
  buckets flush and audit any pending coalesced summary). *Decision (#2191, settled by
  lead):* counting per connection allowed a caller to open up to four connections and
  multiply its budget to 240 requests/minute; keying the sliding window on
  the active credential lineage enforces the documented 60 requests/minute ceiling
  regardless of connection count or credential rotation.
- The dispatcher has no request that reads or clears the audit. The files are **not
  tamper-evident against the same uid**; a same-uid process can edit them.

## 8. D8, D9 — what the wake filter actually is

### 8.1 What each of the four settings does today

| Setting | Stops a message waking the agent | Stops a message reaching the model | Evidence |
| --- | --- | --- | --- |
| Allowed senders | **Yes**, before anything is stored (no row, nothing retained). But **device-wide**, not per profile or account. | **No.** It "guards the feed only; the room's own content stays readable through the other read tools". | `intake.rs:154-167`, `registry.rs:90-115`, `mention_feed.rs:20-24`, `handlers.rs:2159` (`wait_for_events`), `:597` (`read_room_messages`), `:508` (`search_messages`), `:2080` (`read_recent_activity`): none calls `sender_allowed`. |
| Per-room wake policy | **Yes** for messages: `none` records nothing, `mentions`/`all` only widen among allowed senders. An invite is not governed by it. Per agent account and room. | **No.** Reading is unaffected. | `intake.rs:41-69`, `settings.rs:1148-1157`. |
| Allowed rooms | **No.** Writes only. | **No.** "Reads never call this." Empty means unrestricted. Unprofiled connections are never restricted. | `handlers.rs:110-158`. |
| Profile grants | n/a | Yes, but per tool class (`read` is all-or-nothing). | `profiles.rs`, `consent.rs authorize`. |

So the dispatcher's three settings sort like this: **allowed senders** and **wake policy**
stop a row; **allowed rooms** hides nothing and stops no wake, it limits where the agent
may write.

### 8.2 Is "senders not on the list never reach the model" true?

No, for three separate reasons:

1. **Per profile: false.** The list is device-wide (`McpSettings`). A profile has no
   list of its own; two agents get the same one. The derived default excludes agent
   accounts (loop prevention), so letting the dispatcher's coordinator wake a slot
   agent means adding it globally and thereby letting it wake every agent.
2. **Never reach the model: false.** A non-listed sender's message never wakes the
   agent. But when a listed sender wakes it in the same room, or the harness polls, the
   agent calls `read_room_messages`, `search_messages`, `wait_for_events`,
   `read_recent_activity` or `get_attachment` and receives the non-listed sender's text.
   For a prompt-injection model of attack (the swarm's own concern), a stranger in a room
   the agent reads is a channel into the model even though they cannot wake it. Also
   unprofiled client-name connections reach the same accounts with none of this.
3. **The sender is an identity, not a trust level.** A listed sender in an encrypted room
   may use an unverified device; `sender_trust` is recorded and pushed as a hint and
   gates nothing (`intake.rs:112-132`).

### 8.3 What the design changes (D8) and what it does not (D9)

**D8 (stage 1, Core).** Allowed senders become a per-agent-account list:
`AgentAccounts.wake_senders: BTreeMap<agent_user_id, Vec<user_id>>`, beside `room_wake`
(`settings.rs:1066-1135`), with the same lifecycle: removed with the role, validated
non-empty at the request, set by a typed patch. The registry's check takes the
receiving account: `sender_allowed(receiving_user_id, sender)`
(`registry.rs:90-115`). Semantics:

- An account with **no** list uses today's device-wide effective set. Nothing changes for
  existing owners.
- An account **with** a list uses that list **instead of** the derived default (so a
  coordinator agent can be listed for one slot), **minus the owner's global `removed`**.
  **The meaning changes for those accounts**: the owner's global `added` no longer applies
  to them (the list replaces the device-wide set), and the existing UI text ("who may wake
  your assistants") would be wrong for them. "Global `removed` always wins" is a **new
  rule for per-account lists**: inside the global lists `MentionAllowedSenders::canonicalize`
  makes `added` win over `removed` (`settings.rs:1206-1214`). Stage 4 is the first UI and
  must show the per-account list and that it shadows the global one; stage 1 changes the
  existing text where it would mislead.
- An empty stored list is **nobody**, never everybody. This rule exists nowhere today; it
  needs the test in §11.
- **Lifecycle.** The per-account state (`wake_senders` and `room_wake`) is keyed by
  account and **outlives the profile**; a reused slot would inherit the previous job's
  list and `all` overrides. `create` therefore resets both, and revoke (dispatcher or
  owner) clears both. Test: create, set, revoke, create again, expect defaults.
- **Older readers.** `AgentAccounts` has no `deny_unknown_fields` (it deliberately avoids it,
  `settings.rs:1054`), so an older build that loads and saves the settings **drops the
  unknown `wake_senders` key** and the account silently reverts to the device-wide default,
  i.e. open. The mitigation is the schema version: the first stage that writes the key
  bumps `SETTINGS_SCHEMA_VERSION` (`crates/koushi-core/src/settings.rs:21`), and an older
  build then refuses the file as newer-than-known (`settings.rs:219`) instead of rewriting
  it. Stage 1 carries a round-trip test of both behaviours.

This is what makes the claim "per profile" true. It is hard for waking because the
check stays in `offer`, before storage: a non-listed sender produces no row and no push.

**D9 (not changed here).** The filter stays a **wake filter**. Making it a content filter
is a behaviour change to every read tool and to what agents can see, so it is a
separate decision, **after** the room read gate of D16 ships in stage 3. The design records its shape (stage 5): a per-profile
`read_filter: wake_senders` flag, on for delegate-created profiles, under which the
profiled read tools (`read_room_messages`, `get_message`, `search_messages`,
`wait_for_events`, `read_recent_activity`, `get_attachment`) replace the body of an
event from a non-listed sender with `{"filtered":"sender_not_allowed"}`, keeping event
id, sender, timestamp and thread links so conversation structure survives. Even then it
does not reach room names, topics, member display names or reply quotations inside a
listed sender's message. So the honest swarm wording is:

> who can **wake** an agent: Koushi's per-profile wake filter, hard (no row exists).
> What an agent can **read** in rooms it is in: not filtered by Koushi until the read
> gate lands, and never for room metadata.

The swarm design should downgrade the row until stage 5 or pair it with its own
controls. If neither the room gate (D16) nor the joined-set check (D15) is in place, the
swarm row reads "wake only" and the Settings page must not say who "can reach" an agent.
A non-listed sender can still reach the model through any read tool for any **unprofiled**
client on the shared socket; stage 5 covers `GrantSubject::Profile` only.

### 8.4 The floor

The wake filter's floor is these four rules. The dispatcher can neither disable nor
lower any of them, and each has a Core or host test:

1. the account's own messages never wake it (`intake.rs:42`);
2. no list means the derived default, an **empty** list means nobody, never everybody;
3. the owner's global `removed` always applies, whatever a per-account list says;
4. the allow-list is checked before the room policy, so `all` never admits a refused
   sender (`intake.rs:154-167`).

## 9. D11 — off by default, and revocation and loss

### Turning it on and off

- Off by default: no `owner/` directory, no socket, no listener. The switch is
  `scope.json.enabled`, **not** `mcp.enabled`, which defaults to true and also governs
  ordinary assistants. The surface additionally requires `mcp.enabled` (bridge running),
  so turning MCP off turns the surface off too; the reverse is not true.
- On: the owner opens "Dispatcher access" in the AI assistants page, picks the pool,
  confirms the ceiling and the template, and presses Create. The app writes the secret
  file once and binds `owner.sock`. The page shows the credential id, the secret file
  path and the socket path, never the secret.
- Off: the listener is unbound and the socket file removed; open connections get one
  final `Error{Unauthorized, reason:"surface_off"}`. **Off waits for an in-flight request
  for at most 10 s**; then it stops waiting and the connection is dropped. A mutating
  request is **not** one atomic write (§5.3), so an off during `create` can leave an
  orphan sender list or a row without a bound socket: the **recovery sweep** (§5.3 and
  at every enable and start) deletes orphan lists of pool accounts with no live profile
  and revokes a delegate row whose socket is not bound, and it reports any `intent`
  audit line without an `outcome`. The commit point is the profile row. The credential, scope and audit are kept so that "on" again is
  one click. **The profiles already created are not revoked**: agents running on
  `agentd` machines keep their sockets and grants until the owner revokes them, one by
  one or with "Revoke all dispatcher profiles". A dispatcher that finds the socket gone
  must treat it as "owner surface unavailable": existing agents continue, new jobs
  wait or fail with that message.
- "Remove dispatcher access" deletes the credential, the scope and the secret file.

### Loss and revocation

| Event | What happens |
| --- | --- |
| Secret rotated | `delegate.json` is written first with the new current verifier and the previous verifier kept valid for a **60 s overlap window**, then `delegate.secret` is replaced, so a dispatcher mid-request or re-reading the secret file is not cut off and cannot read a secret whose verifier is not yet on disk. During the 60 s overlap both credentials share one 60 req/min rate-limit budget. After 60 s the old verifier expires, new hellos with it are rejected, and live connections on it end at their next request with `Unauthorized/credential_rotated`. Profiles it created stay: ownership is `created_by: "delegate"`, not a credential id, so rotation orphans nothing. Audit keeps the old id. |
| Owner revokes a delegate profile in the UI | **The slot is held and the label is tombstoned** (D17): both the slot hold and a tombstone (`revoked_by:"owner"`) are written first (harmless if the revoke then fails), then the profile is revoked and the account's lists are cleared. The dispatcher's next request on it is `unknown_profile`; `create` for the slot returns `slot_held` until the owner presses **Release**, and `create` for the same label returns `label_revoked` until the owner explicitly clears the tombstone. "Revoke all dispatcher profiles" holds every slot and tombstones every revoked label. `profile/list` is the source of truth and carries `held_slots` and `tombstones` so the dispatcher stops the job instead of re-creating the profile in a loop. |
| Dispatcher revokes a profile (`profile/revoke`) | **The label is tombstoned** (D17): a tombstone (`revoked_by:"delegate"`) is written for the profile's canonical label before the profile is removed and the account's lists are cleared. The slot is **not** held (a fresh label may use the slot), but any subsequent `profile/create` for the same label is refused with `label_revoked` until the owner explicitly clears the tombstone. |
| Owner edits a delegate profile's lists in the UI | The owner's lists are separate (rooms) or last-writer (senders); the next `profile/list` shows the truth. The surface does not re-assert its own values. |
| Dispatcher not running | Nothing depends on it. The listener is passive, holds no state per dispatcher, and the app, every profile and every agent work without it. At most four concurrent **authenticated** owner connections, a 5 s handshake timeout and a 60 s idle timeout. |
| App not running | The socket does not exist; the dispatcher retries with backoff. Running agents also need Koushi, as today. |
| Retry after a timeout | `create` is idempotent on `(slot_account, label)` with identical parameters (different parameters are `conflict`); the `set` calls are idempotent by value; `revoke` is idempotent. |
| Slot account loses its agent role | The row shows `not_agent_account` in `profile/list`; it is not healthy and does not leave the pool silently. |
| Scope shrinks (pool or ceiling) | Existing profiles keep what they have; the next `set_senders`/`create` is checked against the new scope. The UI shows a profile now outside the ceiling. |

*Decision (#2191, settled by lead — rotation overlap and D17 tombstones):* immediate
invalidation on rotation risked cutting off an in-flight dispatcher request before it
could re-read `delegate.secret`, so rotation keeps the previous secret valid for a 60 s
overlap window (enforced against a clock, not wall-clock timers) before expiring it.
Separately, revoking a profile without a tombstone allowed the same label to be
recreated after a revoke or slot release; `profile/revoke` (and owner revokes of
delegate profiles) therefore record a persistent label tombstone in `scope.json` that
blocks `profile/create` for that label (`label_revoked`) until cleared by the owner.
Tombstones do not expire silently and are not evicted by count so the dispatcher cannot
flush a tombstone by churning revokes.

**Owner-only way to clear a tombstone:** call the host-only API
`ConsentBroker::clear_owner_tombstone(label)` (never exposed on `owner.sock` or agent
IPC; audited to `audit-mutations.jsonl` as `owner/clear_tombstone`). Until a future
settings-page control wires a Tauri command to `clear_owner_tombstone`, an operator on
the host may also stop Koushi and remove the label entry from the `tombstones` map in
`<data_dir>/mcp/owner/scope.json` (`0600`, owner-readable only).

## 10. Staging (D12)

All stages leave Koushi working and unreachable until the owner enables the surface.

**Stage 1 — Per-account allowed senders in Core (D8).** `AgentAccounts.wake_senders`,
the settings schema version bump (§8.3), the typed patch, `registry.sender_allowed(account, sender)`, `intake` passing
`own_user_id`, the canon amendment to the allow-list step in the wake-feed lifecycle.
No new authority: the owner's UI (or a follow-up) is the only writer. *Proves*, at Core
and host level, not UI: a non-listed sender produces no row and no push for account A
while the same sender still wakes account B; a coordinator agent listed for A wakes
only A; `removed` still wins; an empty stored list wakes nothing; removing the role
deletes the list; existing owners with no per-account list see byte-identical behaviour
(the existing `mention_feed/tests.rs` and `bridge/mentions.rs` pass unchanged).
*Out:* the surface, UI, the read gate.

**Stage 2 — The perimeter: transport, credential, audit, off-by-default.** `owner_surface`
module (listener copied from `profile_socket.rs`'s bind-in-staging-and-rename),
`OwnerHello`, credential file and verifier, peer check, `scope.json` with `enabled`,
the audit files, `owner_dir`, the path-length check and the `OwnerSurfaceView`. Serves **only** `status` and `profile/list`.
Host API only: `ConsentBroker::enable_owner_surface`, `rotate_*`, `disable_*`. *Proves*
(section 11): no agent route reaches it, every other method is refused and audited,
off means no socket, rotation closes a live connection, an unauditable request is
refused. Landing the perimeter before any authority lets review concentrate on
authentication and separation alone.

**Stage 3 — The mutating requests and the room read gate.** `profile/create`,
`set_senders`, `set_rooms`, `set_wake`, `revoke`; `created_by`; the templates; the pool,
per-account rooms and per-template live ceiling checks; `delegate_rooms` in `verdict` and
in the `ensure_room_allowed` early return; **the room read gate of D16**; the commit
order, the sweeper and the slot hold; tombstones. **Stage 3 cannot ship without the room
read gate and the joined-set check (D15/D16)**: they are what make "the dispatcher cannot
read" true in the sense of §4. *Proves*: the invariant table in section 11. Review
concentrates on the scope arithmetic.

**Stage 4 — Owner UI.** "Dispatcher access" section (enable, pool, ceiling, template,
socket group, rotate, remove, audit, badge, "Revoke all dispatcher profiles", "Release slot", "apply template to dispatcher profiles", per-account sender lists with the shadowing note, an owner-edit badge), `Tauri`
commands on the settings window's capability only, with the same remote-origin refusal
test as #2132 PR 3. The Linux owner path needs the CLI of #2109; until then a Linux
headless owner cannot provision it, which is stated in the stage, not hidden. *Proves*
headless: a vitest in `apps/desktop` beside `AiAssistantsSection.test.tsx` with a fake
backend, the secret absent from the DOM, enable/disable/rotate flows, and the badge.

**Stage 5 — Sender read gate (decision pending; not a precondition for stage 3).** D9's `read_filter`, on only for
delegate-created profiles, and the canon sentence. *Proves*: a host test where a
non-listed sender's message is returned by none of the six read tools except as the
placeholder, and that structure fields survive. Not started until the reviewer decides
whether the cost (agents lose room context from strangers) is wanted. Stage 3 does not
wait for it, because D16 and D15 bound the read surface to rooms, and a scope room's
members are checked at `create`.

Why this order: stage 1 is independently valuable and makes "per profile" true; stage 2
adds a perimeter that grants nothing; stage 3 is the only stage that adds authority; the
UI comes last because until it exists the surface cannot be turned on, and that is the
safe default.

## 11. Test strategy

Levels: **Core unit** (`koushi-core` intake, `koushi-state` settings), **host/bridge**
(`crates/koushi-mcp-host/tests/bridge`, using `tests/support`), **headless UI**. The
proofs for the claims that matter are host/bridge tests; the UI is confirmation.

| Claim | Level | Test |
| --- | --- | --- |
| A non-listed sender never wakes account A, and still wakes B (stage 1) | Core unit + bridge | `mention_feed/tests.rs`-style intake with two accounts and one sender; `bridge/subscription.rs`-style push: A receives no row and no `Push`, B receives it. |
| Floor invariants (stage 1) | Core unit | Own message; no list; empty list; `removed` vs per-account list; allow-list before `all`. Table-driven like `wake_policy_tests.rs`. |
| No agent route reaches the owner surface (stage 2) | Bridge | Connect on (a) a profile socket, (b) the shared socket with a valid token and profile, (c) the controller. Send every owner method name; each is `unsupported bridge method`. Present the delegate credential in every agent hello field; `Unauthorized`. Conversely, send `tools/call`, `subscribe`, `controller/narrow` to the owner socket: refused, and nothing changes. The method list is generated from `METHODS` and the owner enum, so a new method without a row fails. |
| Wrong secret, unknown id, wrong peer uid, are one outcome (stage 2) | Bridge | Identical reply; the dummy verifier path runs; audited as `peer_rejected` / no credential id. |
| Off by default, off is off (stage 2) | Bridge (`bridge_lifecycle.rs` style) | A fresh data dir has no `owner/` and no socket. Enable: socket exists, mode `0600`. Disable: socket file gone, open connection gets `surface_off`, the credential file survives, a profile created earlier still serves its own socket. |
| Rotation (stage 2) | Bridge | A live connection's next request is `credential_rotated`; the old secret is rejected; profiles remain. |
| Every request is audited, granted or refused, with caller and reason (stage 2/3) | Bridge | After each case above, read `audit.jsonl`: one line, the right method, outcome, reason, uid/pid. A read-only audit directory makes the next request `audit_unavailable` and no state changes. |
| A request set, and nothing more (stage 3) | Bridge | Send each name from a list of every agent method, every Tauri command name, `profile/set_grants`, `profile/set_budget`, `controller/*`, `settings/*`: `not_in_owner_surface`, `profiles.json`, `scope.json` and the settings file byte-identical. |
| Scope (stage 3) | Bridge | Create for an account outside the pool, a non-agent account, an account with a live profile, the owner's own account: all refused with no foreign-account difference in shape. A sender outside the ceiling, an empty list, an empty room list, a Space id not joined: refused. |
| Born restricted, by ordering (stage 3) | Bridge | Kill the surface at each of the three commit steps (§5.3): after the sender list, after the row, before bind. At every point the profile is either absent or has non-empty sender list and `delegate_rooms`; the orphan list is removed by the sweep; a delegate row with an empty `delegate_rooms` refuses every read and write. Never an open profile. |
| Early return (stage 3) | Bridge | Owner list empty, delegate list non-empty: a write in a room outside the delegate list is refused. |
| Room read gate (D16, stage 3 + #2191) | Bridge | A delegate profile reads, lists, searches and receives mentions only from `owner ∩ delegate` rooms across all eight read tools (including `list_rooms` and `wait_for_mentions`); a room outside is refused or filtered; an owner-created profile is unchanged. |
| Joined-set check (D15, stage 3) | Bridge | `create` for an account joined to a room outside its scope rooms: `joined_outside_scope`; a scope room with a member outside ceiling ∪ pool ∪ owner accounts: `room_member_outside_ceiling`; a listed room the slot has left: `room_not_joined`, distinct from `room_not_in_scope`. |
| Slot hold & tombstones (D17, stage 3 + #2191) | Bridge | After an owner revoke, the dispatcher's next `create` is `slot_held`; after release a new label succeeds while the revoked label stays `label_revoked` until `clear_owner_tombstone`. A dispatcher `profile/revoke` does not hold the slot, writes a tombstone blocking recreation of the same label (`label_revoked`), and allows a fresh label. |
| Lifecycle reset (stage 3) | Bridge | create, set senders and wake `all` (by the owner), revoke, create again: defaults. |
| One live profile per account (stage 3) | Bridge | Two concurrent `create` for one slot: exactly one succeeds; the same key with different parameters is `conflict`; an owner-created live profile for the slot refuses `create`. |
| Per-template ceiling (stage 3) | Bridge | A `worker` profile cannot list the slot account or any pool account as a sender; the ceiling is checked against the live signed-in set: an account signed out since enabling is refused. |
| Wake cap (stage 3) | Bridge | `set_wake` with `all` is refused. |
| Rotation overlap (#2191) | Bridge + Unit | During the 60 s overlap window an existing live connection and a new connection with the previous secret both work; once 60 s elapse, the old secret is rejected and the old live connection ends with `credential_rotated`. |
| Per-credential rate limit (#2191) | Bridge + Unit | Two connections authenticated with the same credential share one 60 requests/minute sliding window; the 61st request across them is `rate_limited`. |
| Pre-auth starvation (stage 2) | Bridge | Four unauthenticated connections of the same uid do not prevent an authenticated connection. |
| Revoke with the audit unwritable (stage 3) | Bridge | `revoke` proceeds and a loud report is emitted; `create` is refused. |
| Audit escapes (stage 2) | Bridge | Unparseable frames, over-limit connections and pre-auth timeouts each produce a coalesced line; 1000 `status` calls do not remove a granted mutation from `audit-mutations.jsonl`. |
| Path length (stage 2) | Unit | A path over the platform `sun_path` limit fails with `socket_path_too_long`. |
| Older readers (stage 1) | Core unit | A settings file with `wake_senders` is read by a build with the older schema version as newer-than-known and not rewritten. |
| Slot loses its role (stage 3) | Bridge | The row is `not_agent_account` in `profile/list`. |
| Owner edit visible (stage 4) | vitest | The owner narrows a list; the dispatcher's next `set_senders` is accepted (last writer wins) and the UI shows a badge. |
| Owner always wins (stage 3) | Bridge | Owner sets a room list and the dispatcher a different one: a write is allowed only in the intersection. The owner's `removed` sender stays refused after `set_senders`. The owner revoking a delegate profile makes the dispatcher's next call on it `unknown_profile`. |
| No grant change (stage 3) | Bridge | The grants of a created profile equal the template after every `set_*`; a request with a `grants` field is `invalid_params/unknown_field`. A template change by the owner does not alter existing profiles. |
| Only its own profiles (stage 3) | Bridge | An owner-created profile is invisible to `profile/list` and `unknown_profile` to every `set_*`/`revoke`. |
| App settings untouched (stage 3) | Bridge | A full settings-file diff after each granted request contains only `agent_accounts.room_wake` and `agent_accounts.wake_senders` (and the schema version key, once). |
| Secret hygiene | Unit | The delegate secret is absent from `Debug`, diagnostics, snapshot DTOs, argv and the audit file; the file is created `0600` with `O_EXCL`; a stale orphan is swept. |
| Headless UI (stage 4) | vitest | Enable flow, secret absent from DOM, audit rows, badge, revoke-all, remote-origin capability refusal. |
| Sender read gate (stage 5) | Bridge | The six read tools return the placeholder for a non-listed sender and keep structure fields. |

## 12. Open points for the reviewer

1. **Joining — decided (D15, §5.4).** The owner joins a slot account to its rooms before it
   enters the pool, and the scope lists those rooms. `profile/accept_invite` is withdrawn.
   The reviewer should still check the failure mode: a schedule that names a room outside
   the scope must be refused with the same sentence the owner sees, not silently skipped.
2. **Bearer secret versus a signed hello (D2), and topology.** The design uses the
   repository's usual secret-file pattern, **assumes the dispatcher is on the machine that
   runs Koushi** (§4), and reserves `kind` in the hello for a public-key proof. A
   dispatcher on another machine (forwarded socket) is **not supported** by stage 2 and is
   a decision for the owner: either run the dispatcher on that machine, or build the
   signed hello and an owner-run forwarder first.
3. **One template or named templates (D4).** One in stage 3. The swarm should say
   whether it needs reader and sender roles before stage 3 starts.
4. **Read gate (D9).** Whether to build it at all. Until then the swarm's claim must
   read "wake", not "reach the model".
5. **Sender trust.** `sender_trust` is a hint (#2159). Making a profile require a
   verified sender device is a further per-profile switch and is not proposed here.
6. **Same-user isolation.** Does not exist (§3). The surface is for agents that run on
   other machines or in containers that get only a profile socket.
7. **Limits** are starting values, not API. **Per credential:** 60 requests per minute,
   the 60 s rotation overlap. **Per device:** 4 authenticated connections, the pre-auth cap,
   5 s / 60 s timeouts, 50 audit rows shown, audit files (1 MiB × 8 mutations, × 4
   reads), 64 tombstones / 7 days, the 10 s off wait.
8. **Canon edits** land with the implementing stages: the allow-list step in
   `state-machine.md` (stage 1); an "Owner surface" paragraph in the Agent Path and the
   MCP rule in `REPOSITORY_RULES.md` (stage 2); the template and ownership rules
   (stage 3).
9. **Windows.** No owner surface in stage 1, like profile sockets.

## 13. Disposition of the independent review (revision 1)

Every finding was checked against the code it names. All were accepted; the two places
where this note chose a narrower form than the reviewer suggested say why.

| Finding | Disposition | Where |
| --- | --- | --- |
| B1 the dispatcher can read | Accepted in full: plain statement, `create` refused when the joined set leaves the scope, room read gate in stage 3 (not stage 5) | §4, §5.2, §5.4, D15, D16 |
| B2 born restricted is not one write | Accepted: sender list, then row, then bind; sweeper; fail-closed empty `delegate_rooms`; `ensure_room_allowed` early return tests `delegate_rooms` | §5.3 |
| B3 owner revoke does not stick | Accepted: revoke by the owner holds the slot, `slot_held` until release | §9, D17 |
| I1 per-template ceiling, live validation | Accepted | §5.2 |
| I2 directory, path length, topology | Accepted; topology decided as same machine, remote is an open owner decision | §3, §4, §12.2 |
| I3 device-wide meaning changes, older readers | Accepted; older readers solved by a schema version bump | §8.3 |
| I4 per-account state outlives the profile | Accepted: reset on `create`, clear on revoke | §8.3, §5.3 |
| I5 one live profile per account | Accepted: check inside the writer lock and `with_lock`; `conflict` on changed parameters | §5.2 |
| I6 audit holes | Accepted: two files, escapes coalesced, intent/outcome, revoke proceeds | §7 |
| I7 "atomic write" wrong | Accepted: commit point defined, 10 s bounded off, recovery sweep | §9 |
| I8 stage 5 vs stage 3 | Accepted: stage 3 needs the room gate and joined-set check; stage 5 is not a precondition | §10 |
| D15 per-account scope, `room_not_joined`, `joined: bool`, standing rooms | Accepted | §5.2, §5.4 |
| D4 template gaps | Accepted: `message_actions` in, namespaces and budget stay owner-only, "apply template" in stage 4 | §5.1 |
| D3 `set_wake: all` | Accepted: capped at `none`/`mentions` | §5.3 |
| D2 starvation, rotation overlap | Accepted: slots counted after authentication, 60 s overlap | §4 |
| D1 `peer_cred` | Accepted | §3 |
| Test table, minor items | Accepted; added to §11, `status` returns scope and templates, `not_agent_account`, tamper note, limits split | §5, §7, §11, §12 |

Two narrower choices: the reviewer's "pool-closed default" idea (a pool account with no
list wakes nobody) was **not** adopted because Core would then need the host's `scope.json`;
the commit order and sweeper reach the same safety without that coupling. The sender read
gate stays out of stage 3 on the reviewer's own reasoning (I8), with the room gate and the
member check as the substitute and the later-joiner residual stated.
