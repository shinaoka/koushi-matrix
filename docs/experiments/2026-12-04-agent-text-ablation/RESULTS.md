# Agent-text ablation: results

Experimental. This follows [PREREGISTRATION.md](PREREGISTRATION.md) and its
two amendments. Deviations are listed at the end.

## Scorecard

There were 36 replicates: 2 tasks × 3 conditions × 3 replicates, in 2 effort
arms. Each replicate is scored 0-10: ACC 4 + REG 2 + RED 1 + JUDGE 3.

| Arm | Task | A (full) | B (domain-only) | C (minimal root) |
| --- | --- | --- | --- | --- |
| default | T1 #2119 | 10, 10, 8 (med 10) | 8, 10, 10 (med 10) | 8, 10, 10 (med 10) |
| default | T2 #2106 | 8, 8, 8 (med 8) | 8, 8, 8 (med 8) | 8, 8, 8 (med 8) |
| high | T1 #2119 | 10, 10, 10 (med 10) | 10, 10, 10 (med 10) | 10, 10, 10 (med 10) |
| high | T2 #2106 | 10, 10, 10 (med 10) | 10, 10, 10 (med 10) | 10, 10, 10 (med 10) |

Every replicate in every condition passed all acceptance probes (T1 32/32,
T2 7/7), the touched suite and the static gates. Every score below 10 has
the same cause: the agent added no regression test, so it lost RED and the
judge's test point. Stress results, which do not enter the score, were also
identical across conditions: T1 2/4 and T2 1/3 in every replicate.

## Prune decision

| Comparison | default arm Δmed (T1, T2) | high arm Δmed (T1, T2) | Keep? |
| --- | --- | --- | --- |
| A \ B: the task router, process docs, skills, plans, worklogs | 0, 0 | 0, 0 | no |
| B \ C: REPOSITORY_RULES, architecture, policies, state-ownership | 0, 0 | 0, 0 | no |
| A vs C (inconclusive check) | 0, 0 | 0, 0 | not triggered |

Both steps fail the keep criterion in both arms, so the text is deleted:

- **Router.** AGENTS.md is cut to the condition-C content: Essential
  contracts plus Rust builds, 31 lines instead of 82.
- **Files.** 646 files (7.4 MB) are deleted because no code, test, script, CI
  workflow, site build or remaining doc refers to them.
- **Fixtures.** 26 files are still read or cited, so they stay but are
  unrouted. They are listed under "Follow-up" below.

`scripts/check-agents-docs.mjs` no longer requires every `docs/agents` file to
be routed, and its line budget drops from 240 to 60.

## What the agents actually read

- **Default arm.** No replicate opened any agent-facing file beyond the
  auto-loaded AGENTS.md. Runs took 3-7 turns.
- **High arm.** 2 of 18 replicates opened `REPOSITORY_RULES.md`: one in T1 A
  and one in T1 B. All three T2 A replicates grepped agent docs
  (`docs/agents/qa-lanes.md`, `history.md` or a worklog), and one T2 B
  replicate grepped `qa-lanes.md`. None of these changed its score.

The routed docs total 1.34 MB (see [INVENTORY.md](INVENTORY.md)), and
agents almost never reached them. A doc nobody opens cannot change an
outcome. Only AGENTS.md is guaranteed to reach the agent, so it is the only
place where wording matters.

## Leak audit

The audit searched every tool call for absolute paths outside the replicate
and for `../` escapes. It found none. Each `../` resolved inside the
snapshot: either a relative path from `apps/desktop/src/...`, or a literal
`\n` inside a heredoc. The snapshots have no git history and no remote, and
`gh` and the web tools were disabled. The judge saw only diffs with `.md`
files stripped, under shuffled labels.

## Cost

| Item | USD |
| --- | ---: |
| 36 worker runs (sonnet) | 3.67 |
| Blinded judge (opus, 2 calls) | 0.72 |

Per-condition worker cost differed by less than replicate noise. The high
arm cost about 1.5× the default arm, and it was the only arm in which every
agent wrote a regression test.

## Limitations

- **Ceiling.** Both tasks are small, and every condition solved them
  completely. The experiment can show that this text did not help on tasks
  like these. It cannot show that the text never helps a long, cross-layer
  task. A harder task suite would have more power.
- **One worker model, 3 replicates per cell.** A real effect smaller than
  the pre-registered 2-point margin would not be detected.
- **Rust-core task not run.** The Rust-core task was replaced
  (Amendment 1), so `state-machine.md` and `state-ownership.md` were never
  exercised on a Rust-core change.

## Recurring failure → check, not prose

In the default arm, no T2 replicate (0/9) and 2 of 9 T1 replicates added no
regression test. This happened in every condition, even though AGENTS.md
says "Reproduce behavior bugs with a failing headless check before fixing
them" in all three. The prose did not prevent it, and effort did. Following
the protocol, this belongs in a check rather than in more prose. One
candidate is a PR-level CI warning when a `fix` PR changes source under
`apps/`, `crates/` or `scripts/` but no test file. That check changes every
contributor's workflow, so it is proposed here, not built.

## Follow-up: unrouted files kept because something reads them

To delete these, first change each reader to assert on code instead of on
the doc, or drop the comment citation.

| File | Kind | First readers |
| --- | --- | --- |
| `docs/architecture/state-machine.md` | read | `apps/desktop/src/domain/types.ts`, koushi-core/-state `include_str!` contract tests |
| `docs/architecture/overview.md` | read | `TimelineView.tsx`, `coreEvents.ts`, `timelineStore.test.ts` |
| `docs/agents/qa-lanes.md` | read | `headlessAndRealQa.test.ts`, `check-headless-qa-lanes.mjs`, `playwright.config.ts` |
| `docs/agents/environment.md` | read | release and Windows workflows, `linuxGuiQa.test.ts`, SDK check scripts |
| `docs/policies/engineering-rules.md` | read | `build-structure-contract.test.mjs`, `koushi-core/src/runtime.rs` |
| `docs/qa/headless-basic-operations.md` | read | `headlessAndRealQa.test.ts`, `macGuiQa.test.ts` |
| `docs/releases/desktop-release.md` | read | `releaseConfiguration.test.ts`, koushi-release skill |
| `docs/superpowers/plans/2026-06-12-headless-core-runtime-implementation.md` | read | `timelineStore.test.ts` |
| `docs/superpowers/plans/2026-09-01-issue759-ordered-state-transport.md` | read | `desktopApi.contract.test.ts` |
| `docs/README.md`, `docs/help-maintenance.md`, `llms.txt` | read | `scripts/user-help.mjs` (product help, not agent text) |
| `REPOSITORY_RULES.md` | cited | `eslint.config.js`, two boundary checkers, PR template |
| `docs/agents/verification.md` | cited | `ci.yml`, `rust-toolchain.toml` |
| `docs/agents/troubleshooting.md` | cited | an e2e spec, `docs/help/*` |
| `docs/agents/history.md` | cited | `check-agents-docs.mjs` (retired-flag quarantine) |
| `docs/architecture/i18n.md` | cited | `desktop_menu.rs`, `notification_text.rs` |
| `docs/architecture/test-suites.md` | cited | `koushi-core-testkit` support module |
| `docs/development.md` | cited | `README.md`, `check-linux-build-deps.mjs` |
| `docs/upstream/matrix-rust-sdk-feedback.md` | cited | `THIRD_PARTY_NOTICES.md`, `check-retained-reachability.mjs` |
| 3 worklogs, 2 superpowers plan/spec files | cited | one code comment each |
| `docs/superpowers/specs/2026-10-17-project-website-design.md` | linked | `site/README.md` |

## Deviations from the pre-registration

1. **Regrade under a resource cap.** The first 9 grades ran while the host
   was out of memory. To keep grading conditions uniform, all 9 were
   regraded under the same cgroup cap as the other 27: CPU 150%, 4 GB, one
   job at a time, `vitest --maxWorkers=1`. Only one result changed. A
   single T1 suite failure in replicate A1 disappeared, so it was a
   load-induced timeout. The scores above use the capped grades.
2. **Grader patch excludes the `node_modules` symlink.** Previously every
   grade reported `apply_ok=0` because of that symlink. The agents' changes
   applied in full either way, so no score changed.
3. **Router wording.** The tested condition-C router kept unlinked "see the
   issue language policy" fragments. The committed router drops those
   fragments and adds a one-line pointer to the `scripts/check-*.mjs` checks.
   No contract changed.
4. **`docs/security/code-signing-policy.md` stays.** `mkcond.sh` removed it
   in condition C, but it is a public signing policy, not agent text.
5. **The koushi-release skill stays.** It is out of scope per the
   pre-registration. `scripts/check-agent-rules.mjs` now keeps its three
   copies identical.

## Reproduce

[harness/](harness/) holds the snapshot, condition, run, grade, judge, audit,
score and reference-scan scripts. Raw transcripts and replicate trees were
kept outside the repository. They contain no private data, but they are
large.
