import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(fileURLToPath(new URL("..", import.meta.url)));
const script = join(repoRoot, "scripts", "ci-docker-pull.sh");
const ciWorkflow = join(repoRoot, ".github", "workflows", "ci.yml");

function createStubDocker(root, body) {
  const logFile = join(root, "docker.log");
  const counterFile = join(root, "attempt.count");
  const stub = join(root, "fake-docker");
  writeFileSync(
    stub,
    `#!/usr/bin/env bash
set -euo pipefail
count=0
if [[ -f ${JSON.stringify(counterFile)} ]]; then
  count="$(cat ${JSON.stringify(counterFile)})"
fi
count=$(( count + 1 ))
printf '%s' "$count" > ${JSON.stringify(counterFile)}
printf 'ATTEMPT=%s ARGS=%s\\n' "$count" "$*" >> ${JSON.stringify(logFile)}
${body}
`,
  );
  chmodSync(stub, 0o755);
  return { stub, logFile };
}

function runScript(args, extraEnv = {}) {
  return spawnSync("bash", [script, ...args], {
    encoding: "utf8",
    env: {
      ...process.env,
      KOUSHI_CI_DOCKER_PULL_RETRY_DELAY_SECS: "0",
      ...extraEnv,
    },
  });
}

function workflowJobSource(workflow, jobName) {
  const startMarker = `\n  ${jobName}:\n`;
  const start = workflow.indexOf(startMarker);
  assert.ok(start >= 0, `expected CI job ${jobName}`);
  const remainder = workflow.slice(start + startMarker.length);
  const nextJob = /\n  [a-z0-9_-]+:\n/i.exec(remainder);
  const end = nextJob ? start + startMarker.length + nextJob.index : workflow.length;
  return workflow.slice(start, end);
}

test("succeeds on the first attempt when docker pull exits 0", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-ok-"));
  try {
    const { stub, logFile } = createStubDocker(root, "exit 0");
    const result = runScript(["mcr.microsoft.com/playwright:v1.60.0-noble"], {
      KOUSHI_CI_DOCKER: stub,
    });
    assert.equal(result.status, 0, result.stderr);
    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.deepEqual(lines, [
      "ATTEMPT=1 ARGS=pull mcr.microsoft.com/playwright:v1.60.0-noble",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("retries after a transient docker pull error and succeeds", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-retry-"));
  try {
    const { stub, logFile } = createStubDocker(
      root,
      'if [[ "$count" -lt 2 ]]; then exit 1; fi; exit 0',
    );
    const result = runScript(["mcr.microsoft.com/playwright:v1.60.0-noble"], {
      KOUSHI_CI_DOCKER: stub,
      KOUSHI_CI_DOCKER_PULL_ATTEMPTS: "3",
    });
    assert.equal(result.status, 0, result.stderr);
    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.deepEqual(lines, [
      "ATTEMPT=1 ARGS=pull mcr.microsoft.com/playwright:v1.60.0-noble",
      "ATTEMPT=2 ARGS=pull mcr.microsoft.com/playwright:v1.60.0-noble",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("aborts a stalled docker pull at the per-attempt timeout and succeeds on retry", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-timeout-"));
  try {
    const { stub, logFile } = createStubDocker(
      root,
      'if [[ "$count" -eq 1 ]]; then sleep 30; fi; exit 0',
    );
    const result = runScript(["mcr.microsoft.com/playwright:v1.60.0-noble"], {
      KOUSHI_CI_DOCKER: stub,
      KOUSHI_CI_DOCKER_PULL_ATTEMPTS: "2",
      KOUSHI_CI_DOCKER_PULL_TIMEOUT_SECS: "1",
      KOUSHI_CI_DOCKER_PULL_KILL_AFTER_SECS: "1",
    });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stderr, /timed out after 1s on attempt 1\/2/i);
    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.deepEqual(lines, [
      "ATTEMPT=1 ARGS=pull mcr.microsoft.com/playwright:v1.60.0-noble",
      "ATTEMPT=2 ARGS=pull mcr.microsoft.com/playwright:v1.60.0-noble",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("propagates the failing exit code after exhausting all pull attempts", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-fail-"));
  try {
    const { stub, logFile } = createStubDocker(root, "exit 17");
    const result = runScript(["mcr.microsoft.com/playwright:v1.60.0-noble"], {
      KOUSHI_CI_DOCKER: stub,
      KOUSHI_CI_DOCKER_PULL_ATTEMPTS: "2",
    });
    assert.equal(result.status, 17);
    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.equal(lines.length, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("exits 2 with usage without invoking docker on missing or extra arguments", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-usage-"));
  try {
    const { stub, logFile } = createStubDocker(root, "exit 0");
    for (const args of [[], [""], ["img1", "img2"]]) {
      const result = runScript(args, { KOUSHI_CI_DOCKER: stub });
      assert.equal(result.status, 2);
      assert.match(result.stderr, /usage:/i);
    }
    assert.equal(existsSync(logFile), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("exits 2 on invalid numeric configuration without invoking docker", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-docker-config-"));
  try {
    const { stub, logFile } = createStubDocker(root, "exit 0");
    for (const badEnv of [
      { KOUSHI_CI_DOCKER_PULL_ATTEMPTS: "0" },
      { KOUSHI_CI_DOCKER_PULL_TIMEOUT_SECS: "nope" },
      { KOUSHI_CI_DOCKER_PULL_KILL_AFTER_SECS: "0" },
      { KOUSHI_CI_DOCKER_PULL_RETRY_DELAY_SECS: "-1" },
    ]) {
      const result = runScript(["mcr.microsoft.com/playwright:v1.60.0-noble"], {
        KOUSHI_CI_DOCKER: stub,
        ...badEnv,
      });
      assert.equal(result.status, 2);
    }
    assert.equal(existsSync(logFile), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("CI readme-screenshot job pulls the pinned Playwright image via scripts/ci-docker-pull.sh instead of job-level container:", () => {
  const workflow = readFileSync(ciWorkflow, "utf8");
  const job = workflowJobSource(workflow, "readme-screenshot");
  assert.doesNotMatch(job, /^\s+container:\s*$/m, "readme-screenshot must not use job-level container:");
  assert.match(job, /mcr\.microsoft\.com\/playwright:v1\.60\.0-noble/);
  assert.match(job, /scripts\/ci-docker-pull\.sh\b/);
  assert.match(job, /if:\s*always\(\)/);
  assert.match(job, /docker rm -f/);

  const rustJob = workflowJobSource(workflow, "rust");
  assert.match(rustJob, /node --test scripts\/ci-docker-pull\.test\.mjs/);
});
