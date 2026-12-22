# Experimental GPUI client (issue #2566)

A native Koushi window: GPUI Kit draws it, the unchanged Koushi Rust core runs
it. The shipping Tauri/React client is untouched, and this folder is its own
Cargo workspace.

| Path | Role |
|---|---|
| `bridge` | Headless. Owns the async runtime and Core, submits typed commands, coalesces snapshots, and turns timeline diffs into list operations. |
| `app` | GPUI views. They render Core state and dispatch commands; no product state of their own. |
| `scripts/sandbox.mjs` | Disposable local Tuwunel seeded with synthetic rooms. |
| `scripts/drive.sh` | Operates and photographs the real window. |

The client refuses every homeserver that is not on this computer: credentials
are kept in a plain file store that is meant for disposable accounts only.

## Try it

```bash
cd spikes/gpui-client
node scripts/sandbox.mjs serve            # leave running
node scripts/sandbox.mjs viewer me        # in another shell
cargo run -p koushi-gpui-client -- --data-dir ../../artifacts/gpui-sandbox/profiles/me --login ../../artifacts/gpui-sandbox/me.json
node scripts/sandbox.mjs say main "Hello"
```

## Check it

```bash
node scripts/sandbox.mjs viewer e2e       # a new name for every run
KOUSHI_GPUI_LOGIN=$PWD/../../artifacts/gpui-sandbox/e2e.json cargo test -p koushi-gpui-bridge -- --include-ignored
```

## What works

- Sign-in, encryption setup with recovery key, device verification with it,
  session restore, sign-out.
- Room list with sections, unread badges, invitations, search across rooms and
  messages, new room / direct message / join, room details, settings.
- Timeline: bounded window over long rooms, formatted text, code, images with
  viewer, files, reactions, replies with jump to the quoted message, edits,
  deletion, threads, send retry.
- Composer: IME-safe Enter, drafts through Core, replies, edits, mentions,
  typing notices, attachments.
- Keyboard: the shipping client's shortcuts, from one table in
  `app/src/shortcuts.rs` that also fills the menus and the Keyboard list in
  Settings. The few that are not ported are listed there with the reason.
- Avatars, spaces, text zoom, light and dark.

## Limits

- English texts only, not in the message catalogue.
- No calls, voice messages, polls, spell checking, notifications or multiple
  accounts.
- Only tried on macOS. Linux and Windows builds have not been attempted.

## Lessons about GPUI's `list`

- Rows measure themselves; the app needs no heights. Rows outside the overdraw
  count as zero height, so one scroll step longer than the overdraw skips them
  all: keep the overdraw larger than any real step.
- `ListState::bounds_for_item` knows nothing while a bottom-aligned list rests
  at its end. The view records the bounds of painted rows instead.
- Core moves its window by removing and re-inserting rows that stay. Replaying
  those diffs on the list loses the row being read, so the bridge derives the
  splices from row identity.
- A hidden window never paints, so nothing is measured; the view must cope with
  Core moving on without its reports.
