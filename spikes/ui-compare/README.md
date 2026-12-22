# Rune vs GPUI Kit comparison prototypes (issue #2566)

Two isolated desktop prototypes that render the same synthetic Koushi chat and
PDF review workload. The shipping Tauri/React client is untouched; this folder
is its own Cargo workspace (not a member of the product workspace, no changes
to the product `Cargo.lock`). Synthetic data only: no accounts, no documents.

| Crate | Role |
|---|---|
| `core` (`compare-core`) | Framework-free shared Rust: deterministic 10,000-message dataset, DTOs, typed `Command`s, timeline event replay with reading anchor, per-room drafts with IME-aware Enter, page-relative PDF review model, shared PDF engine (`hayro`, pure Rust, used by **both** adapters), headless conformance suite, bench plan and statistics. |
| `rune-adapter` | Rune adapter: renders `Engine`, forwards input as commands. |
| `gpui-adapter` | GPUI Kit adapter: same. |

## Pinned revisions and toolchain

- Rune `anomalyco/rune` rev `8a53234c80a5a44412701526333805bb24096529` (pre-release `0.0.1`, git dependency).
- GPUI Kit `longbridge/gpui-kit` rev `ebb3a9412bc12a8bdde3567e20a63c012c889ca9` (pins `gpui =0.3.0`).
- `hayro 0.10.0` for the shared PDF engine.
- Rust `1.100.0` (`rust-toolchain.toml`). Rune itself pins 1.99.1, but `gpui-macros` does not compile there (`trim_prefix` is unstable), and Rune builds fine on 1.100.0, so one toolchain serves both.

## Reproduce

```bash
cd spikes/ui-compare
cargo test -p compare-core                      # reference engine + PDF engine
cargo test -p rune-adapter --test headless -- --nocapture
cargo test -p gpui-adapter --test headless -- --nocapture
cargo build --release -p rune-adapter -p gpui-adapter
cargo run --release -p rune-adapter             # interactive window
cargo run --release -p gpui-adapter
./bench.sh 7                                    # paired windowed runs -> results/raw.jsonl + table
```

## What is implemented

| Item | Rune | GPUI Kit |
|---|---|---|
| Room list, timeline with 10,000 variable-height messages (CJK, code, image placeholders, attachments), composer | yes | yes |
| Thread pane (reply row opens root + replies; late replies appear) | yes (click tested) | yes (click tested) |
| Timeline replay: append, history prepend, delayed image sizing, decrypt replacement with anchor + bottom-follow | model + framework-measured prepend check | model + framework-measured prepend check |
| Multiline composer, per-room drafts, IME-aware Enter | yes | yes |
| Mention buttons insert `@user` into the per-room draft | yes (click tested) | yes (tested via the adapter method, not a click) |
| PDF review: open attachment, zoom, rectangle select, Japanese comment, comment→region navigation after resize/reopen | yes | yes |
| Real image decoding (shared synthetic PNG, decoded once when a sized row mounts) | yes | yes |

## Headless results (shared suite, both adapters green)

`compare_core::conformance::run_all` runs against the reference engine and inside each adapter: scroll anchor after history prepend, after image sizing and decrypt replacement above the reading position, bottom-follow on/off, IME confirmation never sends and one send afterwards, draft isolation across delayed IME commit and room switch, PDF anchor round trip (zoom, resize, reopen, goto). All pass.

Framework-measured checks (not just the shared model):

| Check | Rune | GPUI Kit |
|---|---|---|
| Anchor drift after a 50-message history prepend, measured from laid-out row rects | 0.00 px | 0.00 px (measured by `gpui::list`) |
| Anchor drift after bulk delayed image sizing (real PNG decode), measured from laid-out row rects | 0.01 px | 0.00 px |
| PDF flow through real pointer events, Japanese comment via IME commit, goto highlight inside viewport | pass | pass |
| Enter while composing does not send | pass | pass **only with an adapter guard** (`is_composing`); without it `Textarea` emits `PressEnter` during composition and the message is sent |
| `Commit` and `Enter` in one event batch | **sends** (finding) | not expressible in the GPUI test bridge |

Input-simulation gaps: Rune is driven through `Runtime::ime`/`key`/pointer calls; GPUI through `TestInput` (`replace_and_mark_text_in_range`, `replace_text_in_range`) plus `window.press`. Neither drives the OS IME, a candidate window, or platform key translation.

## Windowed results (macOS, release, paired alternating runs)

Machine: Apple M5 Max, 18 cores, 128 GiB, macOS 26.7.2, built-in Retina display (3456x2234), window 1280x800 points, same synthetic data, same scripted trace (60 settle frames, bulk delayed image sizing for every image, 900 scroll frames of 36 px going back and forth through history, then PDF open, then three 1.25x zoom steps). 7 runs per framework, alternating, warm file cache, both processes foregrounded (`cx.activate`). Time to first frame is measured from `main` to the first drawn frame. Idle RSS is sampled via `ps` after settle; peak RSS is `/usr/bin/time -l`.

| Metric | gpui-kit median (min–max, n=7) | rune median (min–max, n=7) |
|---|---|---|
| Time to first frame (ms) | 175.3 (169.4–247.5) | 192.6 (172.8–205.1) |
| Idle RSS (KiB) | 92048.0 (91936.0–92384.0) | 187984.0 (187696.0–188592.0) |
| Peak RSS (KiB) | 253392.0 (252528.0–255344.0) | 305712.0 (305184.0–306000.0) |
| Scroll frame interval p50 (ms) | 8.3 (8.3–8.3) | 8.3 (8.3–16.7) |
| Scroll frame interval p95 (ms) | 8.4 (8.3–8.6) | 8.9 (8.8–17.2) |
| Scroll frame interval max (ms) | 9.8 (8.6–14.2) | 16.8 (15.0–20.4) |
| PDF first page (ms) | 10.0 (8.3–10.5) | 16.6 (16.5–16.7) |
| Zoom step to next frame (ms) | 8.3 (8.2–12.8) | 16.7 (8.3–16.7) |

Reading these numbers:

- Frame intervals are display-vsync bound (both ran at 120 Hz, 8.3 ms); p50 does not discriminate. Only tails and max are informative, and each run has 900 frames, so max is a single sample.
- Both adapters measure real text heights for the rows they draw (GPUI Kit since the switch to `gpui::list`, see the correction below).
- "PDF first page" and "zoom" are measured as time to the next drawn frame, so they are quantised to 8.3 ms steps. Page rasterisation (`hayro`) happens on the UI thread in both adapters and lands inside that frame; both are therefore dominated by one or two frame periods here. Rune's `PdfPreview` (CoreGraphics, off-thread) was **not** used so the engine is identical.
- The trace is programmatic (scroll offsets and commands from the frame hook), not OS input events.

Scroll frame 0 (which absorbs the bulk image sizing) is excluded from the interval statistics. Rune p50/p95 maxima of 16.7/17.3 ms come from single runs with a slower cadence; medians are at the 120 Hz floor.

Not run: Windows (no machine available), headless-vs-windowed GPU/CPU split, display scale variants, cold-cache runs, battery/low-power cases.

## Findings

Correctness (not performance):

1. **Rune: `Commit` and `Enter` in one batch sends the message** (`finding_commit_and_enter_in_same_batch_sends`). If a platform IME delivers confirmation that way, Koushi needs its own guard. Preedit then Enter does not send and does not confirm in headless mode; confirmation arrives only through `Ime::Commit`.
2. **GPUI Kit: `Textarea` emits `PressEnter` while composing**; the adapter must check `is_composing()` first.
3. **GPUI has a self-measuring list; the first version of this adapter did not use it.** `gpui_kit`'s `VirtualList` takes an app-supplied size per item, but GPUI's own `list`/`ListState` measures variable heights, anchors the reading position and follows the tail. See "Correction (GPUI list)".
4. The shared height model is crude (off by 21.8 px on average, 36.2 px at worst against Rune's laid-out rows). No adapter relies on it any more.
5. Rune provides measured variable heights, `scroll_anchor`, keyed `virtual_rows`, `stick_bottom` and IME on `text_input`; anchor drift 0.00 px was measured from its own layout.

Dependency and effort:

| | Rune | GPUI Kit |
|---|---|---|
| Source maturity | pre-release `0.0.1`, git-rev pin, ~90 internal crates, MIT | `gpui-kit 1.0.0` on top of `gpui =0.3.0`, Apache-2.0 (docs under a separate licence file) |
| Toolchain | pins 1.99.1 | needs >= 1.100.0 for `gpui-macros` here |
| Adapter size (lines, incl. PDF panel and bench driver) | 325 lib + 28 main | 369 lib + 27 main |
| Idle / peak RSS (median) | 184 MiB / 299 MiB | 90 MiB / 247 MiB |
| Workaround count | stale `key` cost per commit (cache row keys); layout needs explicit `shrink`/fixed heights | Enter guard; `test_support()` registration for headless queries |
| Testability | built-in `Runtime` with `ime`, `key`, pointer, `elements()` rects | `TestAppContext`, `TestInput`, `TestWindowExt::find`; needs `test-support` feature |

## Recommendation

**Superseded:** after the GPUI list result below, a GPUI Kit trial was started on the real Core in [`../gpui-client`](../gpui-client). The original recommendation was:

> **Defer migration.** Both stacks reproduced the workload (10k messages, composer, PDF review) and both pass the shared headless suite, but the evidence is one macOS machine and synthetic content, Windows and native IME are unverified, and the open correctness questions (IME Enter semantics on real platforms; real text measurement for GPUI Kit's list) are exactly the ones that decide a migration. If a larger trial is wanted, run it on Rune only after the Commit+Enter behaviour is confirmed with a real IME, or on GPUI Kit only after a text-measure strategy for the virtual list exists. Performance does not separate them in this trace.

## Pending manual checks (per repository policy)

- macOS: Japanese IME candidate window placement and confirmation in both composers and in the PDF comment field.
- Windows: build both adapters, repeat `bench.sh` equivalent, Japanese IME candidate placement and confirmation.
- Verify with a real IME whether `Commit` plus `Enter` can arrive in one batch (Rune finding 1) and whether Return during composition reaches GPUI Kit's `Textarea` (finding 2).

## Correction (Rune text wrapping)

Until this revision the Rune adapter rendered message text without `.wrap()`, so rows were single-line and never reflowed. Earlier Rune numbers (peak RSS, scroll tails, height-model error 29.7/52.5 px) came from that. They are replaced by the values above; Rune peak RSS is now ~299 MiB (was ~325) at 10k and idle is unchanged.

## Long timelines (macOS, release, headless + windowed)

Windowed sweep, 3 alternating runs each (`long.sh`, `UI_COMPARE_N`):

| Messages | Idle RSS Rune / GPUI Kit | Peak RSS Rune / GPUI Kit | Scroll p95 Rune / GPUI Kit |
|---|---|---|---|
| 10k | 183 / 90 MiB | 298 / 248 MiB | 8.9 / 8.4 ms |
| 100k | 217 / 132 MiB | 334 / 302 MiB | 8.9 / 8.4 ms |
| 500k | 368 / 314 MiB | 485 / 506 MiB | 8.8 / 8.5 ms |

Memory grows with message count because the shared core keeps every message; the shipping core exposes only a window to the UI.

Rune variable-height list (`rune-adapter/tests/long_timeline.rs`, ground truth = every row measured by a full walk):

- Far jump from a fresh list (almost nothing measured), to 10/25/50/75/90 % of the scroll range: landed row is within 0.15 % of the target fraction at 10k and 0.07 % at 100k (up to 63 rows off at 100k). No visible-row movement while idle and 0.00 px jitter over 60 small scrolls after landing.
- The initial scroll-extent estimate (first row height x count) is +108 % off until rows are measured, so the thumb size is wrong at first, but position tracks row index.
- Width change (840 -> 120 pt, forcing re-wrap): first frame 0.4-0.9 ms, drag max 0.5 ms (only mounted rows are laid out), anchor row stays at the same y. The reported extent is stale after the change (-56 % vs the re-measured value) and only corrects as rows mount.
- Not measured: GPU paint cost (headless layout only).

## Correction (GPUI list)

Earlier revisions of this README said GPUI Kit needs the application to supply row heights. That is true only of `gpui_kit`'s `VirtualList`. The adapter now uses `gpui::list`, and all GPUI Kit numbers above were measured again with it.

`gpui-adapter/tests/long_timeline.rs` at 10k and 100k rows (headless, so with GPUI's stand-in text shaping; heights and timings there are not real text):

- A jump by row index lands exactly on the row, with no movement while idle and 0.00 px jitter over small scrolls.
- A width change keeps the row being read; following the tail leaves a gap of 0.00 px; an append while scrolled up moves nothing.
- The scrollbar position is approximate, because rows that were never drawn have no height: at the 50 % row the thumb shows about 80 % (about 69 % with a height hint).
- `ListState::measure_all` makes the thumb exact, but it measures every row up front. Windowed, 3 runs each: idle RSS 279 MiB at 10k and 1.9 GiB at 100k (90 and 132 MiB without), and a column width change takes 125-142 ms at 10k and 867-958 ms at 100k.

An approximate thumb is accepted: navigation goes through row jumps, and the shipping core hands the UI a bounded window.
