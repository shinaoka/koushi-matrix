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
| Anchor drift after a 50-message history prepend, measured from laid-out row rects | 0.00 px | 0.00 px (**by construction**, see below) |
| Anchor drift after bulk delayed image sizing (real PNG decode), measured from laid-out row rects | 0.01 px | 0.50 px |
| PDF flow through real pointer events, Japanese comment via IME commit, goto highlight inside viewport | pass | pass |
| Enter while composing does not send | pass | pass **only with an adapter guard** (`is_composing`); without it `Textarea` emits `PressEnter` during composition and the message is sent |
| `Commit` and `Enter` in one event batch | **sends** (finding) | not expressible in the GPUI test bridge |

Input-simulation gaps: Rune is driven through `Runtime::ime`/`key`/pointer calls; GPUI through `TestInput` (`replace_and_mark_text_in_range`, `replace_text_in_range`) plus `window.press`. Neither drives the OS IME, a candidate window, or platform key translation.

## Windowed results (macOS, release, paired alternating runs)

Machine: Apple M5 Max, 18 cores, 128 GiB, macOS 26.7.2, built-in Retina display (3456x2234), window 1280x800 points, same synthetic data, same scripted trace (60 settle frames, bulk delayed image sizing for every image, 900 scroll frames of 36 px going back and forth through history, then PDF open, then three 1.25x zoom steps). 7 runs per framework, alternating, warm file cache, both processes foregrounded (`cx.activate`). Time to first frame is measured from `main` to the first drawn frame. Idle RSS is sampled via `ps` after settle; peak RSS is `/usr/bin/time -l`.

| Metric | gpui-kit median (min–max, n=7) | rune median (min–max, n=7) |
|---|---|---|
| Time to first frame (ms) | 182.4 (146.3–256.0) | 204.2 (198.6–217.6) |
| Idle RSS (KiB) | 93168.0 (93072.0–93680.0) | 188000.0 (187840.0–188368.0) |
| Peak RSS (KiB) | 254576.0 (253760.0–255520.0) | 333152.0 (332368.0–333584.0) |
| Scroll frame interval p50 (ms) | 8.3 (8.3–8.3) | 8.3 (8.3–16.7) |
| Scroll frame interval p95 (ms) | 8.5 (8.4–8.6) | 9.1 (8.9–17.3) |
| Scroll frame interval max (ms) | 12.4 (10.6–25.5) | 18.9 (16.4–20.3) |
| PDF first page (ms) | 8.3 (8.2–9.9) | 16.6 (8.3–16.7) |
| Zoom step to next frame (ms) | 8.4 (8.3–11.2) | 16.1 (8.3–17.4) |

Reading these numbers:

- Frame intervals are display-vsync bound (both ran at 120 Hz, 8.3 ms); p50 does not discriminate. Only tails and max are informative, and each run has 900 frames, so max is a single sample.
- GPUI Kit's frame work is cheap in this trace partly because the adapter supplies row heights. Rune measures real text heights.
- "PDF first page" and "zoom" are measured as time to the next drawn frame, so they are quantised to 8.3 ms steps. Page rasterisation (`hayro`) happens on the UI thread in both adapters and lands inside that frame; both are therefore dominated by one or two frame periods here. Rune's `PdfPreview` (CoreGraphics, off-thread) was **not** used so the engine is identical.
- The trace is programmatic (scroll offsets and commands from the frame hook), not OS input events.

Scroll frame 0 (which absorbs the bulk image sizing) is excluded from the interval statistics. Rune p50/p95 maxima of 16.7/17.3 ms come from single runs with a slower cadence; medians are at the 120 Hz floor.

Not run: Windows (no machine available), headless-vs-windowed GPU/CPU split, display scale variants, cold-cache runs, battery/low-power cases.

## Findings

Correctness (not performance):

1. **Rune: `Commit` and `Enter` in one batch sends the message** (`finding_commit_and_enter_in_same_batch_sends`). If a platform IME delivers confirmation that way, Koushi needs its own guard. Preedit then Enter does not send and does not confirm in headless mode; confirmation arrives only through `Ime::Commit`.
2. **GPUI Kit: `Textarea` emits `PressEnter` while composing**; the adapter must check `is_composing()` first.
3. **GPUI Kit: `VirtualList` takes an app-supplied size per item and never measures.** The adapter owns height estimation, reading-anchor preservation (it reads and writes the scroll handle around each update) and bottom-follow. The 0.00 px drift above is therefore a property of the shared height model, not evidence about real text layout. Real CJK/code wrapping would need a separate text-measure step, which is the main unknown for GPUI Kit.
4. The shared height model is crude: against Rune's own laid-out text rows (n=11, width 661 pt) it is off by 29.7 px on average and 52.5 px at worst. A GPUI Kit list fed by such a model would mis-size rows, so a real measuring step is required there.
5. Rune provides measured variable heights, `scroll_anchor`, keyed `virtual_rows`, `stick_bottom` and IME on `text_input`; anchor drift 0.00 px was measured from its own layout.

Dependency and effort:

| | Rune | GPUI Kit |
|---|---|---|
| Source maturity | pre-release `0.0.1`, git-rev pin, ~90 internal crates, MIT | `gpui-kit 1.0.0` on top of `gpui =0.3.0`, Apache-2.0 (docs under a separate licence file) |
| Toolchain | pins 1.99.1 | needs >= 1.100.0 for `gpui-macros` here |
| Adapter size (lines, incl. PDF panel and bench driver) | 325 lib + 28 main | 369 lib + 27 main |
| Idle / peak RSS (median) | 184 MiB / 325 MiB | 91 MiB / 249 MiB |
| Workaround count | stale `key` cost per commit (cache row keys); layout needs explicit `shrink`/fixed heights | anchor and bottom-follow by hand; Enter guard; `test_support()` registration for headless queries |
| Testability | built-in `Runtime` with `ime`, `key`, pointer, `elements()` rects | `TestAppContext`, `TestInput`, `TestWindowExt::find`; needs `test-support` feature |

## Recommendation

**Defer migration.** Both stacks reproduced the workload (10k messages, composer, PDF review) and both pass the shared headless suite, but the evidence is one macOS machine and synthetic content, Windows and native IME are unverified, and the open correctness questions (IME Enter semantics on real platforms; real text measurement for GPUI Kit's list) are exactly the ones that decide a migration. If a larger trial is wanted, run it on Rune only after the Commit+Enter behaviour is confirmed with a real IME, or on GPUI Kit only after a text-measure strategy for the virtual list exists. Performance does not separate them in this trace.

## Pending manual checks (per repository policy)

- macOS: Japanese IME candidate window placement and confirmation in both composers and in the PDF comment field.
- Windows: build both adapters, repeat `bench.sh` equivalent, Japanese IME candidate placement and confirmation.
- Verify with a real IME whether `Commit` plus `Enter` can arrive in one batch (Rune finding 1) and whether Return during composition reaches GPUI Kit's `Textarea` (finding 2).
