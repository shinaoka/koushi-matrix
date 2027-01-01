#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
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
const UNRELATED_SHA = "729ba9d63e0ace43f751b07dd64fc36399c0d5a3";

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

test("pre-fix run head (ancestor of close commit) does not reopen the closed issue (#2779 shape)", () => {
  // Mirrors issue #2779 / PR #2852: GitHub emitted `referenced` with the merge
  // commit 1 s before `closed` (whose own `commit_id` is null).
  const events = [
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

  const decision = shouldReopenClosedIssue({
    runHeadSha: PRE_FIX_SHA,
    runCreatedAt: "2026-12-30T23:24:00Z",
    runStartedAt: "2026-12-30T23:24:00Z",
    issueClosedAt: "2026-12-31T00:15:36Z",
    events,
    isAncestor: (ancestor, descendant) =>
      ancestor === CLOSE_COMMIT_SHA && descendant === POST_FIX_SHA,
    repo: REPO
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

  const decision = shouldReopenClosedIssue({
    runHeadSha: POST_FIX_SHA,
    runCreatedAt: "2026-12-31T18:00:00Z",
    runStartedAt: "2026-12-31T18:00:00Z",
    issueClosedAt: "2026-12-31T00:15:36Z",
    events,
    isAncestor: (ancestor, descendant) =>
      ancestor === CLOSE_COMMIT_SHA && descendant === POST_FIX_SHA,
    repo: REPO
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
    repo: REPO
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
    repo: REPO
  });
  assert.equal(regressed.reopen, true);
  assert.equal(regressed.reason, "head_contains_close_commit");
});

test("referenced event emitted in the same second after closed is still matched (#2879 shape)", () => {
  const info = extractCloseInfo(
    [
      {
        event: "referenced",
        commit_id: UNRELATED_SHA,
        commit_url: `https://api.github.com/repos/${REPO}/commits/${UNRELATED_SHA}`,
        created_at: "2026-12-31T10:00:00Z"
      },
      {
        event: "closed",
        commit_id: null,
        created_at: "2026-12-31T18:10:53Z"
      },
      {
        event: "referenced",
        commit_id: CLOSE_COMMIT_SHA,
        commit_url: `https://api.github.com/repos/${REPO}/commits/${CLOSE_COMMIT_SHA}`,
        created_at: "2026-12-31T18:10:53Z"
      }
    ],
    { repo: REPO }
  );
  assert.equal(info.closeCommit, CLOSE_COMMIT_SHA);
  assert.equal(info.closeCommitSource, "referenced_event");
});

test("old unrelated referenced commits outside the close window are ignored", () => {
  const info = extractCloseInfo(
    [
      {
        event: "referenced",
        commit_id: UNRELATED_SHA,
        commit_url: `https://api.github.com/repos/${REPO}/commits/${UNRELATED_SHA}`,
        created_at: "2026-12-30T10:00:00Z"
      },
      {
        event: "closed",
        commit_id: null,
        created_at: "2026-12-31T14:20:32Z"
      }
    ],
    { repo: REPO }
  );
  assert.equal(info.closeCommit, null);
  assert.equal(info.closedAt, "2026-12-31T14:20:32Z");
});

test("referenced commits from a fork repository are ignored", () => {
  const info = extractCloseInfo(
    [
      {
        event: "referenced",
        commit_id: UNRELATED_SHA,
        commit_url: `https://api.github.com/repos/someone-else/koushi-matrix/commits/${UNRELATED_SHA}`,
        created_at: "2026-12-31T00:15:35Z"
      },
      {
        event: "closed",
        commit_id: null,
        created_at: "2026-12-31T00:15:36Z"
      }
    ],
    { repo: REPO }
  );
  assert.equal(info.closeCommit, null);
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
    repo: REPO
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
    repo: REPO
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

test("CLI exits 1 for pre-fix head, 0 for post-fix head, and resolves PR merge commit from timeline", () => {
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

    const baseResponses = {
      [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T00:15:36Z" },
      [`repos/${REPO}/issues/2779/events?per_page=100`]: [
        {
          event: "referenced",
          commit_id: closeCommitSha,
          commit_url: `https://api.github.com/repos/${REPO}/commits/${closeCommitSha}`,
          created_at: "2026-12-31T00:15:35Z"
        },
        { event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }
      ],
      [`repos/${REPO}/actions/runs/52861493016`]: {
        created_at: "2026-12-30T23:24:00Z",
        run_started_at: "2026-12-30T23:24:00Z"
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
      baseResponses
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
      baseResponses
    );
    assert.equal(postFixResult.status, 0, postFixResult.stderr);
    assert.match(postFixResult.stdout, /reopen=true reason=head_contains_close_commit/);

    // PR closed issue via PR body only (no `referenced` event), re-run of pre-fix SHA ->
    // timeline lookup finds the merged PR's merge_commit_sha and blocks reopen.
    const timelineResult = runCli(
      [
        `--repo=${REPO}`,
        "--issue=2779",
        `--head-sha=${preFixSha}`,
        "--run-created-at=2026-12-31T02:00:00Z",
        "--run-started-at=2026-12-31T02:00:00Z"
      ],
      {
        [`repos/${REPO}/issues/2779`]: { closed_at: "2026-12-31T00:15:36Z" },
        [`repos/${REPO}/issues/2779/events?per_page=100`]: [
          { event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }
        ],
        [`repos/${REPO}/issues/2779/timeline?per_page=100`]: [
          {
            event: "cross-referenced",
            source: {
              type: "issue",
              issue: {
                number: 2852,
                repository: { full_name: REPO },
                pull_request: { merged_at: "2026-12-31T00:15:34Z" }
              }
            }
          },
          { event: "closed", commit_id: null, created_at: "2026-12-31T00:15:36Z" }
        ],
        [`repos/${REPO}/pulls/2852`]: { merge_commit_sha: closeCommitSha }
      }
    );
    assert.equal(timelineResult.status, 1, timelineResult.stderr);
    assert.match(timelineResult.stdout, /reopen=false reason=head_missing_close_commit/);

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
