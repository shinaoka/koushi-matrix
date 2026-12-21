# Native WKWebView presented-frame pacing (#2531)

**Result: unavailable in the unattended Mac slot.** Preflight ran on
2026-12-21 UTC on the same Apple M5 Max (`Mac17,6`), macOS 26.7.2 (`25G332`)
as the [surface-charge run](macos-webkit-surface-charge-2531.md). That run
was not repeated.

| Requested native WKWebView workload | Presented-frame intervals | Missed vsync deadlines |
| --- | --- | --- |
| Scroll the synthetic 3,000-row timeline | Not measured | Not measured |
| One window-width change | Not measured | Not measured |
| One room change | Not measured | Not measured |

The existing runner uses `NSView.displayLink` to sample callbacks. Neither
those callbacks nor JavaScript `requestAnimationFrame` confirms that a new
WKWebView image reached the display. The prior run's 8.33 ms p50 and p95
are callback cadence only, not new measurements or estimates of presentation.
A WKWebView snapshot would likewise not provide a display timestamp.

Preflight on this Mac:

- `system_profiler SPDisplaysDataType` reported the internal display online.
- `xcode-select -p` selected `/Library/Developer/CommandLineTools`;
  `xcrun xctrace list templates` could not find `xctrace`. No Instruments
  compositor trace could be evaluated with the selected tools.
- `swift -e 'import CoreGraphics; print(CGPreflightScreenCaptureAccess())'`
  returned `false`. No permission request was made and no pixels were captured.
  Even with permission, capture sample timestamps alone would not show which
  refreshes presented new timeline content.

Presented-frame timing could not be obtained without a human at the display
in this setup. A human-assisted run could use a high-speed camera aimed at
only the visible synthetic fixture to time changes in displayed content. This
would need a known refresh cadence and a way to distinguish repeated images
from intentional idle time before reporting missed deadlines. The workload
was not rerun and the harness was left unchanged: there was no verified
presentation signal to record.
