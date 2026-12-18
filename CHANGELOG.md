# Changelog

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
