# Local key import from Element (and why Element X cannot be)

Status: implemented for #1871 — the engine and IPC, plus the React surface, copy
and browser tests of the **Migrate to Koushi** surface in Account Settings →
Encryption, mounted again next to **Set up secure backup** on a first sign-in.
The existing Account Settings and first-sign-in surfaces are not the Phase B
migration wizard. Under the owner decision in #1879, the wizard must not start
until all six real-Element macOS observations originally tracked in #2272 and
now listed in [#2664](https://github.com/shinaoka/koushi-matrix/issues/2664)
are complete. The shipped surfaces and their browser tests do not satisfy that
gate; #1879 stays open.

The three P0 implementation checks from #1879 are complete ([verification on
`main`](https://github.com/shinaoka/koushi-matrix/issues/1879#issuecomment-8052503635)):

- [x] Report `QuitFailed` when Element does not quit.
- [x] Delete the plaintext staging file when Core rejects the import.
- [x] Refuse to export keys when the Element account cannot be verified as the current account.

The route order is a product decision, not a capability order, and it changed
after the engine landed: the key-file import is offered first and marked, the
recovery key second, this Element Desktop import third, and verifying from another
device last. Device verification is the route that keeps failing in the field
(#1780, #1279, and the nightly-qa `user_verification` failures #1323/#1534/#1169/
#1462/#1319/#1305), so the panel says it can stall and offers links back to the
first two routes on the same screen.

## Purpose and boundary

Moving from Element or Element X should not require the user to run
"export keys here, import them there" by hand. Koushi runs on the same machine as
the old client, so where the old client's decryption keys are readable on this
machine, Koushi takes them directly — and where they are not, it says so instead
of implying it looked.

The work splits along the same boundary as the rest of the desktop app:

| Layer | Owns |
| --- | --- |
| `crates/koushi-migration` | Platform capability: locating another app's data, driving Element's own export over the Chrome DevTools Protocol, and staging what it found into a private file |
| `koushi-sdk` | SDK knowledge: producing the Element-compatible export envelope and importing it into the crypto store |
| `koushi-core` | Import semantics: `AccountCommand::ImportMigratedRoomKeys` reads the staged file, imports, deletes it, and settles the existing room-key import state machine (`RoomKeyImportRequested` → `RoomKeyImported` / `RoomKeyImportFailed`). The staged file is its own native-artifact kind, so a command Core rejects before the handler runs deletes the file instead of handing it back |
| `apps/desktop/src-tauri/src/commands/migration.rs` | IPC: detection, staging, and the admission for the import command |

The adapter never calls SDK APIs and never decides what "imported" means; it
reports how many entries it staged and forwards the request.

The local sources are asymmetric, and the difference is deliberate:

| Source | Local import |
| --- | --- |
| Element Desktop (Electron) | Yes, through Element's own `exportRoomKeys()` (see below) |
| Element X (iOS) | No. Detected only, reported as unimportable |

Accounts with Element X data migrate by verifying from the old device and sharing
secrets in Koushi, not by parsing that app's files.

## Detection, platforms, and the import flag

Detection is read-only on every platform and reports counts and stable codes, so
the panel can say what is here without importing anything:

| Platform | Installed when | Running when |
| --- | --- | --- |
| macOS | `/Applications/Element.app` exists | `pgrep -f Element.app/Contents/MacOS/Element` matches |
| Windows | `%LOCALAPPDATA%\Programs\element-desktop\Element.exe` exists | `tasklist` lists `Element.exe` |
| Linux | one of `/usr/bin`, `/usr/local/bin`, `/opt/Element`, `/snap/bin` `element-desktop` exists | `pgrep -f element-desktop` matches |

The DevTools-protocol export itself runs on macOS only, so `import_supported` is
false elsewhere and the panel explains that instead of offering the route.

Each client says whether it offers the import (`ElementImport`). The
experimental GPUI client offers it to everyone (owner decision, 2026-12-22) and
also at the sign-in gate, before an identity reset, where it only looks for the
application and opens no other app's data. In the Tauri client the import stays
behind `KOUSHI_ENABLE_ELEMENT_DESKTOP_IMPORT=1`: the flag is read at detection
time and again before staging, so the route is hidden when it is off and a stale
renderer's request fails closed with
`migration_element_desktop_import_disabled`. Both flags travel as DTO fields; no
key material, path, or port leaves the adapter.

## Element X (macOS): detected, never imported

Element X is an iOS app, so on macOS its data sits in a group container:

```
~/Library/Group Containers/group.io.element/Library/Application Support/io.element.elementx/Sessions/<session-id>/matrix-sdk-crypto.sqlite3
```

Detection counts session directories holding a store and reports
`element_x: {sessions}`; `unsupported_reason` is not part of that object but a
field of the enclosing `MigrationSources`. The `Sessions` container is shared by every
Element X account on the machine, so the count is machine-wide, not a count of
this account's sessions; zero means no Element X data is visible on this machine,
whatever account put it there.

The store cannot be imported, and that is a property of the format rather than a
missing feature:

- `matrix-sdk-sqlite` encrypts every value it writes when a store passphrase is
  set. The stored bytes are MessagePack `{version, ciphertext, nonce}` — the
  measured leading bytes `83 A7 76 65 72 73 69 6f 6e` are `fixmap(3)` plus the key
  `"version"`, not a plaintext pickle map.
- Element X generates that passphrase at sign-in
  (`AuthenticationService.passphrase = encryptionKeyProvider.generateKey()`) and
  keeps it in its own keychain. Row keys (`session_id`, `room_id`) are keyed
  hashes too, so no column carries anything readable without it.

Reading the passphrase out of another app's keychain is out of scope: it needs its
own security decision, so the store is reported as present and unimportable
instead. Reporting it matters — a migration screen that silently found "0 keys"
would send the user looking for a bug instead of to the path that works.

macOS may also refuse to list the container at all (other applications' group
containers are protected). That is reported as
`unsupported_reason: migration_element_x_unreadable`, not as "no data".

## Element Desktop (CDP)

Element Desktop 1.12 is Electron; its keys live in Chromium IndexedDB
(`~/Library/Application Support/Element/IndexedDB/vector_vector_0.indexeddb.leveldb`),
which is not parsed directly. Instead the adapter asks Element's own web app:

1. Quit Element if it is running (`NSRunningApplication.terminate()` on bundle id
   `im.riot.app`, bounded wait; no force-kill; no Apple Events, so no TCC
   Automation prompt or entitlement is involved).
2. Relaunch `/Applications/Element.app/Contents/MacOS/Element` with
   `--remote-debugging-port=<random 49152..=65535>` and the user's normal profile.
3. Poll `http://127.0.0.1:<port>/json/list` and accept only a `page` target whose
   URL is the Element webapp (`vector://vector/webapp` or
   `https://app.element.io/`). Any other target is ignored, and a
   `webSocketDebuggerUrl` that is not loopback on that exact port is refused —
   arbitrary pages are never evaluated.
4. In the same CDP WebSocket session, `Runtime.evaluate` reads
   `mxMatrixClientPeg.get().getUserId()` and compares it against the signed-in
   Koushi session's user id before requesting any keys. A different Matrix user
   id fails with `migration_element_desktop_account_mismatch`, and a missing
   `mxMatrixClientPeg`, null/blank user id, or exception fails closed with
   `migration_element_desktop_export_unavailable`; `exportRoomKeys()` is never
   evaluated on either path.
5. Only after the account matches, `Runtime.evaluate` with `awaitPromise` calls
   `mxMatrixClientPeg.get().getCrypto().exportRoomKeys()`, then
   `mxMatrixClientPeg.get().exportRoomKeys()` if the first fails. An empty result
   or an exception is a failure, never a partial success.
6. Quit Element, and relaunch it without the debugging port if it was running
   before step 1. Both that final quit and the relaunch are reported: an Element
   that ignored the quit, a launcher that refused, and a process that never
   reappeared all fail the import instead of passing for a success. A launch or
   port failure before the export reopens Element, and the whole sequence is
   single-flight, so two windows cannot interleave quit and launch. Before
   submitting the staged file to Core, the adapter also re-checks that the
   target tab's Ready session still belongs to the same user id, discarding the
   staging file if the session changed while Element was exporting.

What is *not* solved: closing the debugging page is not closing the app. The
adapter asks Element to quit and gives up after the deadline, leaving the port
open on a running process rather than force-killing the user's editor window.
The macOS quit *request* no longer goes through `osascript` (an Apple Event the
hardened runtime refuses without TCC consent and an entitlement); it uses
`NSRunningApplication.terminate()`. Whether Element then actually exits, and
whether Electron honours it while a debugging page is open, has not been
observed on a real signed build and stays open on `#1879`.

While that instance runs, `<port>` is a local attack surface: any same-user
process can reach it. The ephemeral port chosen by `free_port()` is also briefly
unowned between releasing the probe listener and Chromium binding it (`#1879`
P1). The export itself is bounded — the adapter waits at most 90 s for the
webapp target and the DevTools round trip, and 10 s per quit request — but the
port closes only when that Element process exits. This is the mechanism the
issue prescribes for a local tool, and it is why the port binds loopback only,
the target allowlist rejects anything that is not the Element webapp, and the
account check fails closed whenever `mxMatrixClientPeg.get().getUserId()` is
missing or does not match the active Koushi session (a same-user process
impersonating both the webapp target URL and `mxMatrixClientPeg` on the raced
port remains a local residual risk).

New dependencies for this path: `tokio-tungstenite` (WebSocket frames) and
`futures-util` (already in the workspace lock).

## Staging file and import

The adapter cannot use SDK types, so it hands Core a private file:

```json
{"version":1,"keys":[<Element ExportedRoomKey>]}
```

- Written with `tempfile`, which creates it `0600`; nothing else reads it.
- Core reads it once through `koushi_sdk::import_migrated_room_keys`, which
  decrypts nothing by hand: the staged keys are re-encrypted into a one-shot
  Element-format envelope with a random passphrase and imported through the same
  `import_room_keys` path a hand-picked Element export uses. A staging file with
  no keys is an error, not an empty success.
- Every path that can abandon the file deletes it. Core deletes it after the
  import, on success and on failure, and the artifact kind
  (`NativeArtifactKind::MigratedRoomKeysStaging`) deletes it when Core rejects the
  command before the handler runs (a session that is not ready), which is what a
  rejected import needs: nothing else would ever read that file. If the account
  queue drops the command before the handler takes the file, the queued artifact
  guard deletes it. The adapter deletes the file on a failed submission; on a
  submit timeout it abandons the registration so a late rejection cannot leave
  an unclaimed rejection record. Dropping the registry deletes any remaining
  migration staging files, and the app sweeps leftovers at startup. The one-hour
  sweep on the next detection or staging call is a crash backstop, not the
  rejection cleanup.

Reported numbers, which the surface must not conflate:

- `migration_import_element_desktop` returns `staged_keys`, `staged_rooms` —
  what Element exported, before Core saw it. The SDK rejects a staging file
  with no keys (including `{"version":1}`); it is not a successful import.
- `RoomKeyImported { imported_count, total_count }` — what the crypto store
  actually took. A key this device already had is attempted and not imported.
- `MigratedRoomKeysSummary::imported_rooms` — rooms that actually received a key,
  from the crypto store's own import result, not the rooms the staging file named.
- A command rejected before the handler ran returns
  `migration_element_desktop_import_rejected` instead of an admission, because no
  import state machine ever started.

## Privacy

- Key material stays inside the adapter's staging file and the SDK import; it
  never reaches the webview, the diagnostics event stream, logs, or an error
  string.
- Detection and import errors return counts, booleans, and stable codes
  (`migration_element_desktop_import_disabled`,
  `migration_element_desktop_platform_unsupported`,
  `migration_element_desktop_account_mismatch`,
  `migration_element_x_unreadable`, …) — no filesystem paths, no user id, no
  port, no key material.
- Tests build synthetic session directories and staging files in a temp
  directory, with synthetic Matrix ids under `example.invalid`. No automated test
  reads a real Element or Element X store.

## Limits

- The DevTools-protocol export runs on macOS only; Windows and Linux report
  `migration_element_desktop_platform_unsupported` on
  `element_desktop.unavailable_reason` and their installs are still detected.
- Windows checks `%LOCALAPPDATA%\Programs\element-desktop\Element.exe` and
  `C:\Program Files\Element\Element.exe`; Linux checks `/usr/bin`,
  `/usr/local/bin`, `/opt/Element`, and `/snap/bin`. Flatpak and AppImage
  installs are not found, so "no Element Desktop" means "not in these places".
- Element X stores are encrypted and stay unimportable; those accounts migrate by
  verifying from the old device, and the Element Web/Desktop export or the
  recovery key remains the fallback.
- Manual confirmation against a real, signed-in Element installation has not been
  performed. The CDP conversation is covered by a fake loopback server, and the
  quit/launch/reopen sequencing by a fake host, so nothing here has been
  observed against Element itself (`#1879`).
- Closing the debugging port means quitting Element. A path that closes the port
  without closing the user's app does not exist yet; the quit request itself
  (`NSRunningApplication.terminate()`) has been exercised only against an app
  that is not running, never against Element (`#1879`).
