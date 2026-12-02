# Reject headless QA scenario names no lane runs (2026-12-02, #2106)

`scripts/desktop-headless-local-qa.mjs` advertised `encryption_debug` in its
usage text and skipped the fixed SDK suite for it, but no Core stage accepted
the name, so `--run --scenario=encryption_debug` ran nothing and exited 0, and
`--core` fell through to the registry rejection. The name was retired with the
temporary Megolm debug controls (`c9af75e17` removed `QaScenario::EncryptionDebug`,
its stage, and its `encryption_debug*` tokens) but its two references in the
runner survived.

Canon: `REPOSITORY_RULES.md` "QA Gates And Cleanup" ("QA scripts assert
scenario-specific success tokens, not only exit codes" — a name that runs
nothing asserts no token and must not be green), `docs/agents/qa-lanes.md` (the
authoritative scenario catalog), and #2079 for the same admission rule applied
to core-only names.

## Change

- Admission reads the accepted names from the Core registry
  (`crates/koushi-qa/src/bin/headless_core_qa/registry.rs`,
  `QaScenario::from_env_value`) through the existing
  `registeredScenarios` helper in `scripts/lib/headless-qa-lanes.mjs`, plus
  `all`. Any `--scenario` name outside that set now fails before a homeserver is
  started, with `--scenario=<name> is not accepted by any headless QA lane; see
  docs/agents/qa-lanes.md for the scenarios this runner accepts`. That closes
  the class, not one instance: a name that loses its registry arm can no longer
  be a silent green.
- The dead `scenario !== "encryption_debug"` skip arm and the `encryption_debug`
  entry in the usage string are removed. The usage text now says that an
  unaccepted name is rejected before a homeserver starts.
- `docs/agents/qa-lanes.md` "Command contract" records the rule next to the
  other rejected inputs.
- `apps/desktop/src/scripts/headlessAndRealQa.test.ts` (the suite #2079 used for
  the same admission rule, run by the two CI vitest jobs) gains five pinned
  cases; all spawn the runner with fixed argv, never a homeserver, a toolchain,
  or a network:
  - `headless local QA rejects the scenario name %s it cannot run`, for
    `encryption_debug` and a synthetic `not_a_scenario`, with and without
    `--core`: the spawn exits non-zero with the name in stderr and never prints
    the SDK-skip line or a tool check.
  - `headless local QA admits every scenario name it advertises`, which reads
    the usage text and `--list`, requires each advertised name to be one the
    Core registry accepts (via the same `registeredScenarios` the runner uses),
    and proves admission by reaching the later `--cargo-profile` rejection.
  - `headless local QA --core accepts the advertised scenario %s`, for
    `session_status`, `timeline_stress`, and `scroll_back_cached_history`.
- `scripts/lib/headless-qa-lanes.d.mts` declares the helper for TypeScript, next
to the existing `qa-token-contract.d.mts` and `avatar-demand-fixture.d.mts`.

## Why reject rather than re-register the name

#2106 states the intended answer: either run it or fail loudly. `encryption_debug`
exercised `Room::discard_room_key` and the index-0 debug controls, which the
same commit removed from the product; re-registering a Core stage would mean
inventing a lane whose behaviour no longer exists. The issue's own "Verification
limits" note expects the rejection at
`registry.rs`'s `from_env_value` fallthrough, which is what admission now
surfaces before the homeserver start, and the unused skip arm is gone.

## Verification

- RED on `f976016aa`: `node scripts/desktop-headless-local-qa.mjs --run
  --server=tuwunel --scenario=encryption_debug --timeout-ms=30000` printed
  `headless SDK QA skipped for core-only scenario encryption_debug` and exited
  **0**; with `--core` it started a homeserver, ran no Core scenario, and failed
  with `headless core QA (core) failed for tuwunel with status unknown` (exit 1,
  the run reaching the registry rejection only after a server start). Without an
  installed Tuwunel the same invocation fails earlier on
  `tuwunel is not installed or not runnable with --version`, which is why the
  RED command above pins `/tmp/koushi-desktop-local-qa-bin` on `PATH`.
- GREEN after: the same command prints `headless local QA failed:
  --scenario=encryption_debug is not accepted by any headless QA lane; ...` and
  exits **1**, with no homeserver started (no `headless SDK QA skipped`, no tool
  check); `--core` gives the identical line and exit.
- `npx vitest run src/scripts/headlessAndRealQa.test.ts` — 31 passed.
  `npx vitest run src/scripts/headlessAndRealQa.test.ts src/scripts/linuxGuiQa.test.ts
  src/scripts/qaTokenContract.test.ts` — 86 passed.
- `node --test scripts/lib/local-homeserver-qa.test.mjs` — 22 passed.
- `node scripts/check-agents-docs.mjs`, `node scripts/check-headless-qa-lanes.mjs`
  (`headless QA lanes ok (47 scenarios)`), `node scripts/check-protocol-qa-boundaries.mjs`,
  `node scripts/check-frontend-semantic-owners.mjs`, `npx tsc --noEmit`,
  `npx eslint src/scripts/headlessAndRealQa.test.ts` — all exit 0.
- No Rust file changed, so no cargo gate was run.
- `npx vitest run` (whole desktop workspace) — 2849 passed, 4 failed, all four in
  `src/scripts/dmgSigning.test.ts` with `desktop-build-dmg: failed to derive a
  macOS bundle version from git` (exit 127) because the helper calls a script
  that needs macOS tooling; they fail identically on `f976016aa` with this diff
  stashed, so they are pre-existing and unrelated.

## Not covered

- The `--list` `checks` array and the usage alternation are still
  hand-maintained and still omit registered scenarios (`e2ee_login_store`,
  `notification_delivery`, `scroll_back_cached_history`, …). This diff does not
  extend them: they are not admission, and the new test now fails if either
  advertises a name the registry does not accept, which is the drift that
  mattered. Listing every registered scenario in `--list` would also mean
  deriving its prose labels from somewhere they do not exist.
- The `--core` guards remain a separate hand-written classification (the
  durable consolidation is #2079's deferred `CORE_ONLY_SCENARIOS`). This diff
  leaves them alone.
- The RED run with `--core` reached the registry rejection only after starting a
  homeserver, so the pre-fix `--core` failure was not itself a green; it was the
  loud half. The silent half (no `--core`, exit 0) is what admission now
  rejects, and both invocations give the same admission failure after the fix.
