# Worker and Review Brief Templates

Standard operational rules for worker and reviewer briefs in this repository.
Product, architecture, and verification rules remain in
[REPOSITORY_RULES.md](../REPOSITORY_RULES.md) and
[docs/agents/verification.md](agents/verification.md).

## Worker brief

- Waiting for CI: push, then end the turn, stating in the final answer which PR
  and commit wait for CI so the lead wakes you with the result. Make at most one
  CI status read per turn (no `gh` wait loops, no re-checking every few minutes,
  no repeated `gh pr checks`, `gh run view`, or `gh api .../check-runs` on the
  same PR or commit, and never `gh ... --watch`, `gh run watch`,
  `gh pr checks --watch`, or any `sleep` + `gh` loop). Use one `gh` read per
  decision — fetch the list once with the fields you need and work from that
  copy. Do not start a rerun of a CI job yourself; report it and let the lead
  decide. On `'API rate limit exceeded'`: stop using `gh`, say so in the final
  answer, and end the turn; never retry.
- One tool call no longer than ~8 min: run long builds behind `timeout 480 ...`
  or `nohup ... > /tmp/<log> 2>&1 &` plus short `tail` polls. The turn is cut
  after 20 min without streamed output.
- Push the branch as soon as the RED test exists (or after the first commit for
  a docs-only change).
- Set `CARGO_BUILD_JOBS=8 RUST_TEST_THREADS=4` for Cargo builds and tests.
- A fresh slot runs `git submodule update --init vendor/matrix-rust-sdk` before
  Cargo (docs-only changes that run no Cargo commands may skip it).
- Non-blocking findings are fixed on the same branch or get one line of reason
  each as a PR comment; no follow-up PR. If the worker cannot post to GitHub,
  it gives the reasons in the final answer and the lead must record them on the PR.
- Never touch release version files (`apps/desktop/package.json`,
  `apps/desktop/src-tauri/Cargo.toml`, `apps/desktop/src-tauri/tauri.conf.json`),
  tag, or publish except with the repository owner's explicit approval — a brief
  alone never authorises them. Do not change CI workflows unless explicitly
  tasked.

## Review brief

- Waiting for CI: read the CI state once (at most one CI status read per turn);
  if CI is pending, say so in the final answer, end the turn, and hand any
  further CI wait back to the lead (reviewers do not push). No `gh` wait loops,
  no re-checking every few minutes, no repeated `gh pr checks`, `gh run view`,
  or `gh api .../check-runs` on the same PR or commit, and never
  `gh ... --watch`, `gh run watch`, `gh pr checks --watch`, or any `sleep` +
  `gh` loop. Use one `gh` read per decision — fetch the list once with the
  fields you need and work from that copy. Do not start a rerun of a CI job
  yourself; report it and let the lead decide. On `'API rate limit exceeded'`:
  stop using `gh`, say so in the final answer, and end the turn; never retry.
- One tool call no longer than ~8 min: run long checks behind `timeout 480 ...`
  or `nohup ... > /tmp/<log> 2>&1 &` plus short `tail` polls. The turn is cut
  after 20 min without streamed output.
- Set `CARGO_BUILD_JOBS=8 RUST_TEST_THREADS=4` for Cargo builds and tests.
- A fresh slot runs `git submodule update --init vendor/matrix-rust-sdk` before
  Cargo (docs-only reviews that run no Cargo commands may skip it).
- A review verdict is three plain undecorated lines (no bullets, bold, or extra
  text on those lines), using `APPROVE`, `CHANGES_REQUESTED`, or `REJECT`:

```text
Verdict: APPROVE (<short-sha>)
Reviewed head: <full 40-hex sha>
Blocking: <n>
```

- Reviewers do not edit the branch: report non-blocking findings in the final
  answer (or as a PR comment if the brief allows). The worker fixes them on the
  same branch or records one line of reason each as a PR comment; no follow-up
  PR. If the worker cannot post to GitHub, it gives the reasons in the final
  answer and the lead must record them on the PR. After a same-branch fix changes
  the head, a fresh verdict bound to the new head SHA is required before merge;
  the earlier approval does not cover the changed content.
