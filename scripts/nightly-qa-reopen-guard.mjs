#!/usr/bin/env node
// Decide whether a failing nightly QA run should reopen a closed `nightly-qa`
// issue (#2880).
//
// A nightly run can start on a pre-fix commit and finish after a fix has
// already merged and closed the issue. Reopening in that case makes a fixed
// issue look regressed. This guard allows reopening only when:
//   1. If a closing commit can be identified (from the latest `closed` event's
//      `commit_id`, or from a same-repo `cross-referenced` PR in `/timeline`
//      whose body closes the issue and that merged into the default branch at
//      or within 60 s before the close), the run's checked-out head contains
//      that commit (`git merge-base --is-ancestor`). Bare `referenced` events
//      are intentionally ignored: a commit that merely mentions an issue must
//      not override a manual close.
//   2. Otherwise (manual close or pass-streak closure with no closing commit),
//      both the close timestamp and the run's earliest start timestamp
//      (`min(created_at, run_started_at)`) must be valid and satisfy
//      `closed_at <= run_start`; missing or invalid timestamps fail closed.
//
// Usage:
//   node scripts/nightly-qa-reopen-guard.mjs --repo=<owner/repo> \
//     --issue=<number> --head-sha=<sha> [--run-id=<id>] \
//     [--run-created-at=<iso>] [--run-started-at=<iso>]
//
// Exit codes:
//   0  reopen allowed (true recurrence on a post-close checkout)
//   1  skip reopen (stale pre-fix / pre-close checkout, or indeterminate timestamps)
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

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function stripMarkdownCode(markdown) {
  return markdown
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/~~~[\s\S]*?~~~/g, " ")
    .replace(/`[^`\n]*`/g, " ");
}

// Whether a PR body contains a GitHub closing keyword targeting `issueNumber`
// in `repo` (e.g. `Closes #2779`, `Fixes shinaoka/koushi-matrix#2779`, or
// `Resolves https://github.com/shinaoka/koushi-matrix/issues/2779`).
export function bodyClosesIssue(body, issueNumber, repo) {
  if (typeof body !== "string" || body.trim() === "") return false;
  const num = String(issueNumber ?? "");
  if (!/^\d+$/.test(num)) return false;

  const targets = [`#${num}`];
  if (typeof repo === "string" && REPO_PATTERN.test(repo)) {
    const escapedRepo = escapeRegExp(repo);
    targets.push(`${escapedRepo}#${num}`);
    targets.push(`https?:\\/\\/github\\.com\\/${escapedRepo}\\/issues\\/${num}`);
  }

  const pattern = new RegExp(
    `\\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\\s+(?:${targets.join("|")})(?![0-9])`,
    "i"
  );
  return pattern.test(stripMarkdownCode(body));
}

function prBelongsToRepo(event, repo) {
  if (!repo) return true;
  const fullName = event?.source?.issue?.repository?.full_name;
  if (typeof fullName !== "string" || fullName.trim() === "") return true;
  return fullName.toLowerCase() === repo.toLowerCase();
}

function closestPrecedingWithinWindow(candidates, targetMs, windowMs) {
  let best = null;
  for (const candidate of candidates) {
    const delta = targetMs - candidate.ms;
    if (delta < 0 || delta > windowMs) continue;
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

// Extract the latest close event's timestamp and closing commit or closing PR
// (if any) from GitHub REST `/issues/{n}/timeline` records.
//
// When a PR with `Closes #N` in its body squash-merges into `main`, GitHub
// commonly sets `commit_id: null` on the `closed` event; the closing PR is
// identified from its `cross-referenced` timeline entry (matching a closing
// keyword for `issueNumber` and a `merged_at` timestamp at or within
// CLOSE_COMMIT_WINDOW_MS before the close, not predating any preceding
// `reopened` event). PRs merged after the close cannot have caused it and are
// rejected. Bare `referenced` events are ignored because a commit that merely
// mentions an issue does not prove that commit closed it.
export function extractCloseInfo(events, { closedAt, repo, issueNumber } = {}) {
  const list = Array.isArray(events) ? events : [];
  let lastClosedIndex = -1;
  let lastClosed = null;
  for (let i = 0; i < list.length; i += 1) {
    if (list[i]?.event === "closed") {
      lastClosed = list[i];
      lastClosedIndex = i;
    }
  }

  let lastReopenedMs;
  for (let i = 0; i < lastClosedIndex; i += 1) {
    if (list[i]?.event !== "reopened") continue;
    const ms = parseTimestampMs(list[i]?.created_at);
    if (ms !== undefined) lastReopenedMs = ms;
  }

  const effectiveClosedAt =
    parseTimestampMs(lastClosed?.created_at) !== undefined
      ? lastClosed.created_at
      : parseTimestampMs(closedAt) !== undefined
        ? closedAt
        : lastClosed?.created_at ?? closedAt ?? null;
  const closedMs = parseTimestampMs(effectiveClosedAt);

  if (typeof lastClosed?.commit_id === "string" && SHA_PATTERN.test(lastClosed.commit_id)) {
    return {
      closedAt: effectiveClosedAt,
      closeCommit: lastClosed.commit_id,
      closeCommitSource: "closed_event",
      closingPrNumber: null,
      closingPrDefaultBranch: null
    };
  }

  if (closedMs !== undefined && issueNumber !== undefined && issueNumber !== null) {
    const prCandidates = [];
    for (const event of list) {
      if (event?.event !== "cross-referenced") continue;
      if (!prBelongsToRepo(event, repo)) continue;
      const sourceIssue = event?.source?.issue;
      const prNumber = sourceIssue?.number;
      const mergedAt = sourceIssue?.pull_request?.merged_at;
      const ms = parseTimestampMs(mergedAt);
      if (!Number.isInteger(prNumber) || ms === undefined) continue;
      if (ms > closedMs) continue;
      if (lastReopenedMs !== undefined && ms < lastReopenedMs) continue;
      if (!bodyClosesIssue(sourceIssue?.body, issueNumber, repo)) continue;
      prCandidates.push({
        prNumber,
        defaultBranch: sourceIssue?.repository?.default_branch ?? null,
        ms
      });
    }
    const bestPr = closestPrecedingWithinWindow(prCandidates, closedMs, CLOSE_COMMIT_WINDOW_MS);
    if (bestPr !== null) {
      return {
        closedAt: effectiveClosedAt,
        closeCommit: null,
        closeCommitSource: null,
        closingPrNumber: bestPr.prNumber,
        closingPrDefaultBranch: bestPr.defaultBranch
      };
    }
  }

  return {
    closedAt: effectiveClosedAt,
    closeCommit: null,
    closeCommitSource: null,
    closingPrNumber: null,
    closingPrDefaultBranch: null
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
  repo,
  issueNumber
}) {
  if (typeof runHeadSha !== "string" || !SHA_PATTERN.test(runHeadSha)) {
    throw new Error(`invalid runHeadSha: ${String(runHeadSha)}`);
  }

  const closeInfo = extractCloseInfo(events, {
    closedAt: issueClosedAt,
    repo,
    issueNumber
  });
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
  if (closedMs === undefined) {
    return {
      reopen: false,
      reason: "unknown_closed_at",
      closeCommit: null,
      closedAt
    };
  }
  if (runStartMs === undefined) {
    return {
      reopen: false,
      reason: "unknown_run_start",
      closeCommit: null,
      closedAt
    };
  }
  if (closedMs > runStartMs) {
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

function resolveClosingPrMergeCommit(repo, prNumber, defaultBranch) {
  const pr = ghApiJson(`repos/${repo}/pulls/${prNumber}`);
  const baseRef = pr?.base?.ref;
  if (baseRef && defaultBranch && baseRef !== defaultBranch) return null;
  if (typeof pr?.merge_commit_sha === "string" && SHA_PATTERN.test(pr.merge_commit_sha)) {
    return pr.merge_commit_sha;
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
    const issueNumber = Number(issue);
    const issueData = ghApiJson(`repos/${repo}/issues/${issue}`);
    const timeline = ghApiJson(`repos/${repo}/issues/${issue}/timeline?per_page=100`, {
      paginate: true
    });

    // Always resolve the closing commit (from `closed.commit_id` or a closing
    // PR in `/timeline`) before applying the timestamp fallback: a run on a
    // squash-merge commit can start before GitHub records the issue closure.
    const closeInfo = extractCloseInfo(timeline, {
      closedAt: issueData?.closed_at,
      repo,
      issueNumber
    });
    let closingCommitSha = closeInfo.closeCommit;
    if (closingCommitSha === null && closeInfo.closingPrNumber !== null) {
      closingCommitSha = resolveClosingPrMergeCommit(
        repo,
        closeInfo.closingPrNumber,
        closeInfo.closingPrDefaultBranch
      );
    }

    let runCreatedAt = runCreatedAtArg;
    let runStartedAt = runStartedAtArg;
    if (
      closingCommitSha === null &&
      runId !== undefined &&
      (runCreatedAt === undefined || runStartedAt === undefined)
    ) {
      const runData = ghApiJson(`repos/${repo}/actions/runs/${runId}`);
      runCreatedAt = runCreatedAt ?? runData?.created_at;
      runStartedAt = runStartedAt ?? runData?.run_started_at;
    }

    const decision = shouldReopenClosedIssue({
      runHeadSha: headSha,
      runCreatedAt,
      runStartedAt,
      issueClosedAt: issueData?.closed_at,
      events: timeline,
      closingCommitSha,
      isAncestor: (ancestor, descendant) => isGitAncestor(ancestor, descendant),
      repo,
      issueNumber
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
