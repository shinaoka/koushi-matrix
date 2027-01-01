#!/usr/bin/env node
// Decide whether a failing nightly QA run should reopen a closed `nightly-qa`
// issue (#2880).
//
// A nightly run can start on a pre-fix commit and finish after a fix has
// already merged and closed the issue. Reopening in that case makes a fixed
// issue look regressed. This guard allows reopening only when:
//   1. If a closing commit can be identified (from the latest `closed` event's
//      `commit_id`, a same-repo `referenced` commit within 60 s of the close,
//      or a cross-referenced PR merged within 60 s of the close), the run's
//      checked-out head contains that commit (`git merge-base --is-ancestor`).
//   2. Otherwise (manual close or pass-streak closure with no closing commit),
//      the issue was already closed when the run started (`closed_at` <=
//      earliest of the run's `created_at` and `run_started_at`).
//
// Usage:
//   node scripts/nightly-qa-reopen-guard.mjs --repo=<owner/repo> \
//     --issue=<number> --head-sha=<sha> [--run-id=<id>] \
//     [--run-created-at=<iso>] [--run-started-at=<iso>]
//
// Exit codes:
//   0  reopen allowed (true recurrence on a post-close checkout)
//   1  skip reopen (stale pre-fix / pre-close checkout)
//   2  usage or runtime error

import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const CLOSE_COMMIT_WINDOW_MS = 60_000;
const SHA_PATTERN = /^[0-9a-f]{7,40}$/i;
const REPO_PATTERN = /^[^/\s]+\/[^/\s]+$/;

function optionValue(name, argv = process.argv.slice(2)) {
  const prefix = `${name}=`;
  return argv.find((arg) => arg.startsWith(prefix))?.slice(prefix.length);
}

export function parseTimestampMs(value) {
  if (typeof value !== "string" || value.trim() === "") return undefined;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : undefined;
}

// The earliest valid timestamp associated with the run. Using the minimum of
// `created_at` and `run_started_at` ensures a re-run of an earlier checkout
// does not appear newer than an issue closed after the run was created.
export function effectiveRunStartMs({ createdAt, runStartedAt } = {}) {
  const timestamps = [parseTimestampMs(createdAt), parseTimestampMs(runStartedAt)].filter(
    (ms) => ms !== undefined
  );
  return timestamps.length === 0 ? undefined : Math.min(...timestamps);
}

function commitBelongsToRepo(commitUrl, repo) {
  if (!repo || typeof commitUrl !== "string" || commitUrl.trim() === "") return true;
  return commitUrl.toLowerCase().includes(`/repos/${repo.toLowerCase()}/commits/`);
}

function prBelongsToRepo(event, repo) {
  if (!repo) return true;
  const fullName = event?.source?.issue?.repository?.full_name;
  if (typeof fullName !== "string" || fullName.trim() === "") return true;
  return fullName.toLowerCase() === repo.toLowerCase();
}

function closestWithinWindow(candidates, targetMs, windowMs) {
  let best = null;
  for (const candidate of candidates) {
    const delta = Math.abs(candidate.ms - targetMs);
    if (delta > windowMs) continue;
    if (
      best === null ||
      delta < best.delta ||
      (delta === best.delta && candidate.ms >= best.ms)
    ) {
      best = { ...candidate, delta };
    }
  }
  return best;
}

// Extract the latest close event's timestamp and closing commit (if any) from
// GitHub REST `/issues/{n}/events` or `/issues/{n}/timeline` records.
//
// When a PR with `Closes #N` in its body squash-merges into `main`, GitHub
// commonly sets `commit_id: null` on the `closed` event and emits a paired
// `referenced` event with `commit_id` within ~1 s (either just before or right
// after `closed`), and/or a `cross-referenced` PR whose `merged_at` matches.
export function extractCloseInfo(events, { closedAt, repo } = {}) {
  const list = Array.isArray(events) ? events : [];
  let lastClosed = null;
  for (const event of list) {
    if (event?.event === "closed") lastClosed = event;
  }

  const effectiveClosedAt = lastClosed?.created_at ?? closedAt ?? null;
  const closedMs = parseTimestampMs(effectiveClosedAt);

  if (typeof lastClosed?.commit_id === "string" && SHA_PATTERN.test(lastClosed.commit_id)) {
    return {
      closedAt: effectiveClosedAt,
      closeCommit: lastClosed.commit_id,
      closeCommitSource: "closed_event",
      closingPrNumber: null
    };
  }

  if (closedMs !== undefined) {
    const referencedCandidates = [];
    for (const event of list) {
      if (event?.event !== "referenced") continue;
      if (typeof event.commit_id !== "string" || !SHA_PATTERN.test(event.commit_id)) continue;
      if (!commitBelongsToRepo(event.commit_url, repo)) continue;
      const ms = parseTimestampMs(event.created_at);
      if (ms === undefined) continue;
      referencedCandidates.push({ commitId: event.commit_id, ms });
    }
    const bestRef = closestWithinWindow(referencedCandidates, closedMs, CLOSE_COMMIT_WINDOW_MS);
    if (bestRef !== null) {
      return {
        closedAt: effectiveClosedAt,
        closeCommit: bestRef.commitId,
        closeCommitSource: "referenced_event",
        closingPrNumber: null
      };
    }

    const prCandidates = [];
    for (const event of list) {
      if (event?.event !== "cross-referenced") continue;
      if (!prBelongsToRepo(event, repo)) continue;
      const prNumber = event?.source?.issue?.number;
      const mergedAt = event?.source?.issue?.pull_request?.merged_at;
      const ms = parseTimestampMs(mergedAt);
      if (!Number.isInteger(prNumber) || ms === undefined) continue;
      prCandidates.push({ prNumber, ms });
    }
    const bestPr = closestWithinWindow(prCandidates, closedMs, CLOSE_COMMIT_WINDOW_MS);
    if (bestPr !== null) {
      return {
        closedAt: effectiveClosedAt,
        closeCommit: null,
        closeCommitSource: null,
        closingPrNumber: bestPr.prNumber
      };
    }
  }

  return {
    closedAt: effectiveClosedAt,
    closeCommit: null,
    closeCommitSource: null,
    closingPrNumber: null
  };
}

// Pure reopen decision used by both the CLI and unit tests.
export function shouldReopenClosedIssue({
  runHeadSha,
  runCreatedAt,
  runStartedAt,
  issueClosedAt,
  events,
  closingCommitSha,
  isAncestor,
  repo
}) {
  if (typeof runHeadSha !== "string" || !SHA_PATTERN.test(runHeadSha)) {
    throw new Error(`invalid runHeadSha: ${String(runHeadSha)}`);
  }

  const closeInfo = extractCloseInfo(events, { closedAt: issueClosedAt, repo });
  const closeCommit =
    typeof closingCommitSha === "string" && SHA_PATTERN.test(closingCommitSha)
      ? closingCommitSha
      : closeInfo.closeCommit;
  const closedAt = closeInfo.closedAt;

  if (closeCommit !== null) {
    if (typeof isAncestor !== "function") {
      throw new Error("isAncestor predicate is required when a closing commit is present");
    }
    if (!isAncestor(closeCommit, runHeadSha)) {
      return {
        reopen: false,
        reason: "head_missing_close_commit",
        closeCommit,
        closedAt
      };
    }
    return {
      reopen: true,
      reason: "head_contains_close_commit",
      closeCommit,
      closedAt
    };
  }

  const closedMs = parseTimestampMs(closedAt);
  const runStartMs = effectiveRunStartMs({ createdAt: runCreatedAt, runStartedAt });
  if (closedMs !== undefined && runStartMs !== undefined && closedMs > runStartMs) {
    return {
      reopen: false,
      reason: "closed_after_run_started",
      closeCommit: null,
      closedAt
    };
  }

  return {
    reopen: true,
    reason: "closed_before_run_started",
    closeCommit: null,
    closedAt
  };
}

// Return whether `ancestorSha` is an ancestor of (or equal to) `descendantSha`
// in the local git repository.
//
// `nightly-qa.yml` checks out with `fetch-depth: 0`, so every ancestor of
// `descendantSha` exists locally. A closing commit that merged after checkout
// is absent from the local object store (`git merge-base` exits 128), which
// also means `descendantSha` does not contain it. We first verify that
// `descendantSha` itself is a valid local commit so a broken checkout never
// silently masquerades as "not an ancestor".
export function isGitAncestor(ancestorSha, descendantSha, { cwd = process.cwd() } = {}) {
  if (typeof ancestorSha !== "string" || !SHA_PATTERN.test(ancestorSha)) {
    throw new Error(`invalid ancestorSha: ${String(ancestorSha)}`);
  }
  if (typeof descendantSha !== "string" || !SHA_PATTERN.test(descendantSha)) {
    throw new Error(`invalid descendantSha: ${String(descendantSha)}`);
  }

  const checkHead = spawnSync("git", ["cat-file", "-e", `${descendantSha}^{commit}`], {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "ignore", "pipe"]
  });
  if (checkHead.error) throw checkHead.error;
  if (checkHead.status !== 0) {
    throw new Error(
      `descendant commit ${descendantSha} is not present in git repository at ${cwd}: ${checkHead.stderr.trim()}`
    );
  }

  const result = spawnSync("git", ["merge-base", "--is-ancestor", ancestorSha, descendantSha], {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "ignore", "pipe"]
  });
  if (result.error) throw result.error;
  if (result.status === 0) return true;
  if (result.status === 1 || result.status === 128) return false;
  throw new Error(`git merge-base failed (exit ${result.status}): ${result.stderr.trim()}`);
}

export function parseJsonLines(text) {
  const trimmed = String(text ?? "").trim();
  if (trimmed === "") return [];
  if (trimmed.startsWith("[")) {
    const parsed = JSON.parse(trimmed);
    return Array.isArray(parsed) ? parsed : [parsed];
  }
  return trimmed
    .split(/\r?\n/)
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line));
}

function ghApiJson(endpoint, { paginate = false } = {}) {
  const args = ["api"];
  if (paginate) args.push("--paginate", "--jq", ".[]");
  args.push(endpoint);
  const result = spawnSync("gh", args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"]
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`gh api ${endpoint} failed (exit ${result.status}): ${result.stderr.trim()}`);
  }
  return paginate ? parseJsonLines(result.stdout) : JSON.parse(result.stdout);
}

function resolveHeadSha(explicitSha) {
  const candidate = explicitSha || process.env.GITHUB_SHA;
  if (candidate) return candidate.trim();
  const result = spawnSync("git", ["rev-parse", "HEAD"], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"]
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`git rev-parse HEAD failed: ${result.stderr.trim()}`);
  }
  return result.stdout.trim();
}

function resolveClosingCommitFromTimeline(repo, issue, closedAt) {
  const timeline = ghApiJson(`repos/${repo}/issues/${issue}/timeline?per_page=100`, {
    paginate: true
  });
  const info = extractCloseInfo(timeline, { closedAt, repo });
  if (info.closeCommit !== null) return info.closeCommit;
  if (info.closingPrNumber !== null) {
    const pr = ghApiJson(`repos/${repo}/pulls/${info.closingPrNumber}`);
    if (typeof pr?.merge_commit_sha === "string" && SHA_PATTERN.test(pr.merge_commit_sha)) {
      return pr.merge_commit_sha;
    }
  }
  return null;
}

function main() {
  const repo = optionValue("--repo") ?? process.env.GITHUB_REPOSITORY;
  const issue = optionValue("--issue");
  const runId = optionValue("--run-id");
  const runCreatedAtArg = optionValue("--run-created-at");
  const runStartedAtArg = optionValue("--run-started-at");
  let headSha;
  try {
    headSha = resolveHeadSha(optionValue("--head-sha"));
  } catch (error) {
    console.error(`nightly-qa-reopen-guard: ${error.message}`);
    process.exit(2);
  }

  if (
    !REPO_PATTERN.test(repo ?? "") ||
    !/^\d+$/.test(issue ?? "") ||
    !SHA_PATTERN.test(headSha) ||
    (runId !== undefined && !/^\d+$/.test(runId))
  ) {
    console.error(
      "usage: nightly-qa-reopen-guard.mjs --repo=<owner/repo> --issue=<number> " +
        "--head-sha=<sha> [--run-id=<id>] [--run-created-at=<iso>] [--run-started-at=<iso>]"
    );
    process.exit(2);
  }

  try {
    const issueData = ghApiJson(`repos/${repo}/issues/${issue}`);
    const events = ghApiJson(`repos/${repo}/issues/${issue}/events?per_page=100`, {
      paginate: true
    });
    let runCreatedAt = runCreatedAtArg;
    let runStartedAt = runStartedAtArg;
    if (runId !== undefined && (runCreatedAt === undefined || runStartedAt === undefined)) {
      const runData = ghApiJson(`repos/${repo}/actions/runs/${runId}`);
      runCreatedAt = runCreatedAt ?? runData?.created_at;
      runStartedAt = runStartedAt ?? runData?.run_started_at;
    }

    const closeInfo = extractCloseInfo(events, { closedAt: issueData?.closed_at, repo });
    let closingCommitSha = closeInfo.closeCommit;

    // When `/events` had no closing commit and the close timestamp does not
    // already prove the run is stale, inspect `/timeline` once to catch PRs
    // merged with `Closes #N` only in the PR body (no commit `referenced` event).
    if (closingCommitSha === null) {
      const closedMs = parseTimestampMs(closeInfo.closedAt);
      const runStartMs = effectiveRunStartMs({ createdAt: runCreatedAt, runStartedAt });
      const alreadyStaleByTime =
        closedMs !== undefined && runStartMs !== undefined && closedMs > runStartMs;
      if (!alreadyStaleByTime) {
        closingCommitSha = resolveClosingCommitFromTimeline(repo, issue, closeInfo.closedAt);
      }
    }

    const decision = shouldReopenClosedIssue({
      runHeadSha: headSha,
      runCreatedAt,
      runStartedAt,
      issueClosedAt: issueData?.closed_at,
      events,
      closingCommitSha,
      isAncestor: (ancestor, descendant) => isGitAncestor(ancestor, descendant),
      repo
    });

    const parts = [
      `nightly-qa-reopen-guard: #${issue}`,
      `reopen=${decision.reopen}`,
      `reason=${decision.reason}`,
      `head=${headSha.slice(0, 12)}`
    ];
    if (decision.closeCommit) parts.push(`close_commit=${decision.closeCommit.slice(0, 12)}`);
    if (decision.closedAt) parts.push(`closed_at=${decision.closedAt}`);
    console.log(parts.join(" "));
    process.exit(decision.reopen ? 0 : 1);
  } catch (error) {
    console.error(`nightly-qa-reopen-guard: ${error.message}`);
    process.exit(2);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
