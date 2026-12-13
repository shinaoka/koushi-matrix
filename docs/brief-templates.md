# Worker and Review Brief Templates

Standard operational rules for worker and reviewer briefs in this repository.
Product, architecture, and verification rules remain in
[REPOSITORY_RULES.md](../REPOSITORY_RULES.md) and
[docs/agents/verification.md](agents/verification.md).

## Worker brief

- Waiting for CI: push, then end the turn. No `gh` wait loops, no
  `--watch`/repeated `gh pr checks|gh run view|gh api .../check-runs` on the
  same PR or commit, no re-checking every few minutes. One gh read per decision
  — fetch the list once with the fields you need and work from that copy. On
  'API rate limit exceeded': stop using gh, say so in the final answer and end
  the turn; never retry.
- CI waiting ends the turn: after pushing, say in the final answer which PR and
  commit wait for CI so the lead wakes you with the result. Never run
  `gh ... --watch`, `gh run watch`, `gh pr checks --watch`, or any `sleep` +
  `gh` loop. Do not start a rerun of a CI job yourself; report it and let the
  lead decide.
- One tool call no longer than ~8 min: run long builds behind `timeout 480 ...`
  or `nohup ... > /tmp/<log> 2>&1 &` plus short `tail` polls. The turn is cut
  after 20 min without streamed output.
- Push the branch as soon as the RED test exists (or after the first commit for
  a docs-only change).
- Set `CARGO_BUILD_JOBS=8 RUST_TEST_THREADS=4` for Cargo builds and tests.
- A fresh slot runs `git submodule update --init vendor/matrix-rust-sdk` before
  Cargo (docs-only changes that run no Cargo commands may skip it).
- Non-blocking findings are fixed on the same branch or get one line of reason
  as a PR comment (no follow-up PR).
- Do not touch release version files (`apps/desktop/package.json`,
  `apps/desktop/src-tauri/Cargo.toml`, `apps/desktop/src-tauri/tauri.conf.json`),
  tag, publish, or change CI workflows unless explicitly tasked.

## Review brief

- Waiting for CI: push, then end the turn. No `gh` wait loops, no
  `--watch`/repeated `gh pr checks|gh run view|gh api .../check-runs` on the
  same PR or commit, no re-checking every few minutes. One gh read per decision
  — fetch the list once with the fields you need and work from that copy. On
  'API rate limit exceeded': stop using gh, say so in the final answer and end
  the turn; never retry. Never run `gh ... --watch`, `gh run watch`,
  `gh pr checks --watch`, or any `sleep` + `gh` loop, and do not start a rerun
  of a CI job yourself; report it and let the lead decide.
- One tool call no longer than ~8 min: run long checks behind `timeout 480 ...`
  or `nohup ... > /tmp/<log> 2>&1 &` plus short `tail` polls. The turn is cut
  after 20 min without streamed output.
- A review verdict is three plain undecorated lines (no bullets, bold, or extra
  text on those lines):

```text
Verdict: APPROVE (<sha>)
Reviewed head: <full 40-hex sha>
Blocking: <n>
```

- Non-blocking findings are fixed on the same branch or get one line of reason
  as a PR comment (no follow-up PR).
