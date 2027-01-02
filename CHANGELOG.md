# Changelog

## [0.42.7] - 2027-01-02

### Security

- Updated the zbus/zvariant lockfile entries to the fixed versions (RustSec advisories; #2915).

### Fixed

- Sync no longer retries a terminal error forever: restarts without progress are bounded with growing pauses and end in a giving-up state. A Retry button is offered while sync is stalled or after a non-authentication failure; an authentication failure needs a new sign-in (#2911).
- A sync response whose receipts or typing notice name an unknown room no longer stops sync, and a receipt that arrives before its room is kept until the room arrives (#2911).
- Sync diagnostics now name the SDK error variant and stay accurate during a stalled sync (#2911).
- Internal: a stale SDK SQLite CI step and the GPUI-only native-linux-packages workflow are removed (#2915).

## [0.42.6] - 2026-12-26

### Fixed

- A failed read of the local history no longer deletes the saved messages of a chat.
- Two upstream ruma fixes are backported in temporarily vendored `ruma-events` and `ruma-common` (#2735, #2736).

## [0.42.5] - 2026-12-23

### Added

- A setting for how many inactive rooms keep their history in memory, 20 by default (#2614, #2615, #2618, #2622).
- An experimental **Recreate WebView** item in the macOS app menu, which replaces the window's web view and keeps the session (#2626, #2627).

### Changed

- Indexing a new account's history for search takes a fraction of the CPU: pages no longer rewrite a room's whole index, events delivered twice are written once, and automatic crawling pauses between pages (#2645, #2646).
- A thread opens without waiting up to three seconds for a sync token (#2632).
- An update check passes over a release that has no package for the running system instead of failing (#2647).
- `koushi` refuses reactions and drafts over their documented length before connecting (#2630, #2635).

### Fixed

- A browser sign-in can be retried after it was abandoned, and its screen stays usable (#2636).
- Signing out other sessions asks for the account password when the server requires it (#2638). Accounts without a password that sign in through SSO still cannot sign out other sessions here (#2634).
- Videos opened in the media viewer play where the system refuses the first way of loading them (#2633, #2640).
- Gallery previews load for media older than the loaded timeline (#2624).
- The loading indicator appears at once when scrolling back (#2611, #2637).
- Revealed spoilers are hidden again after an edit or when the message leaves the view (#2617, #2623).
- Mention candidates are released from memory with the room they belong to (#2628, #2629).

## [0.42.4] - 2026-12-20

### Changed

- Unified timeline media lifetime ownership across Rust core, adapter, and renderer — releasing media when the last display consumer leaves and unifying timeline GIFs, custom emoji, gallery tiles, and explicit readers (#2601, #2605, #2607, #2608, #2609).

### Fixed

- Redacted identities from display-demand DTO `Debug` output (#2602).
- Served bounded cached composer previews independent of upload variant (#2561, #2604).
- Swept kept reply quotes after timeline recovery (#2606).
- Kept the PDF viewer alive outside timeline rows and contained scroll chaining (#2591).
- Forwarded loopback GIF media URLs to Core (#2575) and dropped stale GIF picker key hydration outcomes (#2596).
- Resolved custom emoji in scheduled sends (#2560, #2603), reflected scheduled-send in-flight and `InvalidSendState` refusals (#2593), and expanded scheduled-send control test coverage (#2598).
- Recovered or failed actionably on terminal SDK sync errors (#2569, #2571) and split `RoomLeft` and `RoomForgotten` snapshot match arms (#2599).
- Closed the Leave-Space dialog and settled `leave_space` cleanly (#2592).
- Fixed timeline spoilers: reveal hidden spoilers inside links without navigating (#2589, #2590), reset spoiler reveals when edited content changes (#2583), and separate reply-quote spoiler reveal keys (#2574, #2579).
- Added a space between emote sender and action in timeline messages (#2576) and aligned Recent row times in a fixed right column in Activity (#2585).
- Made desktop draft release creation idempotent (#2581), kept observation-only WKWebView failures non-blocking (#2610), and aligned QA/testkit sent-event checks (#2578, #2580, #2584).

## [0.42.3] - 2026-12-18

### Security

- The vendored matrix-rust-sdk is pinned to 0.20.1 (c22c650ec) and carries the RustSec advisory fixes for GHSA-88h7-52fr-r3r8 and five other advisories (#2554–#2559).

## [0.42.2] - 2026-12-17

Long-session memory reductions for the desktop app, plus updated investigation and QA coverage.

- Investigated WebKit graphics memory growth in long sessions (#2504).
- Added native heap attribution tooling and a macOS memory regression QA harness (#2505, #2506).
- Bounded timeline retention under churn (#2507, #2530), including the timeline layer memory budget (#2521).
- Audited and fixed React resource cleanup across room and thread transitions (#2508).
- Bounded native caches and media buffers by measured bytes (#2509).
- Evaluated staged reclamation (#2510) and WebView recreation (#2511); both were rejected as no-go.

### Privacy fix

- Hid or masked spoiler spans in Pinned, Threads, search, Activity, room-list previews, media captions, and reply previews (#2525).
