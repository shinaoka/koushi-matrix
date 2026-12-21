# Repeated WKWebView surface charges (#2531)

One `desktop-macos-webkit-graphics.mjs --compare --cycles=3` run on an Apple M5 Max, macOS 26.7.2 (25G332), compared a static page with a synthetic 3,000-row timeline in native WKWebView. See the [aggregate harness output](macos-webkit-surface-charge-2531.json).

| Cycle | Checkpoint | IOSurface resident (bytes) | IOSurface reusable (bytes) |
| ---: | --- | ---: | ---: |
| 1 | Width | 603,996,160 | 546,865,152 |
| 1 | Room | 524,746,752 | 444,301,312 |
| 2 | Width | 432,439,296 | 361,758,720 |
| 2 | Room | 428,703,744 | 348,258,304 |
| 3 | Width | 410,730,496 | 336,494,592 |
| 3 | Room | 412,794,880 | 332,349,440 |

Both counters fell across successive room checkpoints. After leaving the room and idling for 60 seconds, layer area had fallen from 326.4 to 14.5 million px², but 375.1 MiB of the 411.9 MiB IOSurface total was still reusable. This run shows retention after room exit, not accumulating charge across the three cycles.

WebKit owns the backing-tile lifecycle: upstream `TileGrid` [moves out-of-coverage tiles into cohorts](https://github.com/WebKit/WebKit/blob/575de1a77abffc6c15f78935f14848559d3b62bb/Source/WebCore/platform/graphics/ca/TileGrid.cpp#L435-L465) and [expires cohorts on a timer](https://github.com/WebKit/WebKit/blob/575de1a77abffc6c15f78935f14848559d3b62bb/Source/WebCore/platform/graphics/ca/TileGrid.cpp#L595-L633). This gives a mechanism for tile retention independent of live timeline geometry. The upstream code does not establish the policy of this macOS build or identify which retained surfaces were tiles rather than other reusable buffers. The OS counters cannot assign the remaining charge to individual layers or DOM nodes.

Display-link callback p50 and p95 were 8.33 ms at all six checkpoints. Width checkpoints had 2, 1, and 5 long intervals (max 21.26, 16.67, and 51.72 ms); room checkpoints had none. These are callback timings, not presented frames: actual WKWebView frame pacing was not measured.
