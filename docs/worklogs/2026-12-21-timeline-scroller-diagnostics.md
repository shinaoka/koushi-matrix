# Timeline scroller diagnostics, 2026-12-21

The timeline resource lifetime section in the architecture overview assigns
display ownership to current consumers. The engineering rules on logging
and diagnostics require structured, redacted output. This work observes
renderer lifetimes without changing either contract or the room cache.

## Local comparison

Used v0.42.4 (3800d517f) on macOS 26.7.3 arm64 with a local Tauri debug host,
production Vite assets, real IPC and a disposable Tuwunel. The window was
1280 by 820 at 2x. Both long rooms had 90 plain text messages. Started in
a one-message room, visited each long room six times alternating between
them, scrolled bottom to top and back on each visit, then returned to the
short room. All 90 messages appeared on every traversal in these trials.
Wheel events and scroll offsets were scripted.

The release UI remounted the scroll element on all 13 switches. An experimental
portal kept the scroll element while remounting the keyed view. With the
window visible, nonvolatile WebKit LayerBacking mappings in the UI process
started at 8 surfaces (24.84 MiB). After 10 and 60 seconds the release UI
had returned to that count and size. Both portal runs still had 12 surfaces
(38.78 MiB). The extra four matched IDs, sizes and dimensions seen in the last
long room. Only one of those four no longer appeared in the GPU process.
An earlier control went into the background and was excluded from the
60-second comparison. A separate two-room test ending in the second long
room settled at 30.48 MiB in both variants.

This comparison does not explain sustained production growth. Surface IDs
can be recycled, and the front-end implementation also differs in event
routing. The portal is excluded from the product change.

## Product diagnostics

TimelineView mounts a tracker from scrollerDiagnostics.ts. Each WebView
keeps the last 32 mounts in memory, with numeric metadata and weak references.
rendererMemoryDiagnostics.ts samples these references on diagnostic export.
diagnostics.ts puts the renderer sample after the log so that the tail preview
retains it. The numeric ID is local to this document. Times are epoch
milliseconds for correlation with external graphics samples. Scroll events
include programmatic changes. Dimensions are CSS pixels. Maximum scroll height
is the largest observed on scroll or resize. Hides counts document transitions
to hidden while mounted. No room, account, content or source identifiers are
collected by this tracker.

A detached wrapper can be waiting for collection. A cleared weak reference
cannot establish that the engine released its graphics buffers. Compare
the timestamps with external UI and GPU surface samples before restarting.

## Verification

TimelineView.scrollerDiagnostics.test.tsx and diagnostics.test.ts reproduced
the missing lifetime sample and the loss of the header on preview truncation.
The focused TimelineView and diagnostic suites passed (384 tests in 37 files),
as did desktop lint, TypeScript and the Vite build. In the instrumented local
Tauri app the truncated diagnostics preview showed all 14 mounts, with one
connected, one detached and 12 collected. No installed application was changed.
