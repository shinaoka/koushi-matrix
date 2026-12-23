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

Without `--data-dir` the client keeps its accounts in `koushi-gpui` in the
system's folder for application data. It is a separate application: it never
opens the Tauri client's data, and signs in anew.

There are two builds, and they do not share accounts:

- **The client**: any homeserver, with a password or through the browser
  (OAuth and single sign-on). Credentials are in the system's keychain, under
  `koushi-gpui`.
- **The one for checks** (`--features local-qa`, part of `driver` and of the
  tests): only homeservers on this computer, and credentials in plain files.

## Try it

```bash
cd spikes/gpui-client
node scripts/sandbox.mjs serve            # leave running
node scripts/sandbox.mjs viewer me        # in another shell
cargo run -p koushi-gpui-client --features local-qa -- --data-dir ../../artifacts/gpui-sandbox/profiles/me --login ../../artifacts/gpui-sandbox/me.json
node scripts/sandbox.mjs say main "Hello"
```

## Linux browser sign-in

For a normal build using the default data folder, register the callback for
your desktop user from this directory. This needs a session bus,
desktop-file-utils and xdg-utils. Use a stable binary path without spaces.

```bash
cargo build --locked -p koushi-gpui-client
scripts/install-linux-callback.sh ../../target/debug/koushi-gpui-client
../../target/debug/koushi-gpui-client
```

Leave the client open while signing in. The hidden desktop entry sends the
return address to the running client over D-Bus. Desktops that use the Exec
fallback briefly include the address in the forwarding process arguments.
Register again if you move the executable. Custom data folders and local QA
builds do not claim the session bus name.

To check forwarding with a synthetic address (requires PyGObject and dbus-run-session):

```bash
python3 scripts/test-linux-callback.py ../../target/debug/koushi-gpui-client
```

## Check it

```bash
cargo test --workspace                    # headless, no server
```

```bash
KOUSHI_GPUI_SANDBOX=$PWD/../../artifacts/gpui-sandbox cargo test -p koushi-gpui-bridge --no-fail-fast -- --include-ignored
```

The second one needs `sandbox.mjs serve`; every test makes its own accounts.

To operate the real window, build with `--features driver` and use
`scripts/drive.sh`. Switches for that:

| Variable | Effect |
|---|---|
| `KOUSHI_GPUI_PICK` | Files the next file picker returns, separated by `:` (driver builds). |
| `KOUSHI_GPUI_ELEMENT` | Shows the sign-in screens as if Element Desktop were installed (driver builds). |
| `KOUSHI_GPUI_KEY_QUESTION` | Asks where the recovery key is at once (driver builds). |
| `KOUSHI_GPUI_SAVE` | Folder a new recovery key is saved to without asking (driver builds). |
| `KOUSHI_GPUI_STRETCH=1` | Every text a third longer, to find layouts that only fit one language. |
| `KOUSHI_QA_HISTORY_EXPORT_DIR` | Folder a history export is written to without asking (driver builds). |
| `KOUSHI_GPUI_OPEN_STUB` | File that receives the path of an opened attachment, instead of starting an application (driver builds). |

macOS shows notification banners only for an application bundle:
`scripts/bundle-macos.sh [BINARY] [OUT.app]`, then
`open -n OUT.app --args --data-dir DIR`.

## What works

- Several accounts in tabs, each with its own Core runtime; sign-in,
  encryption setup and recovery, device verification, restore, sign-out.
  Without the recovery key: keys taken from Element Desktop on this computer
  (macOS), an identity reset, and a new key, all from the sign-in screens.
  The recovery key can stay in the system's credential store (on by default);
  user name and password fields tell macOS what they are, for AutoFill.
  Once a week, four times, the client asks whether the key is still at hand.
- Space rail, room list, invitations, activity, saved messages, explore,
  search, spaces with members and settings, room creation and management.
- Timeline: bounded window over long rooms, formatted text, code, maths,
  images, files, reactions, quotes, edits, deletion, pins, threads, retry, a
  jump to a date. PDFs show their first page and open in a viewer (`hayro`).
- Composer: rich text and Markdown, IME-safe Enter, drafts through Core,
  mentions, emoji, stickers, GIFs, captions, scheduled messages.
- Notifications, sounds and the Dock badge, all counted by Core with the same
  rules as the shipping client.
- Pictures of rooms, spaces and the own account; diagnostics report.
- Every text comes from the shipping client's message catalogue (`build.rs`
  reads it), so a language added there appears here.
- The shipping client's shortcuts, from one table in `app/src/shortcuts.rs`.

## Limits

- Audio and video open in another application; the shipping client plays them
  in the timeline.
- PDFs are drawn in the client's own process, on a thread with limits on time,
  size and pixels but none on memory.
- The browser can only return to a bundled application
  (`scripts/bundle-macos.sh`), and the bundle is signed for one machine only.
- Automatic checks never touch the real keychain or another server; both have
  to be tried by a person.
- No calls, voice messages, spell checking, tray, updates, MCP server or
  migration from other clients.
- Join, leave and invite lines are English in every language: Core gives them
  no message id yet.
- Built on macOS and Linux. Windows has not been tried.

## Lessons about GPUI's `list`

- Rows measure themselves; the app needs no heights. Rows outside the overdraw
  count as zero height, so one scroll step longer than the overdraw skips them
  all: keep the overdraw larger than any real step. Give the list a uniform
  height estimate as well, or its scrollbar cannot reach undrawn rows.
- `ListState::bounds_for_item` knows nothing while a bottom-aligned list rests
  at its end. The view records the bounds of painted rows instead.
- Core moves its window by removing and re-inserting rows that stay. Replaying
  those diffs on the list loses the row being read, so the bridge derives the
  splices from row identity.
- A hidden window never paints, so nothing is measured; the view must cope with
  Core moving on without its reports.
