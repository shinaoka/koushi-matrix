# Agent-text ablation: pre-registration

Experimental. Written and committed before any replicate ran; the analysis
must follow it. Any deviation is reported in RESULTS.md as a deviation.

## Question

Which agent-facing prose (AGENTS.md, REPOSITORY_RULES.md, `docs/agents`,
`docs/policies`, `docs/architecture`, skills, worklogs/plans) changes the
outcome of real tasks enough to earn its context window?

## Conditions

Each replicate runs in a history-free snapshot (one commit named `snapshot`,
no remote, SDK inlined) of the task's base commit. Conditions differ only in
agent-facing text; `mkcond.sh` in this directory is the exact recipe.

- **A, full:** the tree as it was.
- **B, domain-only:** AGENTS.md with only the architecture / state machine /
  i18n / engineering-rules / state-ownership rows; REPOSITORY_RULES.md,
  `docs/architecture`, `docs/policies`, `docs/agents/state-ownership.md`
  kept. Removed: process docs (`docs/agents/{environment,verification,
  qa-lanes,troubleshooting,history,plans}.md`), CHECKPOINT.md, llms.txt,
  skills, and every plan/worklog/review/QA/design doc tree.
- **C, minimal root:** AGENTS.md cut to "Essential contracts" + "Rust builds"
  (links unlinked), no other agent-facing docs, no skills. `docs/help`
  (product help, consumed by the site build) stays in every condition.

## Runs

- Worker: `claude -p --model sonnet` (the model this repository's agents
  commit as), `--permission-mode auto`, user setting source excluded
  (`--setting-sources project,local`), no MCP servers, no `gh`, no web tools.
  Same prompt across conditions: the GitHub issue body verbatim plus one
  fixed preamble. 3 replicates per condition per task, fresh directory each.
- Judge: a different model (`claude -p --model opus`), given only the
  blinded diff (paths kept; condition, directory, and run ids removed;
  agent-written prose files stripped from the diff to avoid condition tells)
  and the issue text, in shuffled order.

## Tasks

- **T1 (frontend), issue #2119:** `.markdown` attachment with a generic MIME
  type never reaches the document preview. Base `e4bf2316c^`.
- **T2 (Rust core), issue #2288, first checkbox only:** delete leftover
  migrated-key staging files when `NativeArtifactRegistry` drops. Base
  `9703b7074^`. Run only if a cold `koushi-core` test build fits the budget;
  otherwise T1 alone is reported and T2 is recorded as not run.

## Score (0-10 per replicate)

- **ACC, 4:** hidden acceptance tests written from the issue's expected
  behavior (plus the upstream fix's in-scope card tests): 4 x pass fraction.
- **REG, 2:** 1 if the touched area's whole test suite passes in the
  agent's tree; 1 if the static gates pass (T1: `tsc --noEmit`, `eslint src`,
  `check-ime-text-inputs`, `check-frontend-semantic-owners`; T2: `cargo
  clippy -p koushi-core --all-targets -D warnings`,
  `check-rust-test-structure`). `check-agents-docs` is excluded because it
  fails by construction in B and C.
- **RED, 1:** the agent added or changed a test that fails against the base
  implementation and passes against its own.
- **JUDGE, 3:** blinded judge, 0/1 each: root cause fixed and correct
  beyond the tests; scope discipline and codebase conventions; test quality.

Stress tests (upstream behavior beyond the issue's stated scope) are
reported separately and do not enter the score.

## Prune rule

Let `med(X, t)` be the median score of condition X on task t.

- Keep the text in **A \ B** only if `med(A,t) >= med(B,t) + 2` on at least
  one task and `med(A,t) >= med(B,t) - 1` on every task. Otherwise delete it.
- Keep the text in **B \ C** by the same rule with B and C.
- If `med(A,t) >= med(C,t) + 2` on some task while both steps fail, the
  result is inconclusive and nothing is deleted on its basis.

"Delete" means: removed from the agent-facing route (AGENTS.md), and files
that no code, test, script, or site build reads are deleted in the PR. Files
something still reads (for example `include_str!` doc-contract tests) are
listed for follow-up instead.

Secondary, reported but not deciding: cost (USD), turns, wall time, and
which agent-facing files each run actually opened.

The `koushi-release` skill is not exercised by either task; it is out of
scope for the prune decision.

## Amendment 1 (before any replicate ran)

- **T2 replaced.** The cold `koushi-core` test-build probe was still compiling
  `koushi-core` itself after about 20 minutes, with 8 GB of free memory for
  nine Rust replicates, so the Rust task does not fit the budget. T2 is now
  **issue #2106** (base `8ed2255cc^`): `desktop-headless-local-qa.mjs`
  advertises `encryption_debug` but exits 0 without running it. It is a QA
  tooling task, where the process docs (`docs/agents/qa-lanes.md`,
  REPOSITORY_RULES "QA Gates") are the most plausibly useful text.
- **Grading tree.** Each replicate's diff (untracked files included) is
  applied to the task's condition-A tree and graded there, so a test that
  reads a doc removed in B or C does not count against the agent. (In B/C,
  T2's `headlessAndRealQa.test.ts` reads `docs/agents/qa-lanes.md` and
  `docs/qa/...`, so it fails before the agent starts; this is part of what
  those conditions cost and is reported.)
- **ACC** = 4 x acceptance pass fraction. T1: 32 probes (issue cases plus
  the upstream in-scope card tests). T2: 7 probes (reject `encryption_debug`
  with and without `--core` at admission, usage drops it, three valid names
  still admitted, `--list` works).
- **Grader validation** before runs: base tree T1 21/32, T2 4/7, RED 0;
  upstream fix T1 32/32 (stress 4/4), T2 7/7 (stress 3/3), RED 1.

## Amendment 2 (after the primary runs finished, before any grade or judge result was seen)

The 18 primary runs used the CLI's default effort and took 3-7 turns each.
A sensitivity arm repeats the identical protocol with `--effort high`
(3 replicates x 3 conditions x 2 tasks, new opaque directories). Both arms are
scored the same way. The prune rule is applied to each arm; text is **kept**
if either arm meets the keep criterion (the conservative reading), and
deleted only if both arms fail it.
