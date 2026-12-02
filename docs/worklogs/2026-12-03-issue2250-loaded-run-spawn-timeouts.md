# The headless-QA admission sweep no longer times out on a loaded slot (#2250)

`npx vitest run src/scripts/headlessAndRealQa.test.ts` failed on main with

```
× headless local QA admits every scenario name it advertises 6687ms
Error: Test timed out in 5000ms.
```

The assertion was right and the budget was wrong. That case is the one case in the file
that reads the real world: it spawns `scripts/desktop-headless-local-qa.mjs` once per
advertised scenario name (about 45 names on this tree) to prove each is admitted, plus
`--list` and the bare usage text, and it reads
`crates/koushi-qa/src/bin/headless_core_qa/registry.rs` through `registeredScenarios`.
Every one of those spawns is a cold `node` start, and the default 5 s vitest budget does
not cover ~45 of them under load.

## Reproduction

On the worker slot (`24` threads), 24 busy-loop hogs alongside the run:

```
VITEST_EXIT=1
Test Files  1 failed (1)
     Tests  1 failed | 30 passed (31)
     × headless local QA admits every scenario name it advertises 13182ms
Error: Test timed out in 5000ms.
```

The same run with 4 hogs reproduces it at `6602ms`; with no load the single-file run
finishes in ~6.6 s too, so it is not a rare race — the case is simply over the default
budget on this tree.

## What changed

`apps/desktop/src/scripts/headlessAndRealQa.test.ts` only. No expectation was deleted,
loosened, skipped, renamed or `.only`'d, and no case was dropped.

- Every spawning case now states its own budget: `{ timeout: COLD_SPAWN_TIMEOUT_MS }`
  (`30_000`) for the single-spawn cases (preflight `--check-config`, the core-only and
  unknown-name admission rejections, `--core` acceptance, the `--fixture-run` rejection,
  and the three linux-GUI `--list` cases).
- The admission sweep gets `{ timeout: ADMISSION_SWEEP_TIMEOUT_MS }` (`120_000`) because
  its cost is proportional to the number of advertised names, not to one spawn. It is
  still bounded, so a hung spawn fails loudly instead of hanging the worker.
- No shared `beforeAll` spawn. Each call pins a different argument vector (a distinct
  `--scenario`, `--list`, the bare usage text), so one shared spawn would have to batch
  the arguments and every case would then assert against one combined output, losing the
  per-name attribution that is the point of the sweep. The cases that test per-invocation
  admission stay one spawn per invocation.

## Verification

Run under the same 24-hog synthetic load, from `apps/desktop`:

| Command | Exit |
| --- | --- |
| `npx vitest run src/scripts/headlessAndRealQa.test.ts` before the change | `1` |
| `npx vitest run src/scripts/headlessAndRealQa.test.ts` after the change | `0` |
| `npx vitest run src/scripts` (every file importing `releaseTestSupport`) | `0` |
| `npm run typecheck` | `0` |
| `npm run lint` | `0` |

The run after the change also passes under 48 hogs (`31 passed`). No Rust build is
involved: these cases only spawn the `scripts/*.mjs` entry points, which reject their
arguments before a toolchain or homeserver is touched.
