# Derive the core-only SDK-skip list from the Core registry (2026-12-02, #2245)

`scripts/desktop-headless-local-qa.mjs` ran two stage sets against one
disposable homeserver: the fixed `headless-local-qa` Matrix SDK suite and, with
`--core`, the Core scenario itself. Which of them says anything about a
`--scenario` name was three hand-written lists in that file:

- the `scenario !== "timeline_stress" && scenario !== "avatar_demand" && ...`
  chain in `runForServer` that skips the fixed suite (7 names);
- one `if (scenarios.includes("<name>") && !runCoreQa)` per name that requires
  `--core` (15 names, 14 with identical wording, `history_key_recovery_window`
  with a shorter one);
- the `checks` array that `--list` prints (42 of the 47 registered names).

`registeredScenarios` in `scripts/lib/headless-qa-lanes.mjs` already parsed the
accepted names out of `registry.rs` for admission (#2106), so the third list was
also the only place that could advertise a name; but the first two were still a
second copy of a decision the registry owns. #2106's own worklog recorded them
as "not covered", and #2079 had to add the `--core` guards one name at a time
after the runner exited 0 for a name whose only coverage is the Core stage.

## Change

- `crates/koushi-qa/src/bin/headless_core_qa/registry.rs` gains the lane
  contract as data: `QaCoverage` (`SdkSuite`, `SdkSuiteRequiringCore`,
  `CoreOnly`) and `QaScenario::coverage`, one `Self::Variant => QaCoverage::Role,`
  line per scenario. The match is exhaustive, so a scenario added to the enum
  must be classified before it compiles — the fork that used to produce a stale
  list is now a compile error. `skips_fixed_sdk_suite()` and `requires_core()`
  name the two runner behaviours the roles drive; `CoreOnly` is the only role
  that skips, and it implies `requires_core`.
- `scripts/lib/headless-qa-lanes.mjs` parses the table (`scenarioCoverage`) next
  to `registeredScenarios`, keyed by the `from_env_value` arm that names the
  scenario, and derives `sdkSkippedScenarios` and `coreRequiredScenarios`. A
  registered scenario the table does not classify is an error naming it, never a
  silent default, and an unknown role is an error too.
- `scripts/desktop-headless-local-qa.mjs` reads both sets from that table: the
  `runForServer` skip chain and the 15 `--core` guards are gone, `--list`
  prints every registered scenario, and the usage alternation is generated from
  the same list, so no name can be advertised without being accepted and no
  accepted name can be missing from `--list`. The one wording difference is
  gone: `--scenario=history_key_recovery_window` without `--core` now reports
  the same `requires --core because it validates Core state` line as the other
  14. Admission order, the `--fixture-run` checks, the retirement check, and the
  unknown-name rejection are untouched.
- `scripts/check-headless-qa-lanes.mjs` classifies the registry as part of the
  PR CI lane guard and reports `headless QA lanes ok (47 scenarios, 47
  classified, 7 core-only)`.
- `docs/agents/qa-lanes.md` "Command contract" records the three roles and says
  the table, not the prose column, is what the runner enforces.

## The two classifications decided here

Both keep exactly the behaviour they had at `d811e7e0e`; they are recorded as
decisions so a later change is deliberate rather than an inherited list entry.

- `safety` is `SdkSuite`. The fixed suite logins, creates, joins, sends and
  receives on a fresh server, so it is a real SDK-side proof of the same
  preflight ground the `safety` stage guards; the name is also in the `all`
  aggregate.
- `e2ee_login_store` is `SdkSuite`, although its store-first index-0 continuity
  is only proven by the Core stage (the fixed suite has no credential store).
  Freezing the derived sets keeps `--run --scenario=e2ee_login_store` doing
  exactly what it did before this change; moving it to `CoreOnly` is a one-line
  table edit plus the two pins, and deserves its own decision, so this diff
  leaves the behaviour alone and flags it here. It runs nightly with `--core`
  either way.

## Verification

The derived sets are identical to the hand lists at `d811e7e0e`, compared
mechanically against `git show d811e7e0e:scripts/desktop-headless-local-qa.mjs`
(the old skip chain and the old `scenarios.includes(...)` guards):

- fixed-SDK skip, old (7) == derived (7): `account_notifications`,
  `avatar_demand`, `history_key_recovery_window`, `notification_delivery`,
  `scroll_back_cached_history`, `timeline_stress`, `user_verification`;
- `--core` required, old (15) == derived (15): the 7 above plus
  `cached_read_before_first_sync`, `hidden_state_acl`, `mcp_message_actions`,
  `read_state_convergence`, `redact_edit_convergence`,
  `search_crawler_catchup`, `thread_late_joiner`,
  `thread_receipt_fresh_session`.

RED/GREEN, on this branch:

- the pins fail on a silent reclassification: flipping
  `Self::NotificationDelivery` to `SdkSuite` fails
  `node --test scripts/check-headless-qa-lanes.test.mjs` (test 7, the set
  comparison) and `cargo test ... -- coverage_pins`
  (`assertion left == right failed: notification_delivery`, exit 101); flipping
  `Self::Safety` to `CoreOnly` fails the Rust pin with
  `assertion left == right failed: safety` and the same JS test. All are
  reverted.
- a registered scenario the table omits fails instead of defaulting
  (`QaScenario::coverage classifies no role for fresh_scenario`), and so does an
  unknown role (`unknown QaCoverage role Coreish`).
- the derived admission runs without a homeserver, toolchain or network:
  `--run --scenario=<each of the 7 core-only names>` exits 1 with
  `--scenario=<name> requires --core because it validates Core state`, and does
  not print `headless SDK QA skipped`; `--run --scenario=safety
  --cargo-profile=bogus` reaches the later flag rejection, so `safety` is
  admitted without `--core` exactly as before.

Gates (each its own exit status):

- `node --check scripts/desktop-headless-local-qa.mjs` — 0;
  `node --check scripts/lib/headless-qa-lanes.mjs` — 0;
  `node --check scripts/check-headless-qa-lanes.mjs` — 0;
  `node --check scripts/check-headless-qa-lanes.test.mjs` — 0.
- `node --test scripts/check-headless-qa-lanes.test.mjs` — 17 tests, 17 pass,
  0 fail (12 before this diff; 5 new).
- `node scripts/check-headless-qa-lanes.mjs` — exit 0,
  `headless QA lanes ok (47 scenarios, 47 classified, 7 core-only)`.
- `node scripts/check-rust-test-structure.mjs` — 0,
  `node scripts/check-protocol-qa-boundaries.mjs` — 0,
  `node scripts/check-agents-docs.mjs` — 0.
- `cargo test -p koushi-qa --features qa-bin --bin headless-core-qa` — exit 0,
  156 passed, 0 failed. `--features qa-bin` is required: plain
  `cargo test -p koushi-qa` compiles no test target at all (the crate has only
  the feature-gated binary), so it exits 0 having run nothing.
- `cargo check -p koushi-qa --features qa-bin` — exit 0.
  `CARGO_BUILD_JOBS=4`, `RUST_TEST_THREADS=4`; the image has no
  `libsqlite3.so`, so `LIBRARY_PATH` pointed at a `/tmp` directory holding
  `libsqlite3.so -> /usr/lib/x86_64-linux-gnu/libsqlite3.so.0` for the link
  step. `vendor/matrix-rust-sdk` was initialised at its pinned commit
  (`d81c2cbcaa`) because the submodule was empty in this checkout; no vendored
  file is modified.

## The pinned stage line

`apps/desktop/src/scripts/headlessAndRealQa.test.ts` pins one emitted stage
line by name, next to the registry name and the `docs/agents/qa-lanes.md`
token: `expect(runner).toContain("scenario redact_edit_convergence")`. That is a
source-text check on this runner, for the closed-token redact/edit convergence
lane (#570). The derivation deleted the hand-written `scenario
redact_edit_convergence` entry from `checks`, so that pin — and only that pin —
went red in the frontend suite (`vitest run`, 31 tests, 1 failed;
`expected '#!/usr/bin/env node\nimport { spawnSy…' to contain 'scenario
redact_edit_convergence'` at line 271), while every behavioural assertion in the
same file stayed green.

A source-text pin cannot be satisfied by a derivation: the name exists in
`registry.rs` only. Restoring the emission branch would restore the hand list,
and leaving the name in a comment would make the pin text rather than a
behaviour. The runner now keeps one `pinnedCoreStageLine` constant, still emits
that line from `registered`, and fails closed at load when `registered` stops
containing it (`scenario redact_edit_convergence is no longer a registered Core
scenario`), so the pin is enforced by the runner and not only by vitest. No
second list comes back: `--list`, the usage alternation, the fixed-suite skip
and the `--core` guards stay derived, and a name the registry does not list is
still rejected at admission.

## Not covered

- `apps/desktop/src/scripts/headlessAndRealQa.test.ts` needs vitest, which is
  why the first pass over this branch did not run it — and that is the hole the
  pinned stage line above fell through. Run after `npm ci --prefix
  apps/desktop`: with `--testTimeout=30000`, 31 of 31 pass. At vitest's default
  `testTimeout` of 5000 ms, `headless local QA admits every scenario name it
  advertises` times out on a slow host, because it spawns the runner once per
  advertised name (47 now); `d811e7e0e` fails it the same way on the same host.
  The `node --test` case exercises the same argv without vitest: `--list` equals
  the registry, the usage alternation equals the registry, `safety` is admitted
  without `--core`, and every core-only name is rejected at admission.
- No end-to-end headless run (Tuwunel or Synapse) was made: no homeserver
  binary is installed here, and this change touches admission and the stage
  skip only, not the stages themselves.
- `scripts/lib/headless-qa-lanes.d.mts` is a TypeScript declaration file, so
  `node --check` does not apply to it; `tsc` was not run (no `node_modules`).
