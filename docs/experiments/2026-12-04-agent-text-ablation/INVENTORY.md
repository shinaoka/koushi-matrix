# Agent-facing text inventory (2026-12-04, `origin/main` 5e88e43c7)

Experimental. Each claim in the routed agent docs was classified by a reader
that had to check the classification against `scripts/`, `.github/`,
`clippy.toml` and the code:

- RESTATES: the code, a manifest, or the file layout already says it.
- ENFORCED: an existing check already enforces it.
- ENFORCEABLE: a cheap check could enforce it.
- HISTORICAL: worklog, incident narrative, retired behavior, or plan status.
- JUDGMENT: an automated check cannot catch it.

Files over 100 KB were classified per section with sampled reading, so their
shares are estimates. Byte totals are the readers' weighted sums.

## Totals

All of these are reachable from AGENTS.md: they are routed by its table, or
they sit at the root.

| Class | Bytes | Share |
| --- | ---: | ---: |
| RESTATES | 713,050 | 53% |
| JUDGMENT | 329,744 | 25% |
| HISTORICAL | 193,569 | 14% |
| ENFORCED | 56,658 | 4% |
| ENFORCEABLE | 46,402 | 3% |
| **Total** | **1,339,423** | |

So about 71% (RESTATES + ENFORCED + HISTORICAL) can be deleted without
replacing it. That deletion does not depend on the ablation. JUDGMENT is the
only class that is a candidate to keep.

Not counted above: the whole tracked tree holds 8.6 MB of markdown outside
`vendor/`. Most of it is `docs/superpowers` (5.3 MB of plans and specs),
`docs/worklogs` (0.8 MB) and `docs/design` (0.6 MB). All of that is
historical by construction.

## Per file

Dominant class first. The shares are approximate, with each claim weighted
equally within its section.

| File | Bytes | Restates | Enforced | Enforceable | Historical | Judgment |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| docs/architecture/state-machine.md | 531,513 | 36% | 0% | 0% | 27% | 37% |
| docs/architecture/overview.md | 240,712 | 31% | 6% | 5% | 26% | 32% |
| docs/agents/state-ownership.md | 130,853 | 66% | 10% | 7% | 4% | 13% |
| CHECKPOINT.md (deleted here) | 92,313 | 0% | 0% | 0% | 100% | 0% |
| docs/agents/qa-lanes.md | 65,354 | 55% | 10% | 11% | 4% | 21% |
| docs/policies/engineering-rules.md | 62,995 | 28% | 9% | 19% | 2% | 43% |
| docs/architecture/frontend-ownership-inventory.md | 35,431 | 33% | 33% | 0% | 33% | 0% |
| REPOSITORY_RULES.md | 30,120 | 4% | 19% | 11% | 2% | 64% |
| docs/agents/environment.md | 24,590 | 47% | 5% | 11% | 2% | 34% |
| docs/agents/plans.md | 24,502 | 49% | 0% | 0% | 49% | 2% |
| docs/agents/verification.md | 17,741 | 35% | 8% | 2% | 7% | 49% |
| docs/architecture/i18n.md | 15,656 | 55% | 12% | 12% | 5% | 16% |
| docs/agents/troubleshooting.md | 14,431 | 28% | 3% | 18% | 5% | 46% |
| docs/architecture/element-key-import.md | 12,420 | 33% | 0% | 0% | 33% | 33% |
| docs/architecture/test-suites.md | 9,556 | 25% | 25% | 25% | 0% | 25% |
| docs/architecture/desktop-foundation.md | 9,084 | 50% | 0% | 0% | 50% | 0% |
| docs/agents/history.md | 8,904 | 0% | 12% | 0% | 84% | 4% |
| AGENTS.md | 4,444 | 4% | 26% | 15% | 0% | 55% |
| docs/architecture/tauri-react-shell.md | 2,467 | 0% | 0% | 0% | 100% | 0% |
| llms.txt | 2,442 | 0% | 50% | 0% | 0% | 50% |
| koushi-release SKILL.md (x3 identical copies) | 2,016 | 33% | 0% | 17% | 0% | 50% |
| docs/architecture/search-adapter.md | 1,047 | 100% | 0% | 0% | 0% | 0% |
| .github/pull_request_template.md | 839 | 0% | 50% | 0% | 0% | 50% |

## Notable findings

- **Prose that tests read.** Several tests read docs as fixtures: the
  koushi-state tests `include_str!` `state-machine.md`;
  `headlessAndRealQa.test.ts` and `linuxGuiQa.test.ts` read
  `docs/agents/qa-lanes.md` and `docs/qa/*`; `check-agents-docs.mjs` reads
  the router. These docs cannot be deleted until those tests assert on code
  instead. Until then they work as a test fixture, not as instructions.
- **Stale contradiction.** The "QA Model" section of overview.md still lists
  real-homeserver QA as a required layer. AGENTS.md says that QA is retired.
- **Dead references.** desktop-foundation.md describes `crates/koushi-backend`,
  which no longer exists. desktop-foundation.md and tauri-react-shell.md are
  self-labelled historical but are still linked from `docs/README.md` and
  `docs/development.md`.
- **Restated checkers.** Many REPOSITORY_RULES.md bullets restate their own
  checker: Tauri registration is covered by `check-rust-test-structure.mjs`,
  `localStorage` by `check-frontend-semantic-owners.mjs`, and the stack
  budget by the clippy `large_futures` gate.

## Converted in this PR

`scripts/check-agent-rules.mjs` now enforces these rules. Each failure message
carries the rule's rationale, so the prose was removed:

| Rule | Was prose in |
| --- | --- |
| No compile-time `env!("CARGO_MANIFEST_DIR")` in Rust | AGENTS.md "Rust builds" |
| One raw HTML sink (`TimelineMessageBody.tsx`) in the desktop app | state-ownership "Formatted message rendering" (file later deleted by the prune) |
| No direct `send_queue().send(` in crates | state-ownership "Timeline items and the outbound send queue" |
| The three `koushi-release` skill copies stay byte-identical | (implicit) |

## Enforceable backlog

These are not converted yet. Each was proposed by a reader and checked to
have no existing guard.

1. Ban crate- and module-wide `allow`: `[workspace.lints.clippy]
   allow_attributes = "deny"` and `allow_attributes_without_reason = "deny"`.
   Three `support/mod.rs` files would need fixing first.
2. Confine `tokio::spawn` to `koushi-core/src/executor.rs`, with a grep
   check. `check-domain-crate-platform-deps.mjs` only reads Cargo tables.
3. Redacted `Debug` on secret-bearing types: a derive check with an
   allowlist. The rule is stated six times across engineering-rules.
4. Product text only through the message catalog: `react/jsx-no-literals`
   plus an attribute-literal scan. i18n.md says this scan is not built.
5. No fixed sleeps that wait for Matrix effects: a `sleep` grep with an
   allowlist under `crates/*/tests` and `koushi-qa`.
6. A Rust toolchain bump must touch every pin: compare
   `rust-toolchain.toml` with each `dtolnay/rust-toolchain@` ref and
   `rust-<ver>` cache key.
7. Commit messages use `Refs #N`, never closing keywords: a commit-msg hook.
8. Lane output must be free of private data: a Matrix-ID/MXC regex
   post-filter on QA artifacts.
