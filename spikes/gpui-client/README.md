# Experimental GPUI client (issue #2566)

A native Koushi window: GPUI Kit draws it, the unchanged Koushi Rust core runs
it. The shipping Tauri/React client is untouched, and this folder is its own
Cargo workspace.

| Path | Role |
|---|---|
| `bridge` | Headless. Owns the async runtime and Core, submits typed commands, and coalesces snapshots. |
| `timeline` | Pure. Turns timeline diffs into list operations, message bodies into safe HTML, and Matrix links into their targets; builds without Core, the Matrix SDK or GPUI. |
| `app` | GPUI views. They render Core state and dispatch commands; no product state of their own. |
| `scripts/sandbox.mjs` | Disposable local Tuwunel seeded with synthetic rooms. |
| `scripts/drive.sh` | Operates and photographs the real window. |

Without `--data-dir` the client keeps its accounts in `koushi-gpui` in the
system's folder for application data. It never opens the Tauri client's data,
and signs in anew. Only the official build does otherwise.

There are three builds:

- **The client**: any homeserver, with a password or through the browser
  (OAuth and single sign-on). Credentials are in the system's keychain, under
  `koushi-gpui`.
- **The one for checks** (`--features local-qa`, part of `driver` and of the
  tests): only homeservers on this computer, and credentials in plain files.
- **The official one** (`--features official`, for releases): replaces the Tauri
  client. It opens that client's folder and keychain entries, both named
  `koushi-desktop`, so nobody signs in again. The two never run at once:
  whichever starts second shows the first and leaves (`predecessor.rs`). On
  Windows that holds within one login session: the native client also refuses to
  start while the Tauri client runs in another session of the same user, but a
  Tauri client started later in another session is not kept out. The window
  message of a second start only shows the running client; nothing else is sent
  or read. An address that the browser returned to is passed on through a named
  pipe, and only from a process of the same user that runs the same program
  file, as the system tells it (`predecessor/windows_pipe.rs`). So it does not
  pass between the Tauri client and the native one, in either direction, nor
  between copies of the native one in different folders: the running client is
  shown, but a sign-in that waits for that address does not get it. A second
  start whose address a native client did not acknowledge says so and ends with
  an error; only the Tauri client, known by its window, is excepted. A client that is closing takes neither: the second start waits up to
  five seconds for it to end and then starts by itself. On Linux and macOS a second start brings
  the address over a connection within this computer that only a reader of the
  data folder can use (`instance.rs`), and on Linux also with the arguments of
  the Tauri client's session-bus call. On Windows neither carries one.
  `scripts/release-macos.sh` packages it, and
  [the runbook](../../docs/releases/desktop-release.md) says how it is released.

## Try it

```bash
cd spikes/gpui-client
node scripts/sandbox.mjs serve            # leave running
node scripts/sandbox.mjs viewer me        # in another shell
cargo run -p koushi-gpui-client --features local-qa -- --data-dir ../../artifacts/gpui-sandbox/profiles/me --login ../../artifacts/gpui-sandbox/me.json
node scripts/sandbox.mjs say main "Hello"
```

## Check it

```bash
cargo test --workspace                    # headless, no server
```

```bash
KOUSHI_GPUI_SANDBOX=$PWD/../../artifacts/gpui-sandbox cargo test -p koushi-gpui-bridge --no-fail-fast -- --include-ignored
```

The second one needs `sandbox.mjs serve`; every test makes its own accounts.

On Linux, `scripts/linux-tauri-interop.mjs` checks the exclusion and the data
takeover against the released Tauri client. It uses the official build and a
test build with `--features official-driver` (the official build plus GPUI
Kit's driver), under Xvfb with a session bus and Secret Service.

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
  Dragging a space in the rail reorders it for every client of the account; a
  space's local name or icon is shown whole on its tile.
- Timeline: bounded window over long rooms, formatted text, code, maths,
  images, files, reactions, quotes, edits, deletion, pins, threads, retry, a
  jump to a date. PDFs show their first page and open in a viewer (`hayro`).
- Audio and video (macOS 14 or later, AVFoundation), up to 64 MiB: audio plays
  in the timeline; a video's Play button or thumbnail opens the in-app viewer
  dialog, where it plays.
- Composer: rich text and Markdown, IME-safe Enter, drafts through Core,
  mentions, emoji, stickers, GIFs, captions, scheduled messages.
- Notifications, sounds and the Dock badge, all counted by Core with the same
  rules as the shipping client. On macOS, the main window warns when the system
  blocks an enabled item. Settings shows which items macOS blocks.
  Linux uses the freedesktop notification service for banners and their
  default click action, and Unity LauncherEntry for badges on compatible
  desktops. For sound, Koushi looks for `canberra-gtk-play`, `pw-play` and
  `paplay` on `PATH`, in that order. If a player is missing or exits with an
  error, the next one can try within the same three-second limit. The latter
  two use the freedesktop sound theme in the XDG data directories.
- AI assistants on this computer through `koushi-mcp`: a dialog for each
  permission, and their settings. In a trial bundle that program is missing.
- Pictures of rooms, spaces and the own account; diagnostics report.
- Every text comes from the shipping client's message catalogue (`build.rs`
  reads it), so a language added there appears here.
- The shipping client's shortcuts, from one table in `app/src/shortcuts.rs`.

## Limits

- On Linux, Windows, and macOS before 14, and for files over 64 MiB, use the
  file's Open button, when available, to open audio or video in another
  application. If the filename extension is not on the Open allowlist (for
  example, `.aiff`), use Save instead. On macOS before 14, Play can still appear
  but cannot play the file; files known to exceed 64 MiB do not show Play.
- PDFs are drawn in the client's own process, on a thread with limits on time,
  size and pixels but none on memory.
- The browser returns to a bundled application on macOS (`scripts/bundle-macos.sh`),
  to the Linux desktop entry, and to the Windows installer
  (`scripts/windows-installer.nsi`). The macOS trial bundle is signed for one
  machine only.
- Automatic checks never touch the real keychain or another server; both have
  to be tried by a person.
- No calls or voice messages. Spell checking is macOS only. Only the official
  build updates itself, on Macs with Apple silicon and on Windows x64.
- Linux desktop integration depends on the notification service and launcher.
- Only tried on a real desktop on macOS. Linux builds are exercised headlessly on CI (exclusion, data takeover, package launch and the headless tests); drawing, fonts, input methods, scaling and the tray on Linux have not been tried on a real computer. Windows builds are built by CI and the installed installer, update-over-Tauri and hand-over checks run on `windows-2025` (`native-client.yml`); its `windows-update` row also runs a client-initiated Windows update from a throwaway-key local feed, verifies the relaunched version keeps the profile and settings, and checks that a wrong signature is refused. Drawing, fonts, input methods, scaling and the tray on Windows have not been tried on a real computer.

## Lessons about GPUI's `list`

- Rows measure themselves; the app needs no heights. Rows outside the overdraw
  count as zero height, so one scroll step longer than the overdraw skips them
  all: keep the overdraw larger than any real step. Give the list a uniform
  height estimate as well, or its scrollbar cannot reach undrawn rows.
- `ListState::bounds_for_item` knows nothing while a bottom-aligned list rests
  at its end. The view records the bounds of painted rows instead.
- Core moves its window by removing and re-inserting rows that stay. Replaying
  those diffs on the list loses the row being read, so `timeline` derives the
  splices from row identity.
- A hidden window never paints, so nothing is measured; the view must cope with
  Core moving on without its reports.
