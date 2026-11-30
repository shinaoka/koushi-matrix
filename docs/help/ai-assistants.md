# Connect an AI assistant (MCP)

Koushi can act as a local [Model Context Protocol](https://modelcontextprotocol.io)
server for Claude Code, Codex, pi, DeepSeek Harness, and any other stdio MCP
client. The assistant runs on the same computer and talks to the Koushi app you
already have open, so it can search your messages and send replies without ever
holding your encryption keys. Koushi asks you before an assistant can use each
account and each permission.

[Back to the user guide](README.md)

## What the assistant can do

| Tool | What it does | Permission |
| --- | --- | --- |
| `list_accounts` | Lists the signed-in accounts and whether each is ready. | none |
| `list_rooms` | Lists rooms and direct messages with names, encryption state, unread counts, the Spaces each room belongs to, and the latest event's sender and time. | read |
| `list_spaces` | Lists the Spaces this account is in, with their ids, names, and which Space holds which, so a room name that repeats can be resolved to the right Space. | read |
| `list_space_rooms` | Lists what one Space contains: its rooms and sub-Spaces, with whether each is joined and whether the Space marks it suggested. | read |
| `read_room_messages` | Reads a room's recent messages, newest first, with sender, time, and text. | read |
| `search_messages` | Searches decrypted history and returns room, event id, sender, timestamp, and a snippet. | read |
| `get_attachment` | Downloads one attachment into Koushi's media cache and returns its path. | attachments |
| `send_message` | Sends a message, optionally as a reply, or sends local files with an optional caption. | send; also attachments when sending files |
| `send_thread_reply` | Posts a plain-text reply in a thread, optionally quoting and mentioning one message of that thread. `send_message` and `send_thread_reply` take an optional `mentions` list of user ids that is exactly the event's `m.mentions.user_ids`: a reply then does not add the replied-to sender, and an empty list mentions nobody. Omit it to keep the default. | send |
| `draft_message` | Puts plain text into a room's or a thread's composer as a draft for you to review, edit, and send. Replaces, with `replace`, a draft an assistant staged that you have not touched. Never sends. Refused while Koushi is not admitting sends (Secure Backup not ready), because the message box is read-only then. | draft |
| `get_draft` | Reads back what a room's or a thread's composer currently holds, and whether it is the assistant's untouched draft, your own text, or empty. Changes nothing. | draft |
| `get_room_state` | Reads the current value of one room state event of a joined room, for example a broker's published free slots. Room state is never encrypted. | read |
| `list_room_state` | Lists the current room state events of one type in a joined room, one per state key. | read |
| `set_room_state` | Sets a room state event of a **custom** type, inside a namespace you allowed for that agent profile (for example `org.example.swarm.*`). `m.*` and other protocol types, including membership, power levels and encryption, are always refused, and so is any type outside the namespaces. It is a grant of its own that only you give for a profile; there is no approval dialog for it. Nothing secret belongs in room state: every member of the room can read it. | profile namespaces; allowed rooms apply |
| `get_message` | Fetches one message by its event id, with sender, time, the body after its latest edit, reactions, and its thread or reply relation. | read |
| `react_to_message` | Adds the assistant account's reaction to a message. Repeating it with the same reaction does nothing. | message actions |
| `unreact_to_message` | Removes every reaction of that account with the given key from a message. | message actions |
| `edit_message` | Replaces the text of a message that account sent, keeping any image or file. | message actions |
| `delete_message` | Deletes (redacts) a message that account sent. | message actions |
| `wait_for_events` | Waits for sampled room changes in the account and returns the changed rooms. | read |

Every tool needs an `account_id`. The assistant gets it from `list_accounts`;
Koushi never guesses which account you meant. `list_accounts` needs no
approval, so any connected assistant can see each account's id, which contains
its Matrix user ID, and whether it is signed in. Names, rooms, and messages need
your approval.

`list_rooms` answers the "what is unread" question: `unread_messages`,
`unread_notifications`, `unread_mentions`, the thread equivalents, and
`marked_unread` come from the room list, and `last_event` carries the newest
event's sender, time, and preview. Pass `unread_only: true` to get only rooms
with something waiting. `read_room_messages` then reads a room whether or not it
is open, and `search_messages` returns a timestamp for every hit, so an assistant
can date a conversation instead of guessing.

Room names repeat: two Spaces can both hold a room displayed as `all`. Every
room `list_rooms` returns carries `parent_space_ids`, the Spaces it belongs to,
and `list_rooms` takes `space_id` to narrow the list to one of them. To pick a
Space's room by name instead, call `list_spaces` to get the Space's `space_id`,
then `list_space_rooms` for what that Space contains; `name` there is the same
label the room list shows, and `is_space` tells a sub-Space from a room. Pass
`max_depth` up to 3 to look inside sub-Spaces. Neither call opens anything or
moves the account, Space or room you are looking at.

The two routes read the relation from its two sides, so they can disagree for a
few seconds after a room is added to a Space: `list_space_rooms` shows it under
the Space, while `list_rooms` with that `space_id` only matches once the room's
own side has synced too. Each reply carries at most 500 entries and a
`truncated` flag when there were more.

`suggested` in `list_space_rooms` is the Space's own suggested flag, and is
`null` for a Space whose child list Koushi has not loaded, which means unknown
rather than not suggested. `is_space` is true only when Koushi knows the child
is a Space. `alias` in `list_spaces` is always `null` in this version: Koushi
keeps no canonical alias for a Space and never turns an alias into a name.

## Before you start

- Koushi is running and signed in. If Koushi is closed, tools answer
  `koushi_unavailable` and recover when you reopen it.
- **App Settings → AI assistants → Let AI assistants connect** is on. It is on
  by default; turning it off disconnects every assistant at once.
- The `koushi-mcp` launcher ships with Koushi. The settings page shows its
  path inside the registration text, so you never need to find it yourself.
  - On macOS, run Koushi from the Applications folder. A copy opened from the
    disk image or a temporary location cannot be used, and the page says so.
  - The Linux AppImage copies the launcher to
    `~/.local/share/koushi-desktop/mcp/bin/koushi-mcp`, because the AppImage's
    own path changes every time it runs.
  - A build from source without the launcher shows "does not include the
    koushi-mcp launcher". Build it in a checkout of this repository with
    `cargo build --release -p koushi-mcp`; the binary is
    `target/release/koushi-mcp`.
- The assistant runs as the same operating-system user as Koushi. The bridge
  socket and its token are readable only by that user.

## Step 1: register the assistant

Open **App Settings → AI assistants** and pick your assistant under **Connect
an assistant**.

| Assistant | How to register |
| --- | --- |
| Claude Code | Select **Register**, check the command, and select **Run**. Koushi runs `claude mcp add --scope user koushi -- <launcher> --client-name claude-code`. |
| Codex | **Register** runs `codex mcp add koushi -- <launcher> --client-name codex`. |
| pi (1.0 or later) | **Register** runs `pi mcp add koushi -- <launcher> --client-name pi`. |
| Claude Desktop (macOS, Windows) | Select **Create Claude Desktop extension**. Koushi saves `Koushi.mcpb` in your Downloads folder and opens it; finish in Claude Desktop's install review. If nothing opens, install it from Claude Desktop's **Settings → Extensions**, or drag the file into the Claude window. |
| DeepSeek Harness | Copy the YAML entry (a `@deepseek-ai/dsh-mcp-client` plugin with `transport: stdio`) into `~/.dsh/profiles/<profile>/cordis.patch.yml`. Install the client plugin in that profile first. |
| Other | Copy the `mcpServers` JSON entry into the client's MCP configuration. |

**Register** runs the assistant's own registration command, so the assistant
saves the registration in its own settings; Koushi writes no other tool's
files. Every tab also offers **Copy**, so you can run the command in a terminal
yourself. If Koushi cannot find the command (the assistant is not installed, or
it is installed somewhere your login shell does not put on `PATH`), copy it
and run it in a terminal.

The Claude Desktop extension contains its own copy of the launcher. After you
update Koushi, create the extension again; the settings page tells you when a
launcher from an older Koushi tries to connect. Registrations made with
**Register** point at the launcher inside Koushi, so they keep working after an
update.

`--client-name` is the name Koushi shows when the assistant asks for access.
Keep it the same, or Koushi treats the assistant as a new one. Every command also
accepts an explicit endpoint file with `--endpoint /path/to/endpoint.json`; the
default location is discovered automatically.

Then ask the assistant something, for example "List my Koushi accounts and
rooms." `claude mcp list`, `codex mcp list`, or `pi mcp list` show that the
registration exists; only a tool call shows that Koushi is reachable.

## Register another MCP client

Any client that can start a stdio server works. The **Other** text is the
launcher's absolute path plus a client name:

```json
{
  "mcpServers": {
    "koushi": {
      "command": "/Applications/Koushi.app/Contents/MacOS/koushi-mcp",
      "args": ["--client-name", "my-client"]
    }
  }
}
```

Client names may use letters, digits, `.`, `_`, and `-`, up to 64 characters.
Clients launched from the Dock often do not inherit your shell `PATH`, so keep
the full path. If the client runs under a different home directory, pass
`--endpoint` explicitly.

## Clients that can only reach a URL

Some assistants accept nothing but an `https://` MCP URL: hosted connectors such
as ChatGPT's, and chat surfaces that never run a process on your machine. They
cannot start the launcher and cannot open Koushi's socket. Bridge the gap with
a tunnel instead of exposing the socket:

```text
remote assistant -> OpenAI-hosted tunnel endpoint -> tunnel-client (your Mac)
                 -> koushi-mcp --client-name <name> -> Koushi
```

1. Create a tunnel in [Platform tunnel settings](https://platform.openai.com/settings/organization/tunnels)
   and note the `tunnel_id`. Associate it with the ChatGPT workspace and the
   Platform organization the assistant uses; a tunnel tied to only one of them
   does not appear in the connector.
2. Install `tunnel-client` from that page or from
   [openai/tunnel-client releases](https://github.com/openai/tunnel-client/releases/latest),
   with a runtime API key that has Tunnels **Read + Use**.
3. Point a profile at the launcher and keep it running while the assistant
   discovers and calls the tools:

   ```bash
   tunnel-client init --sample sample_mcp_stdio_local --profile koushi \
     --tunnel-id tunnel_0123456789abcdef0123456789abcdef \
     --mcp-command "/Applications/Koushi.app/Contents/MacOS/koushi-mcp --client-name my-client"
   tunnel-client doctor --profile koushi --explain
   tunnel-client run --profile koushi
   ```

4. Register the assistant against the tunnel. In ChatGPT that is
   **Plugins → Add custom MCP server → Connection: Tunnel**. A client that
   only takes a URL and a header needs the endpoint the tunnel exposes; use
   header authentication, because connectors that only support OAuth servers
   cannot reach Koushi.
5. Ask the assistant something. Koushi asks you to approve the client name you
   passed to `--client-name`, as for any other assistant.

The tunnel opens no inbound port, but everything it exposes stays reachable
while `tunnel-client run` is alive: stop it when you are done. Each request has
a 120-second deadline and a 10 MiB payload limit, and the assistant's vendor can
call the tools for as long as the connector is authorized. Not every hosted
connector accepts a tunnel endpoint; one that only takes a public `https://`
URL cannot reach Koushi, and no local workaround makes it reachable.

## Step 2: approve it in Koushi

The first time an assistant needs something, Koushi shows a dialog and the
assistant's call waits for your answer (up to 40 seconds):

- **Per account.** The first call that touches an account asks about that
  account only. Other accounts stay hidden until the assistant uses them and you
  approve them too.
- **Per permission.** Reading, sending, attachments, changing messages, and
  writing drafts are asked separately, when first needed. An assistant you
  allowed to read asks again the first time it sends. The attachments permission
  covers both downloading attachments and sending files from your computer, so an
  assistant allowed to send text asks again the first time it sends a file.
  **Message actions** covers reacting to, editing, and deleting messages the
  account already sent; it is separate from sending, because rewriting an
  existing message is not the same as writing a new one. **Drafts** lets the
  assistant put text into a composer without sending it. It is weaker than
  sending and asked for separately, so you can let an assistant draft while you
  keep every send to yourself. The same **Drafts** permission lets it read that
  composer back, which is how it learns whether you kept, edited, or cleared the
  draft it staged. The answer carries the composer's text but never who typed it.
- **Allow** keeps that permission for that account. After you allow sending,
  later messages are sent without asking again.
- **Deny** refuses that permission. Koushi remembers the denial until you turn
  the permission on in settings, remove the assistant, turn the bridge off, or
  restart Koushi, so a retrying assistant cannot ask again and again.
- Closing the dialog without answering leaves the request open for five
  minutes. **App Settings → AI assistants → Waiting for your answer** lists
  open requests so you can still answer them. If the assistant gave up
  waiting, it gets `consent_required`; once you allow, its next try works.

For a send or a draft, the dialog shows the text the assistant is waiting to
send or add, as context. If the assistant stopped waiting, that text is not sent
or added; your answer still applies to its later calls.

The name in the dialog is the one the assistant passed with `--client-name`.
Koushi cannot verify it: any program running as you could use the same name.
Allow a request only when you just set up or asked that assistant.

### Change or remove access

**App Settings → AI assistants → Connected assistants** lists every assistant
that has asked, with a **Read**, **Send**, **Attachments**, **Change
messages**, and **Write drafts** switch for each account. A permission you denied shows **Denied**; turning its switch on allows
it. **Remove access** deletes everything for that assistant. Changes apply on
the assistant's next call.

### Where permissions are stored

Koushi keeps them in `connections.json` in its data directory:

- macOS: `~/Library/Application Support/koushi-desktop/mcp/connections.json`
- Windows: `%LOCALAPPDATA%\koushi-desktop\mcp\connections.json`
- Linux: `~/.local/share/koushi-desktop/mcp/connections.json`

You normally never edit it. The file is re-read on every tool call, so a hand
edit applies immediately:

```json
{
  "schema": 3,
  "connections": [
    {
      "client_name": "claude-code",
      "accounts": [
        { "account_id": "account:@you:example.org", "read": true, "send": false,
          "attachments": false, "message_actions": false, "draft": false }
      ]
    }
  ]
}
```

Files written by earlier versions (`accounts` as a list of ids with
`allow_read`, `allow_send`, and `allow_attachments`, or per-account rows without
`message_actions`) still work, grant no message actions, and are upgraded the
next time Koushi saves a change. A row without `draft` grants no drafts. If Koushi cannot read the file, no assistant
has access and the settings page says so; Koushi does not overwrite a file it
cannot read, so fix or remove it.

## Dispatcher access (for a dispatch program)

A program that starts and stops agents for you (a *dispatcher*) can be given a
small, separate door into Koushi. It is **off until you turn it on** in
App Settings → AI assistants → **Dispatcher access**. Through that door the
dispatcher can only create and revoke profiles for the agent accounts you put in
its pool, with the permissions of the template you chose; it can never widen
them, never read messages by itself, and never use an account outside the pool.

- **Turn it on** by choosing the agent accounts it may use, the rooms each may
  work in, what the `worker` and `advisor` templates may do, and who may wake
  them. Koushi then shows the **delegate secret once**. Copy it into the
  dispatcher's configuration; Koushi will not show it again (it stays only in a
  private file next to the socket). **Rotate secret** replaces it at once and
  disconnects the dispatcher; **Remove secret** deletes it.
- **Turn it off** to unbind the socket. This does **not** revoke the profiles
  the dispatcher already created; **Revoke all dispatcher profiles** does that,
  and holds each slot until you press **Release slot**.
- **Apply template to dispatcher profiles** shows what would change for every
  dispatcher profile, and applies it only after you confirm. Profiles you made
  yourself are never touched. Profiles the dispatcher created carry a
  **Dispatcher** badge in the agent profile list.
- **Recent dispatcher activity** lists the newest requests with who made them,
  the outcome and the reason. The log is append-only, lives next to the socket,
  and holds no message text and no secrets.
- **Per-account sender lists.** An agent account can have its own list of senders
  that may wake it. It *shadows* the device-wide list: the device-wide "Added"
  senders do not apply to that account, and the device-wide "Removed" list still
  wins. On an account a dispatcher profile uses, the dispatcher can change the
  list too; the last writer wins.

**Linux:** until the command-line owner command (#2109) exists, a headless Linux
owner cannot provision dispatcher access. Set it up from the Koushi window. The
feature needs Unix sockets, so it is not available on Windows.

## Step 3: use it

Ask in normal language, for example:

- "List my Koushi accounts and rooms."
- "Search my messages for the invoice from last month."
- "Summarise what was said in the Design room today."
- "Reply to that message saying I will send the file tomorrow."
- "Download the attachment on that message."
- "Send report.pdf from my Documents folder to the Design room."

Sending is a normal message from your account. Koushi does not mark it as
written by an assistant. Sending and replying work even when the target room
is not open in Koushi. They do not switch your selected room or change a message
you are drafting.

## New-message notification

Koushi cannot wake an idle assistant, so the assistant polls `wait_for_events`.
While Koushi is running, an internal poller samples each joined room about every
two seconds and records one entry for every room whose latest message changed
since the previous sample. `wait_for_events` returns immediately when something
is waiting, otherwise it blocks up to `timeout_s` (default 25, maximum 50
seconds).

This is a change feed, not a message log:

- Several messages posted between two samples become one entry, for the newest
  of them. Invites are not reported.
- The first sample after Koushi or the bridge starts only sets a baseline.
- Koushi keeps at most 500 entries in memory, across all accounts. Reading a
  room does not remove its entry; the unread counts in an entry are
  informational.
- An empty result means no change was sampled, not that nobody posted.
- Every result carries `"coverage": "sampled_room_changes"` in its structured
  content, so a client does not have to infer this.

The cursor is opaque and valid only for the account it came from and for the
current Koushi run. Koushi rejects a cursor it cannot continue from with the
error `resync_required` and one of these reasons, instead of quietly starting
over:

| Reason | Meaning |
| --- | --- |
| `malformed_cursor` | The cursor was not issued by `wait_for_events` (including the `seq:` cursors of earlier versions). |
| `previous_run` | The cursor is from before Koushi restarted or the bridge was turned off and on. |
| `wrong_account` | The cursor was issued for another account. |
| `future_cursor` | The cursor is ahead of the newest entry. |
| `expired_cursor` | Entries after the cursor were dropped from the 500-entry window. |

To recover, an assistant:

1. Calls `wait_for_events` without a cursor. This starts at the newest position
   and does not return earlier changes.
2. Calls `read_room_messages` for the rooms it cares about to see what it may
   have missed, following `next` for older pages as far as the room's history
   allows.
3. Skips messages it already handled, keyed by account, room, and event id.

A message posted between steps 1 and 2 can appear both in the history and as a
later change; de-duplicating by event id handles it. `list_rooms` with
`unread_only` is not a catch-up: a room you already read in Koushi drops out of
it.

## What assistant calls never change

Tool calls run inside Koushi's own runtime, but they are not GUI actions:

- `search_messages` does not open the search pane, replace its query or
  results, or cancel a search you are typing. Each call runs its own search
  with the room filter you passed and returns only to that caller.
- `get_attachment` reads the message from the account, not from an open
  timeline, so it works for rooms you have never opened. Files land in Koushi's
  media cache.
- `send_message` sends without touching a draft or the composer. The message
  appears in an open room through normal sync; the assistant's request and its
  errors stay with the assistant.
- `get_message`, the reaction, edit, and delete calls, and `send_thread_reply`
  read and act on the account, not on an open timeline. They work for a room or
  thread nobody opened and never change an open room's scroll position,
  selection, read markers, or unread counts. `get_message` never marks a
  message read. A thread reply appears through normal sync, like a sent
  message. When the thread you reply to belongs to the room Koushi is showing,
  and that account is the one on screen, the reply also opens that thread in the
  right panel, so you can see what was sent; it opens on the thread's root even
  if that root was never loaded, and it never switches the account, the Space,
  or the room. Otherwise the reply is sent and the window is left as it was, and
  the result's `thread_pane` says why (`not_opened_other_room`,
  `not_opened_background_account`, or `not_opened_session_changed`) instead of
  `opened`. If your own panel choice (pinned messages, the thread list) is
  showing something else while that thread is open, Koushi does not override
  it.
- `draft_message` is the only other call that changes the GUI, and only the
  target composer's draft. It does not switch account or room, open a thread, move
  focus or scroll, or mark anything read. If that composer is open and empty,
  the draft appears there at once; otherwise it is waiting the next time you
  open it. A draft written by an assistant shows **Drafted by** and the
  assistant's name above the composer. Editing keeps the label; sending,
  clearing the text, or hiding the label removes it. The assistant never
  replaces text you wrote: a composer that already holds a draft, or that you
  are typing or sending in, answers `conflict`. The one exception is its own
  draft: with `replace`, the assistant overwrites text an assistant staged that
  you have not touched since, and an open composer shows the new text at once.
  Once you edit that text, or hide its **Drafted by** label, it answers
  `conflict` again, so text you wrote is never replaced. If you start typing at
  the very moment a draft arrives, your text stays and the draft is dropped.
- `get_draft` only reads. It reports the composer's current text and whether the
  assistant's draft is untouched, edited by hand, or gone; it stages, sends,
  clears, and focuses nothing, and it marks nothing read. The reply says what the
  composer holds, never who typed it. If you cleared a draft, or sent it, it
  reads back as empty either way: Koushi keeps no record of which of the two
  happened to the draft an assistant wrote. Hiding a draft's **Drafted by** label
  drops that provenance, so the text stays and reads back as edited by hand.

## Checking a connection

`initialize` and `tools/list` are answered by the launcher itself: they succeed
whether or not Koushi is running, so they do not show that the app is reachable.
Only a tool call crosses the socket. Confirm a connection with the read-only
`list_accounts` before reporting success or failure.

- If the execution environment already exposes Koushi's tools, use them rather
  than starting a second launcher.
- `koushi-mcp --client-name <name>` started by hand prints nothing until a
  request arrives on stdin. Silence is the waiting state, not a crash.

## Sandboxes and approvals

Two failures look similar and mean different things:

| Symptom | Likely cause | Next step |
| --- | --- | --- |
| `koushi_unavailable` | Koushi is closed, its socket is gone, or the endpoint file is unreadable. | Open Koushi and retry. On macOS the socket is `~/Library/Application Support/koushi-desktop/mcp/mcp.sock`. |
| `Operation not permitted` | The assistant's execution environment refused the local connection; Koushi was never asked. | Use the environment's own escalated execution for this call. |

- Request escalation through the mechanism the environment documents, for
  example `require_escalated` where it is supported. Name the exact operation and
  keep the scope to the socket access that call needs.
- Do not route the same call through another assistant or process to get around a
  refusal, and do not disable a sandbox or approval prompt wholesale to make the
  tools reachable.
- Koushi's grant, the environment's permission, and the user's request are three
  separate decisions. A working connection does not authorize sending, editing,
  or changing settings, and one successful test call is not ongoing access.

## Launch an agent session in Claude Code (channel)

An agent profile (**App Settings → AI assistants → Agent profiles**) lets a
Claude Code session be woken by Koushi: a message that mentions the agent
account, or arrives in its direct message, shows up in the session as a
`<channel source="koushi" ...>` event whose content is the message text, with
`room_id`, `event_id`, `thread_root`, `sender` and `kind` alongside. The agent
answers with the `send_message` or `send_thread_reply` tools, which need a fresh
`client_request_id` for each reply. This is a Claude Code research preview and
needs a claude.ai or Anthropic Console login; it is not available on Bedrock,
Vertex or Foundry.

1. Create the profile in Koushi and keep its secret file. The settings page
   shows the profile id and the secret file's path.
2. Get the plugin folder `crates/koushi-mcp/claude-plugin` from the Koushi
   source for your release. It holds no profile, so it is safe to leave loaded.
3. Start Claude Code **in one command**, so the profile belongs to this session
   only (do not `export` the variables, and do not put them in a config file):

   ```bash
   KOUSHI_MCP_LAUNCHER=/Applications/Koushi.app/Contents/MacOS/koushi-mcp \
   KOUSHI_PROFILE=<profile id> \
   KOUSHI_PROFILE_SECRET_FILE=<secret file path> \
   claude --plugin-dir <plugin folder> \
     --dangerously-load-development-channels plugin:koushi@inline
   ```

   `KOUSHI_MCP_LAUNCHER` is the launcher path the settings page shows; without
   it the plugin runs `koushi-mcp` from `PATH`. The same options exist as
   `--profile <id> --profile-secret-file <path> --claude-channel` for a launcher
   started by hand.

Which messages wake the agent is yours to set per room: under **Agent profiles**,
each profile lists the rooms its account has joined with a selector.
**Mentions and direct messages** (the default) wakes it for a message that
mentions it and for any message in a direct chat; **Every message** wakes it for
every message in that room; **Never** wakes it for nothing in that room. Only
senders on the allow-list can wake it, whatever you choose, and an invitation
always shows as information. The setting belongs to the agent account, so two
profiles of one account share it. A change applies to the next message; wake
rows already recorded are not changed. A woken message from a room set to **Every
message** arrives with `kind` `room_all`.

What to expect:

- **Opt-in is per session.** Koushi is not on Claude Code's approved channel
  list, so the development flag is required, and it works only in interactive
  sessions; it is ignored with `-p` and the Agent SDK. Organisations can allow
  the plugin through `allowedChannelPlugins` with `channelsEnabled` on. Claude
  Code does not tell a server whether it was loaded as a channel, so Koushi
  cannot check: the launcher subscribes only when it was started with a profile
  and `--claude-channel` (the plugin passes it). A session that has the profile
  variables but was started without the channel flag would take the
  subscription and Claude Code would drop its events silently, so set them only
  in the command that starts the session you mean.
- **One session per profile.** A second session using the same profile is told
  `profile_busy` in the session; it receives no events but keeps all request
  tools. End the other session or use another profile.
- **At-most-once delivery.** Claude Code gives no delivery receipt. Koushi marks
  an event delivered when the notification has been written to Claude Code, not
  when the agent has seen it, and Claude Code drops events silently if the
  session did not opt in or has closed. A dropped event is not sent again. After
  a restart or a quiet period the agent can call `wait_for_mentions` to see what
  is still retained.
- **Busy agent.** Events that arrive during a turn are queued and handed to the
  agent together on its next turn.
- **Text.** The launcher reads the message text with the profile's own read
  permission. If it cannot (an invite, an undecryptable message, a slow room) the
  event says so and points at `get_message`. Text is cut at 16 KiB.
- **Wake budget and endings.** When the profile's wake budget holds events, and
  when the subscription ends (revoked profile, locked account, lost position),
  the session gets a note with `kind` set to `wake_budget` or
  `subscription_ended`. Lost position and stalls resubscribe automatically.
- Permission prompts are not relayed: an unattended session needs a permission
  policy that lets it use the Koushi tools without asking.

## Launch an agent session in Pi (extension)

Pi can be woken the same way. The Pi extension in
`crates/koushi-mcp/pi-extension` (a Pi package) subscribes with an agent profile
and puts each wake event into the session as a user message, so the agent
answers it like anything you typed. It also gives Pi its own tools
(`koushi_list_rooms`, `koushi_read_room_messages`, `koushi_get_message`,
`koushi_wait_for_mentions`, `koushi_send_message`, `koushi_send_thread_reply`,
`koushi_list_accounts`), so no MCP registration is needed for this session.

1. Create the profile in Koushi (**App Settings → AI assistants → Agent
   profiles**) and note its id and secret file path.
2. Install the extension from the Koushi source for your release, once:
   `pi install <path to crates/koushi-mcp/pi-extension>` (run `npm ci` in that
   folder first). To try it for one run, use `pi -e <that folder>` instead.
3. Start Pi **with the profile on the command line**:

   ```bash
   pi --koushi-profile <profile id> \
      --koushi-profile-secret-file <secret file path>
   ```

What to expect:

- **Opt-in is per session.** The extension loads into every Pi session once
  installed, but it connects and registers its tools only when
  `--koushi-profile` is given. The secret file path can also come from
  `KOUSHI_PROFILE_SECRET_FILE`; an environment variable alone never opts in, and
  a command-line flag is not inherited by a Pi the agent starts itself.
- **One session per profile.** A second session with the same profile gets a
  `profile_busy` note, receives no events, and keeps all the Koushi tools.
- **Delivery is confirmed by Pi.** Koushi marks an event delivered only when Pi
  reports the message in its session history. A message Pi never took (no model
  or login, an abort, a session that closed with the message still queued) is
  sent again. After a restart a message already in the session history is not
  injected twice.
- **Busy agent.** An event that arrives during a turn waits and is handled when
  the turn ends; it does not interrupt the agent.
- **Text.** The extension reads the message text with the profile's read
  permission, in the same envelope for every event
  (`<koushi_wake cursor=... room_id=... event_id=... sender=...>`); text is cut at
  16 K characters, and an invite or an unreadable message says so.
- **Notes.** `profile_busy`, a held wake budget and the end of a subscription
  appear as notes that do not start a turn. Lost position, stalls and a Koushi
  restart resubscribe by themselves.
- **Unattended runs.** Use Pi's interactive or RPC mode: `pi -p` handles one
  prompt and exits. Tool calls that send messages need a Pi permission setup
  that allows them without asking.

## Run an agent in a container (one socket per profile)

For an agent that runs in a container while Koushi runs on the host, give the
profile its own socket instead of the connection secret. The host binds one
Unix socket per profile; mount that one file into the container and nothing
else. The container then holds no token, no secret and no other profile's
socket, and a connection on the file is that profile: it reaches only the
profile's bound account, with the profile's permissions and allowed rooms.

In the container, start the plugin with the socket path:

```
koushi-mcp --profile-socket /run/koushi/agent.sock
```

What the mounted socket allows is exactly what the profile allows. Anyone who
can open the file on the host can use it, so set its mode: `0600` (owner only,
the default) or `0660` with a group you name. Revoking the profile removes the
socket and closes open connections.

### Does a bind-mounted socket work?

Checked on the maintainer's machine on 2026-11-29. Only the first row was
checked; the other two are expectations, not results.

| Runtime | Result | Limits |
| --- | --- | --- |
| Docker Desktop on macOS 29.4.3 | **Works**, checked: a `0600` socket created by a host process was reached from a root container through a bind mount. | Mount the socket **file**, not its directory: connecting through a mounted directory failed with `Operation not supported`. A file mount kept working after the host removed and re-created the socket (a Koushi restart). |
| Docker Engine on Linux | **Not checked.** Expected to work: the container connects to the host socket by path. | The file mode must allow the container's uid (after any user-namespace mapping): `0600` works for the same uid only, otherwise use `0660` and a group the container user belongs to. A file mount follows the original inode, so after a Koushi restart re-create the container, or mount a directory that holds only that socket. |
| gVisor (`runsc`) on Linux | **Not checked.** | gVisor can refuse host Unix sockets unless the sandbox is started with host-UDS support (`--host-uds`); verify before relying on it. Same mode and mapping limits as Docker Engine. |

## Limitations

- `read_room_messages` decrypts each page before returning it. A message this
  device cannot decrypt keeps its event ID, sender, and time, with
  `content_available: false` and `body: null`, just like `get_message`.
  `content_available` is true exactly when a body is returned; redacted messages
  and other messages without readable text also report false. Unreadable messages
  keep their place in the page; ordering and the `next` pagination token are
  unchanged. Only message-like events are returned; membership and other state
  events are skipped.
- Search results cover what the local index has crawled; a very recent message
  may not be searchable yet. `read_room_messages` reads the room directly and
  does not depend on the crawl.
- Replies are supported with `reply_to_event_id`; starting a new thread is not.
- The assistant can only react to, edit, or delete messages that the same
  account sent. Moderating another person's message is not supported.
  `send_thread_reply` may answer any message of anyone's thread: pass the
  thread's root or any message already in it as `thread_root_event_id`. To
  quote and mention the author of one message of that thread, pass it as
  `reply_to_event_id` too. A `reply_to_event_id` from another thread, from the
  main timeline, or from no known event is refused and nothing is sent.
- Thread replies and edits are plain text: attachments are not supported in
  either, and editing an image or file changes its caption only.
- `get_message` and the reaction calls read at most one bounded page of a
  message's reactions and edits (256 relations). A message with a larger
  history reports `relations_truncated`, and a reaction change then fails
  rather than risking a duplicate.
- `send_message` sends files from absolute local paths that Koushi can read: at
  most 10 files, 50 MB each and 100 MB per call. Each file becomes its own
  message, and `body` captions the first one. A file cannot be sent as a reply,
  and files are sent as they are, without resizing. Koushi checks and reads every
  file before sending the first; if a later file fails to send, the error says
  how many were already sent.
- `get_attachment` returns one file per call, always the first attachment of the
  message. Koushi chooses the destination inside its media cache; the assistant
  cannot write elsewhere.
- Permissions are per account, not per room.
- On Windows, the bundled `koushi-mcp.exe` is unsigned, like the installer.

## Troubleshooting

| Message | Meaning | Fix |
| --- | --- | --- |
| "… was not found on this computer" after **Register** | Koushi could not find the assistant's command on your login shell's `PATH` or in the usual install folders. | Install the assistant, or select **Copy** and run the command in a terminal. |
| "… uses a launcher from an older Koushi" | A Claude Desktop extension (or another copy of the launcher) made with an earlier Koushi tried to connect. Registrations made with **Register** point at the launcher inside Koushi and update with it. | Create the Claude Desktop extension again. For another assistant, remove its old `koushi` entry (for example `claude mcp remove koushi -s user`) and register again. |
| `koushi_unavailable` | Koushi is not running, **Let AI assistants connect** is off, or the bridge stopped while the call waited. | Open Koushi, check **App Settings → AI assistants**, and retry. |
| `Operation not permitted` | The execution environment blocked the local socket connection before Koushi saw it. | Ask the environment for its escalated execution on that call; do not disable its sandbox. |
| `consent_required` | Nobody answered the approval in Koushi in time. | Answer the dialog in Koushi, then retry. |
| `not_permitted` | You denied this permission, or removed the assistant while it waited. | Turn the permission on in **App Settings → AI assistants**, then retry. |
| `account_unavailable` | The account is not signed in yet: signed out, locked, or still restoring. | Sign in, unlock Koushi, or wait for restore to finish, then retry. |
| `room_not_found` | The room is unknown to that account or you have left it. | List rooms again and use a room id the account is joined to. |
| `event_not_found` | The event id is unknown to the room. | Re-run `search_messages` for a current event id. |
| `not_permitted` with reason `send_not_admitted` | Koushi is showing "Sending is unavailable until Secure Backup is ready." Every tool that writes to a room is refused until it is. | Wait until Secure Backup is ready (or the homeserver is reachable), then retry. |
| `not_permitted` with reason `not_author` | The target message was sent by another account. | Only your own messages can be edited or deleted. |
| `unsupported` with reason `not_a_message` | The event id names a state event or another non-message event. | Use a message event id from `read_room_messages` or `search_messages`. |
| `unsupported` with reason `redacted` | The target message was already deleted. | Nothing to change; `delete_message` on it already succeeds with `already_redacted`. |
| `unsupported` with reason `not_thread_root` | The target of `draft_message` is itself a thread reply. | Name the thread's root event instead. |
| `unsupported` with reason `not_in_thread` | The `reply_to_event_id` of `send_thread_reply` is not in the thread being answered, so nothing was sent. The message names the thread that event does belong to, or says it is in none. | Retry with `thread_root_event_id` set to that thread, or use `send_message` for a main-timeline message. |
| `conflict` | `draft_message` found a draft already in that composer, or you were typing or sending in it. Nothing changed. | Send or clear the existing draft, then ask the assistant again. `get_draft` says whether the draft is still the assistant's own (`assistant`, which `replace` can overwrite) or yours (`user_edited`). |
| `busy` with reason `drafts_loading` | Koushi has not finished loading the account's drafts. | Retry in a moment. |
| `internal` with reason `relations_unavailable` | Koushi could not read the message's reactions (a truncated page or a failed request). | Retry the call; nothing was sent. |
| `busy` | This account already runs the maximum number of concurrent searches from assistants, or too many approvals are waiting. | Answer or close waiting approvals, wait for earlier calls, and retry. |
| `internal: Koushi could not save the approval` | `connections.json` could not be written or read. | See the message in **App Settings → AI assistants**; fix or remove the file. |
| `unsupported` | The assistant asked for a tool this build does not implement. | Update Koushi. |

If the launcher exits with "client name must be 1-64 characters", choose a
`--client-name` made of letters, digits, `.`, `_`, and `-`.
If the launcher reports it cannot locate the endpoint file, pass
`--endpoint` explicitly. If Koushi refuses to read its own endpoint file,
check that the file is readable only by you (`chmod 600`).


## Recent topics across rooms

Ask the assistant to call `read_recent_activity` with an explicit `account_id`.
It reads the same bounded observed **Activity → Recent** feed while Activity is
closed, including already-read messages. It does not open a room, mark messages
read, clear unread counts or send receipts. Muted/low-priority exclusions and
Activity notification filters apply. This is up to 200 observed rows, not a
complete Matrix archive; no history resolver starts for the assistant. Unknown
read state and unavailable previews are explicit.

Optional `room_ids`, inclusive `from_timestamp_ms`, exclusive `to_timestamp_ms`,
and `limit` (1–100, default 50) restrict the result. Continue with the returned
opaque cursor and identical filters/limit. Pages are immutable, at most 256 KiB,
so a large preview can yield fewer than the requested rows. Preview and label
truncation are reported. Snapshots expire after 120 seconds, restart, access or
session changes, or bounded-cache eviction. `resync_required` means start a new
read without a cursor; it cannot restore evicted history. Use
`read_room_messages` for available context and deduplicate account/room/event IDs.
An empty or exhausted feed does not establish that no messages occurred.

Connected assistants' permission tables label accounts by their complete Matrix
IDs, including homeservers, so matching display names remain distinguishable.

For terminal or script access without an MCP client, see [Command-line access](command-line.md).
