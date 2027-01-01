#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  bodyClosesIssue,
  effectiveRunStartMs,
  extractCloseInfo,
  isGitAncestor,
  parseJsonLines,
  shouldReopenClosedIssue
} from "./nightly-qa-reopen-guard.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const scriptPath = join(repoRoot, "scripts", "nightly-qa-reopen-guard.mjs");
const nightlyQaWorkflowPath = join(repoRoot, ".github", "workflows", "nightly-qa.yml");

const REPO = "shinaoka/koushi-matrix";
const PRE_FIX_SHA = "102ee397f36c65b672c8c3995b186322572e43f9";
const CLOSE_COMMIT_SHA = "09371482e27a460331c09a1f78a7c3e8a2512325";
const POST_FIX_SHA = "decfed3d7a5113faebcf606aaf67fa892ce09672";

function initTempGitRepo() {
  const dir = mkdtempSync(join(tmpdir(), "nightly-qa-reopen-guard-"));
  const git = (...args) => {
    const res = spawnSync("git", args, {
      cwd: dir,
      encoding: "utf8",
      env: {
        ...process.env,
        GIT_AUTHOR_NAME: "Test",
        GIT_AUTHOR_EMAIL: "test@example.invalid",
        GIT_COMMITTER_NAME: "Test",
        GIT_COMMITTER_EMAIL: "test@example.invalid"
      }
    });
    assert.equal(res.status, 0, `git ${args.join(" ")} failed: ${res.stderr}`);
    return res.stdout.trim();
  };
  git("init", "-b", "main");
  writeFileSync(join(dir, "file.txt"), "pre-fix\n");
  git("add", "file.txt");
  git("commit", "-m", "pre-fix commit");
  const preFixSha = git("rev-parse", "HEAD");

  writeFileSync(join(dir, "file.txt"), "fix\n");
  git("add", "file.txt");
  git("commit", "-m", "fix commit (#2779)");
  const closeCommitSha = git("rev-parse", "HEAD");

  writeFileSync(join(dir, "file.txt"), "post-fix\n");
  git("add", "file.txt");
  git("commit", "-m", "post-fix commit");
  const postFixSha = git("rev-parse", "HEAD");

  return { dir, preFixSha, closeCommitSha, postFixSha };
}

function createFakeGh(binDir, responses) {
  const responsesPath = join(binDir, "gh-responses.json");
  writeFileSync(responsesPath, JSON.stringify(responses));
  const ghPath = join(binDir, "gh");
  writeFileSync(
    ghPath,
    `#!${process.execPath}
import { readFileSync } from "node:fs";
const responses = JSON.parse(readFileSync(${JSON.stringify(responsesPath)}, "utf8"));
const args = process.argv.slice(2);
const endpoint = args[args.length - 1];
if (!(endpoint in responses)) {
  process.stderr.write("unexpected gh api endpoint: " + endpoint + "\\n");
  process.exit(1);
}
const payload = responses[endpoint];
if (args.includes("--jq") && Array.isArray(payload)) {
  process.stdout.write(payload.map((item) => JSON.stringify(item)).join("\\n") + (payload.length ? "\\n" : ""));
} else {
  process.stdout.write(JSON.stringify(payload));
}
`
  );
  chmodSync(ghPath, 0o755);
}

function workflowJobSource(workflow, jobName) {
  const startMarker = `\n  ${jobName}:\n`;
  const start = workflow.indexOf(startMarker);
  assert.ok(start >= 0, `expected workflow job ${jobName}`);
  const remainder = workflow.slice(start + startMarker.length);
  const nextJob = /\n  [a-z0-9_-]+:\n/i.exec(remainder);
  const end = nextJob ? start + startMarker.length + nextJob.index : workflow.length;
  return workflow.slice(start, end);
}

function crossReferencedPr({
  number,
  mergedAt,
  body,
  repo = REPO,
  defaultBranch = "main"
}) {
  return {
    event: "cross-referenced",
    source: {
      type: "issue",
      issue: {
        number,
        body,
        repository: {
          full_name: repo,
          default_branch: defaultBranch
        },
        pull_request: {
          merged_at: mergedAt
        }
      }
    }
  };
}

test("bodyClosesIssue matches GitHub closing keywords and ignores references or code spans", () => {
  assert.equal(bodyClosesIssue("Closes #2779", 2779, REPO), true);
  assert.equal(bodyClosesIssue("fixes: shinaoka/koushi-matrix#2779\n", 2779, REPO), true);
  assert.equal(
    bodyClosesIssue("Resolves https://github.com/shinaoka/koushi-matrix/issues/2779.", 2779, REPO),
    true
  );
  assert.equal(bodyClosesIssue("Refs #2779", 2779, REPO), false);
  assert.equal(bodyClosesIssue("Closes #27790", 2779, REPO), false);
  assert.equal(bodyClosesIssue("Closes other/repo#2779", 2779, REPO), false);
  assert.equal(bodyClosesIssue("Explains `Closes #2779` in docs", 2779, REPO), false);
  assert.equal(bodyClosesIssue("```\nCloses #2779\n```", 2779, REPO), false);
  assert.equal(bodyClosesIssue("Unfixed #2779", 2779, REPO), false);
});

test("pre-fix run head (ancestor of close commit) does not reopen the closed issue (#2779 shape)", () => {
  const events = [
    crossReferencedPr({
      number: 2852,
      mergedAt: "2026-12-31T00:15:34Z",
      body: `Closes ${REPO}#2779\n\nFix timeline_stress predicate.`
    }),
    {
      event: "referenced",
      commit_id: CLOSE_COMMIT_SHA,
      commit_url: `https://api.github.com/repos/${REPO}/commits/${CLOSE_COMMIT_SHA}`,
      created_at: "2026-12-31T00:15:35Z"
    },
    {
      event: "closed",
      commit_id: null,
      created_at: "2026-12-31T00:15:36Z"
    }
  ];

  const info = extractCloseInfo(events, { repo: REPO, issueNumber: 2779 });
  assert.equal(info.closeCommit, null);
  assert.equal(info.closingPrNumber, 2852);
  assert.equal(info.closingPrDefaultBranch, "main");

  const decision = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-30T23:24:00Z",
    runStartedAt: "2026-12-30T23:24:00Z",
    issueClosedAt: "2026-12-31T00:15:36Z",
    events,
    closingCommitSha: CLOSE_COMMIT_SHA,
    isAncestor: (ancestor, descendant) =>
      ancestor === CLOSE_COMMIT_SHA && descendant === POST_FIX_SHA,
    repo: REPO,
    issueNumber: 2779
  });

  assert.deepEqual(decision, {
    reopen: false,
    reason: "head_missing_close_commit",
    closeCommit: CLOSE_COMMIT_SHA,
    closedAt: "2026-12-31T00:15:36Z"
  });
});

test("post-fix run head containing the close commit reopens a still-failing issue", () => {
  const events = [
    crossReferencedPr({
      number: 2852,
      mergedAt: "2026-12-31T00:15:34Z",
      body: `Closes ${REPO}#2779`
    }),
    {
      event: "closed",
      commit_id: null,
      created_at: "2026-12-31T00:15:36Z"
    }
  ];

  const decision = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "2026-12-31T18:00:00Z",
    runStartedAt: "2026-12-31T18:00:00Z",
    issueClosedAt: "2026-12-31T00:15:36Z",
    events,
    closingCommitSha: CLOSE_COMMIT_SHA,
    isAncestor: (ancestor, descendant) =>
      ancestor === CLOSE_COMMIT_SHA && descendant === POST_FIX_SHA,
    repo: REPO,
    issueNumber: 2779
  });

  assert.deepEqual(decision, {
    reopen: true,
    reason: "head_contains_close_commit",
    closeCommit: CLOSE_COMMIT_SHA,
    closedAt: "2026-12-31T00:15:36Z"
  });
});

test("direct commit_id on the closed event takes precedence and gates reopen", () => {
  const events = [
    {
      event: "closed",
      commit_id: CLOSE_COMMIT_SHA,
      created_at: "2026-12-31T00:15:36Z"
    }
  ];

  const stale = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-31T02:00:00Z",
    runStartedAt: "2026-12-31T02:00:00Z",
    events,
    isAncestor: () => false,
    repo: REPO,
    issueNumber: 2779
  });
  assert.equal(stale.reopen, false);
  assert.equal(stale.reason, "head_missing_close_commit");
  assert.equal(stale.closeCommit, CLOSE_COMMIT_SHA);

  const regressed = shouldReopenClosedIssue({
    runHeadSha: CLOSE_COMMIT_SHA,
    runCreatedAt: "2026-12-31T00:15:35Z",
    runStartedAt: "2026-12-31T00:15:35Z",
    events,
    isAncestor: (ancestor, descendant) => ancestor === descendant,
    repo: REPO,
    issueNumber: 2779
  });
  assert.equal(regressed.reopen, true);
  assert.equal(regressed.reason, "head_contains_close_commit");
});

test("bare referenced commit within 60 s of a manual close does not override the timestamp check", () => {
  // Commit merely mentions #2779, run starts on that commit, then someone
  // manually closes #2779 within 60 s -> must NOT reopen.
  const events = [
    {
      event: "referenced",
      commit_id: PRE_FIX_SHA,
      commit_url: `https://api.github.com/repos/${REPO}/commits/${PRE_FIX_SHA}`,
      created_at: "2026-12-31T10:00:00Z"
    },
    {
      event: "closed",
      commit_id: null,
      created_at: "2026-12-31T10:00:30Z"
    }
  ];

  const info = extractCloseInfo(events, { repo: REPO, issueNumber: 2779 });
  assert.equal(info.closeCommit, null);
  assert.equal(info.closingPrNumber, null);

  const decision = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-31T10:00:05Z",
    runStartedAt: "2026-12-31T10:00:05Z",
    events,
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(decision, {
    reopen: false,
    reason: "closed_after_run_started",
    closeCommit: null,
    closedAt: "2026-12-31T10:00:30Z"
  });
});

test("cross-referenced PRs that merely mention the issue, come from forks, or predate a reopen are ignored", () => {
  // Merged PR whose body only references the issue (`Refs #2779`), not closes it.
  const refOnlyInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2850,
        mergedAt: "2026-12-31T10:00:00Z",
        body: "Refs #2779"
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:20Z" }
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(refOnlyInfo.closingPrNumber, null);

  // Fork repository PR is ignored.
  const forkInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2851,
        mergedAt: "2026-12-31T10:00:00Z",
        body: `Closes ${REPO}#2779`,
        repo: "someone-else/koushi-matrix"
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:02Z" }
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(forkInfo.closingPrNumber, null);

  // Closing PR merged before an intermediate `reopened` event cannot be
  // attributed to a later manual close, even within 60 s.
  const reopenedThenManualInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2852,
        mergedAt: "2026-12-31T10:00:00Z",
        body: `Closes ${REPO}#2779`
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:02Z" },
      { event: "reopened", commit_id: null, created_at: "2026-12-31T10:00:20Z" },
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:40Z" }
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(reopenedThenManualInfo.closingPrNumber, null);
  assert.equal(reopenedThenManualInfo.closedAt, "2026-12-31T10:00:40Z");

  // Old closing PR outside the close window is ignored.
  const stalePrInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2852,
        mergedAt: "2026-12-31T00:15:34Z",
        body: `Closes ${REPO}#2779`
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T14:20:32Z" }
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(stalePrInfo.closingPrNumber, null);
});

test("PR merged after a manual close is not attributed as the closing PR", () => {
  // Issue manually closed at 10:00:00, PR with `Closes #2779` merges at
  // 10:00:30: the later merge could not have caused the manual close.
  const postCloseEvents = [
    { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:00Z" },
    crossReferencedPr({
      number: 2854,
      mergedAt: "2026-12-31T10:00:30Z",
      body: `Closes ${REPO}#2779`
    })
  ];
  const postCloseInfo = extractCloseInfo(postCloseEvents, { repo: REPO, issueNumber: 2779 });
  assert.equal(postCloseInfo.closingPrNumber, null);
  assert.equal(postCloseInfo.closeCommit, null);

  // Failing run started at 10:00:10 (after the manual close, before the later
  // PR merge) must be allowed to reopen even though its checkout lacks PR #2854.
  const decision = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-31T10:00:10Z",
    runStartedAt: "2026-12-31T10:00:10Z",
    issueClosedAt: "2026-12-31T10:00:00Z",
    events: postCloseEvents,
    isAncestor: () => false,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(decision, {
    reopen: true,
    reason: "closed_before_run_started",
    closeCommit: null,
    closedAt: "2026-12-31T10:00:00Z"
  });

  // Boundary: PR merged at the exact close second is accepted, whereas a PR
  // merged 1 s after is rejected (and does not beat an earlier closing PR).
  const sameSecondInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2855,
        mergedAt: "2026-12-31T10:00:00Z",
        body: `Closes ${REPO}#2779`
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:00Z" }
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(sameSecondInfo.closingPrNumber, 2855);

  const precedingBeatsCloserLaterInfo = extractCloseInfo(
    [
      crossReferencedPr({
        number: 2856,
        mergedAt: "2026-12-31T09:59:50Z",
        body: `Closes ${REPO}#2779`
      }),
      { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:00Z" },
      crossReferencedPr({
        number: 2857,
        mergedAt: "2026-12-31T10:00:01Z",
        body: `Closes ${REPO}#2779`
      })
    ],
    { repo: REPO, issueNumber: 2779 }
  );
  assert.equal(precedingBeatsCloserLaterInfo.closingPrNumber, 2856);
});

test("without a closing commit, missing or invalid close or run start times fail closed", () => {
  // Missing close timestamp.
  const missingClosedAt = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "2026-12-31T18:00:00Z",
    runStartedAt: "2026-12-31T18:00:00Z",
    issueClosedAt: null,
    events: [{ event: "closed", commit_id: null, created_at: null }],
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(missingClosedAt, {
    reopen: false,
    reason: "unknown_closed_at",
    closeCommit: null,
    closedAt: null
  });

  // Invalid close timestamp.
  const invalidClosedAt = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "2026-12-31T18:00:00Z",
    runStartedAt: "2026-12-31T18:00:00Z",
    issueClosedAt: "not-a-timestamp",
    events: [],
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(invalidClosedAt, {
    reopen: false,
    reason: "unknown_closed_at",
    closeCommit: null,
    closedAt: "not-a-timestamp"
  });

  // Missing run start timestamps.
  const missingRunStart = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    events: [{ event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }],
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(missingRunStart, {
    reopen: false,
    reason: "unknown_run_start",
    closeCommit: null,
    closedAt: "2026-12-31T00:15:36Z"
  });

  // Invalid run start timestamps.
  const invalidRunStart = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "not-a-date",
    runStartedAt: "",
    events: [{ event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }],
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(invalidRunStart, {
    reopen: false,
    reason: "unknown_run_start",
    closeCommit: null,
    closedAt: "2026-12-31T00:15:36Z"
  });
});

test("without a closing commit, close timestamp vs run start time gates reopen", () => {
  const events = [{ event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }];

  // Run started before the manual/pass-streak close -> do not reopen.
  const stale = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-30T23:24:00Z",
    runStartedAt: "2026-12-31T02:00:00Z",
    events,
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(stale, {
    reopen: false,
    reason: "closed_after_run_started",
    closeCommit: null,
    closedAt: "2026-12-31T00:15:36Z"
  });
  assert.equal(
    effectiveRunStartMs({
      createdAt: "2026-12-30T23:24:00Z",
      runStartedAt: "2026-12-31T02:00:00Z"
    }),
    Date.parse("2026-12-30T23:24:00Z")
  );

  // Next nightly run started after the close -> reopen.
  const fresh = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "2026-12-31T18:00:00Z",
    runStartedAt: "2026-12-31T18:00:00Z",
    events,
    isAncestor: () => true,
    repo: REPO,
    issueNumber: 2779
  });
  assert.deepEqual(fresh, {
    reopen: true,
    reason: "closed_before_run_started",
    closeCommit: null,
    closedAt: "2026-12-31T00:15:36Z"
  });
});

test("isGitAncestor verifies ancestry against a real git history and handles unfetched commits", () => {
  const { dir, preFixSha, closeCommitSha, postFixSha } = initTempGitRepo();
  try {
    assert.equal(isGitAncestor(closeCommitSha, preFixSha, { cwd: dir }), false);
    assert.equal(isGitAncestor(closeCommitSha, closeCommitSha, { cwd: dir }), true);
    assert.equal(isGitAncestor(closeCommitSha, postFixSha, { cwd: dir }), true);
    // A closing commit merged after checkout is absent from the local git db.
    assert.equal(
      isGitAncestor("ffffffffffffffffffffffffffffffffffffffff", preFixSha, { cwd: dir }),
      false
    );
    assert.throws(() =>
      isGitAncestor(closeCommitSha, "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", { cwd: dir })
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("CLI resolves closing PR before timestamp fallback, guards stale heads, and rejects bare references", () => {
  const { dir, preFixSha, closeCommitSha, postFixSha } = initTempGitRepo();
  const binDir = mkdtempSync(join(tmpdir(), "nightly-qa-reopen-gh-"));
  try {
    const runCli = (args, responses) => {
      createFakeGh(binDir, responses);
      return spawnSync(process.execPath, [scriptPath, ...args], {
        cwd: dir,
        encoding: "utf8",
        env: {
          ...process.env,
          PATH: `${binDir}:${process.env.PATH ?? ""}`
        }
      });
    };

    const prClosedResponses = {
      [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T00:15:36Z" },
      [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
        crossReferencedPr({
          number: 2852,
          mergedAt: "2026-12-31T00:15:34Z",
          body: `Closes ${REPO}#2779`
        }),
        { event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }
      ],
      [`repos/${REPO}/pulls/2852`]: {
        merge_commit_sha: closeCommitSha,
        base: { ref: "main" }
      }
    };

    // Run whose head is an ancestor of the close commit -> exit 1 (no reopen).
    const preFixResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${preFixSha}`,
        "--run-id=52861493016"
      ],
      prClosedResponses
    );
    assert.equal(preFixResult.status, 1, preFixResult.stderr);
    assert.match(preFixResult.stdout, /reopen=false reason=head_missing_close_commit/);

    // Run whose head contains the close commit -> exit 0 (reopen as before).
    const postFixResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${postFixSha}`,
        "--run-id=52861493016"
      ],
      prClosedResponses
    );
    assert.equal(postFixResult.status, 0, postFixResult.stderr);
    assert.match(postFixResult.stdout, /reopen=true reason=head_contains_close_commit/);

    // Run starts on the squash-merge commit BEFORE GitHub records `closed`
    // (closing PR is only in `/timeline`, `closed.commit_id` is null):
    // must resolve the closing commit before applying the timestamp fallback
    // and allow reopening (exit 0).
    const raceResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${closeCommitSha}`,
        "--run-created-at=2026-12-31T00:15:35Z",
        "--run-started-at=2026-12-31T00:15:35Z"
      ],
      prClosedResponses
    );
    assert.equal(raceResult.status, 0, raceResult.stderr);
    assert.match(raceResult.stdout, /reopen=true reason=head_contains_close_commit/);

    // Run starts on a commit that merely mentions the issue (`referenced` event),
    // then someone manually closes the issue within 60 s -> must NOT reopen
    // (bare `referenced` event must not override the manual-close timestamp check).
    const manualCloseAfterRefResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${preFixSha}`,
        "--run-id=52861493099"
      ],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T10:00:30Z" },
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
          {
            event: "referenced",
            commit_id: preFixSha,
            commit_url: `https://api.github.com/repos/${REPO}/commits/${preFixSha}`,
            created_at: "2026-12-31T10:00:00Z"
          },
          { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:30Z" }
        ],
        [`repos/${REPO}/actions/runs/52861493099`]: {
          created_at: "2026-12-31T10:00:05Z",
          run_started_at: "2026-12-31T10:00:05Z"
        }
      }
    );
    assert.equal(manualCloseAfterRefResult.status, 1, manualCloseAfterRefResult.stderr);
    assert.match(manualCloseAfterRefResult.stdout, /reopen=false reason=closed_after_run_started/);

    // PR with `Closes #2779` merged into a non-default branch does not auto-close
    // the issue, so a subsequent manual close falls back to the timestamp check.
    const nonDefaultBranchResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${closeCommitSha}`,
        "--run-created-at=2026-12-31T10:00:05Z",
        "--run-started-at=2026-12-31T10:00:05Z"
      ],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T10:00:30Z" },
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
          crossReferencedPr({
            number: 2853,
            mergedAt: "2026-12-31T10:00:00Z",
            body: `Closes ${REPO}#2779`,
            defaultBranch: "main"
          }),
          { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:30Z" }
        ],
        [`repos/${REPO}/pulls/2853`]: {
          merge_commit_sha: closeCommitSha,
          base: { ref: "experimental" }
        }
      }
    );
    assert.equal(nonDefaultBranchResult.status, 1, nonDefaultBranchResult.stderr);
    assert.match(nonDefaultBranchResult.stdout, /reopen=false reason=closed_after_run_started/);

    // Manual close at 10:00:00 followed by a PR saying `Closes #2779` merging
    // at 10:00:30: a failing run started at 10:00:10 on `preFixSha` must be
    // allowed to reopen (PR merged after close is rejected and not fetched).
    const postClosePrResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${preFixSha}`,
        "--run-id=52861493100"
      ],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T10:00:00Z" },
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
          { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:00Z" },
          crossReferencedPr({
            number: 2854,
            mergedAt: "2026-12-31T10:00:30Z",
            body: `Closes ${REPO}#2779`
          })
        ],
        [`repos/${REPO}/actions/runs/52861493100`]: {
          created_at: "2026-12-31T10:00:10Z",
          run_started_at: "2026-12-31T10:00:10Z"
        }
      }
    );
    assert.equal(postClosePrResult.status, 0, postClosePrResult.stderr);
    assert.match(postClosePrResult.stdout, /reopen=true reason=closed_before_run_started/);

    // Missing close timestamp with no closing commit -> exit 1 (fail closed).
    const missingCloseTimeResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${postFixSha}`,
        "--run-created-at=2026-12-31T18:00:00Z"
      ],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: null },
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: []
      }
    );
    assert.equal(missingCloseTimeResult.status, 1, missingCloseTimeResult.stderr);
    assert.match(missingCloseTimeResult.stdout, /reopen=false reason=unknown_closed_at/);

    // Missing run start time with no closing commit -> exit 1 (fail closed).
    const missingRunStartResult = runCli(
      [`--repo=${REPO}`, "--issue=2779", `--head-sha=${postFixSha}`],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T10:00:00Z" },
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
          { event: "closed", commit_id: null, created_at: "2026-12-31T10:00:00Z" }
        ]
      }
    );
    assert.equal(missingRunStartResult.status, 1, missingRunStartResult.stderr);
    assert.match(missingRunStartResult.stdout, /reopen=false reason=unknown_run_start/);

    // Invalid CLI invocation -> exit 2.
    const badArgs = runCli(["--repo=invalid"], {});
    assert.equal(badArgs.status, 2);
    assert.match(badArgs.stderr, /usage:/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
    rmSync(binDir, { recursive: true, force: true });
  }
});

test("parseJsonLines handles empty, multi-line NDJSON, and single JSON array outputs", () => {
  assert.deepEqual(parseJsonLines(""), []);
  assert.deepEqual(parseJsonLines('{"event":"referenced"}\n{"event":"closed"}\n'), [
    { event: "referenced" },
    { event: "closed" }
  ]);
  assert.deepEqual(parseJsonLines('[{"event":"closed"}]'), [{ event: "closed" }]);
});

test("nightly-qa workflow guards every closed-issue reopen with nightly-qa-reopen-guard.mjs", () => {
  const workflow = readFileSync(nightlyQaWorkflowPath, "utf8");
  assert.match(workflow, /permissions:\s*\n(?:\s+[a-z-]+:\s+[a-z]+\n)*\s+actions:\s+read\b/);

  for (const jobName of ["aggregate", "focused"]) {
    const job = workflowJobSource(workflow, jobName);
    assert.match(job, /fetch-depth:\s*0\b/, `${jobName} must fetch full history`);
    const guardIdx = job.indexOf("scripts/nightly-qa-reopen-guard.mjs");
    const reopenIdx = job.indexOf("gh issue reopen");
    assert.ok(guardIdx >= 0, `${jobName} must invoke scripts/nightly-qa-reopen-guard.mjs`);
    assert.ok(reopenIdx > guardIdx, `${jobName} must guard gh issue reopen before running it`);
    assert.match(job, /HEAD_SHA:\s*\$\{\{\s*github\.sha\s*\}\}/, `${jobName} must pass HEAD_SHA`);
    assert.match(job, /RUN_ID:\s*\$\{\{\s*github\.run_id\s*\}\}/, `${jobName} must pass RUN_ID`);
    assert.doesNotMatch(
      job,
      /does not include the fix that closed it/,
      `${jobName} skip message must not claim a missing fix when closed_after_run_started caused the skip`
    );
    assert.match(
      job,
      /Skipping reopen of #\$\{number\}: \$\{guard_output:-/,
      `${jobName} must report the guard output/reason when skipping reopen`
    );
  }

  // The focused job runs inside a `while read` loop fed by jq, so the guard
  // invocation must redirect stdin from /dev/null.
  const focusedJob = workflowJobSource(workflow, "focused");
  assert.match(
    focusedJob,
    /scripts\/nightly-qa-reopen-guard\.mjs[\s\S]*?<\/dev\/null/,
    "focused job must redirect stdin from /dev/null for the reopen guard"
  );
});
