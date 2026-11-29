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
| D2 | One **delegate credential**, created by the owner in the app, stored as a SHA-256 verifier, secret written once to a `0600` file. The socket is `0600` (or `0660` for an owner-named group) and the host also checks the peer's uid. Rotation replaces it. |
| D3 | Seven requests: `status`, `profile/create`, `profile/list`, `profile/set_senders`, `profile/set_rooms`, `profile/set_wake`, `profile/revoke`. Every other name is refused and audited. |
| D4 | **Grants are not editable by the dispatcher, and the dispatcher still does not need to edit them.** The owner authors one *grant template*; `profile/create` applies it. The request carries no grant field. |
| D5 | The dispatcher works inside an **owner-defined scope**: a pool of slot accounts, **the rooms those accounts are already joined to**, a sender ceiling, the template, a socket root. It sees and touches only profiles it created. |
| D6 | A delegate-created profile is **born restricted**: `create` requires a non-empty sender list and a non-empty room list. There is no window in which it is open. |
| D7 | Delegate-created profiles are **socket profiles** (#2156). No profile secret ever crosses the surface. |
| D8 | Allowed senders become **per agent account** (new Core state beside `room_wake`), because today they are device-wide. The owner's global `removed` and the account's own id always win. |
| D9 | The wake filter is hard **for waking** after D8. It is **not** a content filter: every read tool still returns what a non-listed sender wrote. A read gate is specified here (stage 5) but is a separate decision, and the swarm's claim must be worded "never wake" until it lands. |
| D10 | Audit: an append-only owner-readable file, the settings page rendering a Rust view of it, and diagnostics tokens without Matrix ids. A request that cannot be audited is refused. |
| D11 | Off by default, with its **own** switch (not `mcp.enabled`, which defaults to on). Turning it off unbinds the socket; it does **not** revoke the profiles already created. |
| D15 | **Joining is the owner's precondition.** A slot account enters the pool already joined by the owner to the rooms it will work in; the scope lists those rooms and `set_wake`/`set_rooms` accept only them. `profile/accept_invite` is withdrawn. |
| D12 | Five stages: per-account senders in Core; the surface perimeter serving two read-only requests; the mutating requests; the owner UI; the optional read gate. |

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
attachments, and `set_senders` on it lists **who may ask**, not who may command. Nothing else in the request set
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
  connection has none (`handlers.rs:110-118`).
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

- **Different file, different directory.** `owner/` is `0700`; the socket is not a
  profile socket, so nothing that bind-mounts a profile socket into an agent's
  container ever sees it. An agent on the shared socket or on a profile socket has no
  path to open.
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
- The dispatcher reads the file (it is on the same machine) and sends
  `OwnerHello{credential_id, secret}`. The owner can place the file where the
  dispatcher's user can read it by choosing the socket group (§5.2).
- **Peer check.** The host reads the connecting peer's uid, gid and pid (`SO_PEERCRED`
  on Linux, `LOCAL_PEERCRED`/`getpeereid` on macOS) and requires the uid to be the
  app's own or one of the uids the owner listed. The peer's uid and pid go into the
  audit entry as the **caller**. This is defence in depth and an audit source; the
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

### What an attacker holding the dispatcher's secret can do

Needs: the secret file, a connection to the `0600`/group socket, and passing the peer
check. Then, **within the owner's scope and only on profiles the surface itself
created**:

- create a profile for a pool account, with the owner's template grants, born with a
  sender list inside the ceiling and a non-empty room list, and receive its socket
  path;
- change the senders (inside the ceiling), the rooms (non-empty), a wake policy
  (inside the profile's rooms) of those profiles; list and revoke them;
- **become that agent**: connect to the socket of a profile it created and use the
  template grants in the rooms it chose. This is inherent: the dispatcher starts the
  agents, so it must be able to hand them a working profile. The bound on it is the
  template, the pool and the owner's room list, and the owner sees every such profile
  with a "created by dispatcher" badge.

It **cannot**: reach any account outside the pool or learn the pool's size; touch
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
| `status` | none | `{role:"owner_delegate", app_version, surface_enabled:true}` | Always served. |
| `profile/create` | `slot_account`, `label`, `senders[]`, `rooms[]` (and optional `spaces[]`) | `{profile_id, socket_path, account_id}` | `slot_account` must be in the pool and an agent account, with no live profile; `senders` non-empty and inside the ceiling; `rooms` ∪ `spaces` non-empty and valid. Grants are the template. A repeat of the same `(slot_account, label)` returns the existing profile (idempotent). |
| `profile/list` | none | rows of the profiles this surface created | id, label, account id, status, connected, subscribed, grants (read-only), senders, rooms, wake overrides, `revoked_by` tombstones (§9). |
| `profile/set_senders` | `profile_id`, `senders[]` | `{profile_id}` | Non-empty, inside the ceiling. |
| `profile/set_rooms` | `profile_id`, `rooms[]`, `spaces[]` | `{profile_id}` | Non-empty, valid. Writes the **delegate** list, which is intersected with the owner's (§5.3). |
| `profile/set_wake` | `profile_id`, `room_id`, `policy` | `{profile_id}` | Room must be one the account has joined and, when the profile has a room list, inside it. |
| `profile/revoke` | `profile_id` | `{revoked: bool}` | Idempotent. |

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
owner-authored. Stage 3 ships one template.

The template defaults to `read` only. Until the owner raises it, a created agent can
read and wake but not send, which is safe and visibly wrong, not silently broad.

### 5.2 Scope (D5) — the owner's side of the contract

Stored in `<data_dir>/mcp/owner/scope.json` (`0600`, written only by the owner path
under a file lock; same fail-closed rules as `profiles.json`: missing, malformed or
newer-schema grants nothing, and is never overwritten):

- `enabled` (default `false`);
- `pool`: agent-account user ids the dispatcher may bind. An account that loses its
  agent role leaves the pool in effect (the profile answers `not_agent_account`, as in
  #2132);
- `sender_ceiling`: user ids the dispatcher may list as senders. Default: the derived
  device-wide allow-list at the time of enabling (the owner's own non-agent accounts).
  The owner adds a person or a coordinating agent account here deliberately;
- `template`: the grant flags of §5.1;
- `socket_root` and `socket_group`: where the profile sockets of delegate-created
  profiles are created and with which mode (`0600`, or `0660` for a named group), the
  same inputs `ProfileSocket` takes. The dispatcher never names a path, so it cannot
  point a socket at a file it should not overwrite;
- `allowed_peer_uids`: see D2.

Ownership: a profile row gains `created_by: "owner" | "delegate"`. The surface reads and
writes only `delegate` rows. The UI shows a badge and a "Revoke all dispatcher
profiles" button, the one-click answer to "I lost trust in the dispatcher".

One live delegate profile per pool account. That makes a per-account sender list
(D8) identical to a per-profile one, and makes `create` naturally idempotent.

### 5.3 Born restricted (D6) and the owner always wins

Two facts today make a naive "create, then set" unsafe:

1. an **empty allowed-rooms list means unrestricted writes** (`handlers.rs:144`);
2. the sender list is device-wide, so a fresh profile would be woken by whoever the
   owner's global list admits.

So `create` takes the sender and room lists as required, non-empty parameters and
applies them in the same store write that creates the row. There is no moment at which
a delegate-created profile has an empty list. The two `set` calls reject an empty list;
**the dispatcher can narrow and re-aim, never lift**. To stop an agent entirely it
revokes the profile.

Rooms are two lists with an intersection, never one list with two writers: the profile
row gets a `delegate_rooms` field, and the write verdict becomes
`owner ∩ delegate ∩ controller narrowing` (a small extension of `allowed_rooms::verdict`,
`allowed_rooms.rs:128-143`). The owner's list, if the owner sets one in the UI later,
still binds. The controller (#2157) stays as it is; it is a different holder with a
different job.

### 5.4 Joining is the owner's precondition, not the surface's job (D15)

"Invite it to the job's room" is the dispatcher's own Matrix account acting, and a Matrix
invitation is **not membership**: until the slot account itself joins, every read and
write in that room fails (`the room is not joined`) and nothing in that room wakes it.
Nothing in the agent tools or in this request set joins a room, and adding a `join` for an
agent would widen what an agent may do; `set_wake` would then fail anyway
(`RoomWakeError::RoomNotJoined`, `room_wake.rs:79-85`).

**Decision (owner, 2026-11-29): the owner joins first.** A slot account enters the `pool`
only after the owner has **already joined it to the rooms it will work in**. The scope
therefore carries `rooms`: the room ids the pool's accounts are known to be joined to, and
`profile/set_wake` and `profile/set_rooms` accept **only those ids**. A room the owner
adds later is added to `scope.json` in the same step as the invitation, and the dispatcher
then sees it in the next `status`.

Consequences, all of them wanted:

- A missing join is a **visible setup error** ("this room is not in the scope"), not a
  half-provisioned agent that silently cannot work.
- The dispatcher never needs a join, so **no agent gains the ability to enter a room by
  itself**; the invitation in the wake feed (`kind: "invite"`) remains the agent's signal
  that something is pending with the owner.
- The old proposal, `profile/accept_invite`, is **withdrawn**. If the operational cost of
  joining by hand becomes real, it comes back as its own design note with its own
  constraints (only an invite already pending, only from a sender on the profile's list).

## 6. D4/D8 — what the owner surface must never do

| Never | How it is made structurally true |
| --- | --- |
| Reach another account | `create` checks the pool and the agent role; every other request resolves `profile_id` among `created_by: "delegate"` rows only; there is no account-level request. A foreign or unknown id is `unknown_profile`, identical for both. |
| Read messages, search, fetch an attachment | The surface holds `OwnerOps` and no `Shared`/dispatcher; a test builds the owner handler and asserts it has no route to a tool. |
| Send as the account | Same. It creates profiles with the template; it cannot call `send_message`. (It can hand the agent a profile that sends, §4.) |
| Change the app's own settings | Core writes happen through exactly two typed patches built in the host (`AgentRoomWakePatch`, and the new per-account sender patch of D8). The surface never accepts patch JSON. A test diffs the whole settings file after every request and asserts only those keys changed. |
| Create or widen a grant | No grant field exists in any request (`deny_unknown_fields`); grants come from the template; `set_*` do not touch grants. |
| Disable the wake filter's floor | The floor is four invariants, §8.4, enforced in Core and in the request validation: no empty-means-everyone, never the account itself, the owner's `removed` wins, allow-list before policy. |
| Touch owner-created profiles, the scope, the credential or the audit file | Different rows, different files, no request for them. |

Also never exposed: approvals, wake budget, state namespaces, agent role changes,
sign-in/out, `mcp.enabled`.

## 7. D10 — audit

Every request on the owner socket, granted or refused, and every handshake outcome,
is recorded.

- **Authoritative record:** `<data_dir>/mcp/owner/audit.jsonl` (`0600`, append-only,
  rotated at 1 MiB, four files kept). One line: time, `credential_id`, peer uid/gid/pid,
  method, the profile label and id, a parameter digest (counts, and the ids themselves,
  because this file never leaves the machine), `outcome` (`granted` | `refused`) and a
  closed `reason` token (`not_in_owner_surface`, `account_outside_pool`,
  `sender_outside_ceiling`, `empty_list`, `unknown_profile`, `credential_rotated`,
  `surface_off`, `peer_rejected`, `audit_unavailable`, `rate_limited`, and so on).
  Refusals before authentication (wrong secret, wrong peer) are recorded with the peer
  and no credential id.
- **Settings page:** the "Dispatcher access" section renders the last 50 entries from a
  Rust view (`OwnerSurfaceView.audit`), plus connected/last-seen, the list of
  dispatcher-created profiles, and a "last rejected" time. React draws; Core decides.
- **Diagnostics:** only tokens (`mcp.owner_surface`, method, outcome, reason). **No
  Matrix user, room or event ids**, because the diagnostics buffer is exported with bug
  reports and the repository rule is that diagnostics carry no private account data.
- **Fail closed:** if the audit line cannot be written, the request is refused with
  `audit_unavailable`. Reads count: `profile/list` is audited too.
- **Flood:** at most 60 requests per minute per credential, then `rate_limited`;
  further refusals in the same minute are coalesced into one audit line with a count.
- The dispatcher has no request that reads or clears the audit.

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
- An empty stored list is **nobody**, never everybody.

This is what makes the claim "per profile" true. It is hard for waking because the
check stays in `offer`, before storage: a non-listed sender produces no row and no push.

**D9 (not changed here).** The filter stays a **wake filter**. Making it a content filter
is a behaviour change to every read tool and to what agents can see, so it is a
separate decision. The design records its shape (stage 5): a per-profile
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
controls (agents only join job rooms the dispatcher created and only the listed
accounts are invited).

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
  final `Error{Unauthorized, reason:"surface_off"}` and close once the request in
  flight finishes (each mutating request is one atomic store write, so an off never
  leaves half a profile). The credential, scope and audit are kept so that "on" again is
  one click. **The profiles already created are not revoked**: agents running on
  `agentd` machines keep their sockets and grants until the owner revokes them, one by
  one or with "Revoke all dispatcher profiles". A dispatcher that finds the socket gone
  must treat it as "owner surface unavailable": existing agents continue, new jobs
  wait or fail with that message.
- "Remove dispatcher access" deletes the credential, the scope and the secret file.

### Loss and revocation

| Event | What happens |
| --- | --- |
| Secret rotated | The verifier is replaced; live connections end at their next request with `Unauthorized/credential_rotated` (the controller's `still_current` check, `controller.rs:123-126`). Profiles it created stay: ownership is `created_by: "delegate"`, not a credential id, so rotation orphans nothing. The new secret file is written; the dispatcher re-reads it. Audit keeps the old id. |
| Owner revokes a delegate profile in the UI | The dispatcher's next request on it is `unknown_profile`. `profile/revoke` is idempotent (`revoked:false`). `profile/list` is the source of truth, and carries a bounded tombstone list (`revoked_by:"owner"`, 64 entries / 7 days) so the dispatcher stops the job instead of re-creating the profile in a loop. The slot account becomes free but is not blacklisted. |
| Owner edits a delegate profile's lists in the UI | The owner's lists are separate (rooms) or last-writer (senders); the next `profile/list` shows the truth. The surface does not re-assert its own values. |
| Dispatcher not running | Nothing depends on it. The listener is passive, holds no state per dispatcher, and the app, every profile and every agent work without it. At most four concurrent owner connections, a 5 s handshake timeout and a 60 s idle timeout. |
| App not running | The socket does not exist; the dispatcher retries with backoff. Running agents also need Koushi, as today. |
| Retry after a timeout | `create` is idempotent on `(slot_account, label)`; the `set` calls are idempotent by value; `revoke` is idempotent. |
| Scope shrinks (pool or ceiling) | Existing profiles keep what they have; the next `set_senders`/`create` is checked against the new scope. The UI shows a profile now outside the ceiling. |

## 10. Staging (D12)

All stages leave Koushi working and unreachable until the owner enables the surface.

**Stage 1 — Per-account allowed senders in Core (D8).** `AgentAccounts.wake_senders`,
the typed patch, `registry.sender_allowed(account, sender)`, `intake` passing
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
the audit file and the `OwnerSurfaceView`. Serves **only** `status` and `profile/list`.
Host API only: `ConsentBroker::enable_owner_surface`, `rotate_*`, `disable_*`. *Proves*
(section 11): no agent route reaches it, every other method is refused and audited,
off means no socket, rotation closes a live connection, an unauditable request is
refused. Landing the perimeter before any authority lets review concentrate on
authentication and separation alone.

**Stage 3 — The mutating requests.** `profile/create`, `set_senders`, `set_rooms`,
`set_wake`, `revoke`; `created_by`; the template; the pool and ceiling checks;
`delegate_rooms` in `verdict`; born-restricted creation; tombstones. *Proves*: the
invariant table in section 11. Review concentrates on the scope arithmetic.

**Stage 4 — Owner UI.** "Dispatcher access" section (enable, pool, ceiling, template,
socket group, rotate, remove, audit, badge, "Revoke all dispatcher profiles"), `Tauri`
commands on the settings window's capability only, with the same remote-origin refusal
test as #2132 PR 3. The Linux owner path needs the CLI of #2109; until then a Linux
headless owner cannot provision it, which is stated in the stage, not hidden. *Proves*
headless: a vitest in `apps/desktop` beside `AiAssistantsSection.test.tsx` with a fake
backend, the secret absent from the DOM, enable/disable/rotate flows, and the badge.

**Stage 5 — Read gate (decision pending).** D9's `read_filter`, on only for
delegate-created profiles, and the canon sentence. *Proves*: a host test where a
non-listed sender's message is returned by none of the six read tools except as the
placeholder, and that structure fields survive. Not started until the reviewer decides
whether the cost (agents lose room context from strangers) is wanted.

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
| Born restricted (stage 3) | Bridge | After `create`, with the surface killed mid-way (crash points around the store write), the row either does not exist or has non-empty sender and room lists. Never an open profile. |
| Owner always wins (stage 3) | Bridge | Owner sets a room list and the dispatcher a different one: a write is allowed only in the intersection. The owner's `removed` sender stays refused after `set_senders`. The owner revoking a delegate profile makes the dispatcher's next call `unknown_profile`. |
| No grant change (stage 3) | Bridge | The grants of a created profile equal the template after every `set_*`; a request with a `grants` field is `invalid_params/unknown_field`. A template change by the owner does not alter existing profiles. |
| Only its own profiles (stage 3) | Bridge | An owner-created profile is invisible to `profile/list` and `unknown_profile` to every `set_*`/`revoke`. |
| App settings untouched (stage 3) | Bridge | A full settings-file diff after each granted request contains only `agent_accounts.room_wake` and `agent_accounts.wake_senders`. |
| Secret hygiene | Unit | The delegate secret is absent from `Debug`, diagnostics, snapshot DTOs, argv and the audit file; the file is created `0600` with `O_EXCL`; a stale orphan is swept. |
| Headless UI (stage 4) | vitest | Enable flow, secret absent from DOM, audit rows, badge, revoke-all, remote-origin capability refusal. |
| Read gate (stage 5) | Bridge | The six read tools return the placeholder for a non-listed sender and keep structure fields. |

## 12. Open points for the reviewer

1. **Joining — decided (D15, §5.4).** The owner joins a slot account to its rooms before it
   enters the pool, and the scope lists those rooms. `profile/accept_invite` is withdrawn.
   The reviewer should still check the failure mode: a schedule that names a room outside
   the scope must be refused with the same sentence the owner sees, not silently skipped.
2. **Bearer secret versus a signed hello (D2).** The design uses the repository's usual
   secret-file pattern and reserves `kind` in the hello for a public-key proof. If the
   dispatcher will run under a different OS user or machine, the reviewer may prefer the
   signature first.
3. **One template or named templates (D4).** One in stage 3. The swarm should say
   whether it needs reader and sender roles before stage 3 starts.
4. **Read gate (D9).** Whether to build it at all. Until then the swarm's claim must
   read "wake", not "reach the model".
5. **Sender trust.** `sender_trust` is a hint (#2159). Making a profile require a
   verified sender device is a further per-profile switch and is not proposed here.
6. **Same-user isolation.** Does not exist (§3). The surface is for agents that run on
   other machines or in containers that get only a profile socket.
7. **Limits** (4 connections, 60 requests per minute, 50 audit rows shown, 1 MiB × 4,
   64 tombstones / 7 days, 5 s / 60 s timeouts) are starting values, not API.
8. **Canon edits** land with the implementing stages: the allow-list step in
   `state-machine.md` (stage 1); an "Owner surface" paragraph in the Agent Path and the
   MCP rule in `REPOSITORY_RULES.md` (stage 2); the template and ownership rules
   (stage 3).
9. **Windows.** No owner surface in stage 1, like profile sockets.
