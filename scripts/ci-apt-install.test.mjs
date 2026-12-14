import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(fileURLToPath(new URL("..", import.meta.url)));
const script = join(repoRoot, "scripts", "ci-apt-install.sh");
const ciWorkflow = join(repoRoot, ".github", "workflows", "ci.yml");
const nightlyQaWorkflow = join(repoRoot, ".github", "workflows", "nightly-qa.yml");

function createStubApt(root) {
  const logFile = join(root, "apt.log");
  const stub = join(root, "fake-apt-get");
  writeFileSync(
    stub,
    `#!/usr/bin/env bash
set -euo pipefail
printf 'FRONTEND=%s ARGS=%s\\n' "\${DEBIAN_FRONTEND:-}" "$*" >> ${JSON.stringify(logFile)}
`,
  );
  chmodSync(stub, 0o755);
  return { stub, logFile };
}

function runScript(args, { sourcesDir, aptGet }) {
  const env = {
    ...process.env,
    KOUSHI_CI_APT_SOURCES_DIR: sourcesDir,
    KOUSHI_CI_APT_GET: aptGet,
    KOUSHI_CI_SUDO: "",
  };
  // GitHub-hosted Ubuntu runners export DEBIAN_FRONTEND=noninteractive globally;
  // clear it so the test proves the script itself sets it for apt-get install.
  delete env.DEBIAN_FRONTEND;
  return spawnSync("bash", [script, ...args], {
    encoding: "utf8",
    env,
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

test("removes unused packages.microsoft.com apt sources and updates/installs with retries", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-apt-"));
  try {
    const sourcesDir = join(root, "sources.list.d");
    mkdirSync(sourcesDir, { recursive: true });
    writeFileSync(
      join(sourcesDir, "ubuntu.sources"),
      "Types: deb\nURIs: http://us-east-1.ec2.archive.ubuntu.com/ubuntu/\nSuites: resolute\n",
    );
    writeFileSync(
      join(sourcesDir, "microsoft-prod.list"),
      "deb [arch=amd64] https://packages.microsoft.com/ubuntu/26.04/prod resolute main\n",
    );
    writeFileSync(
      join(sourcesDir, "microsoft-prod.sources"),
      "Types: deb\nURIs: https://packages.microsoft.com/ubuntu/26.04/prod\nSuites: resolute\n",
    );
    writeFileSync(
      join(sourcesDir, "other.list"),
      "deb https://archive.ubuntu.com/ubuntu resolute universe\n",
    );

    const { stub, logFile } = createStubApt(root);
    const result = runScript(["build-essential", "libssl-dev"], { sourcesDir, aptGet: stub });
    assert.equal(result.status, 0, result.stderr);

    assert.equal(existsSync(join(sourcesDir, "microsoft-prod.list")), false);
    assert.equal(existsSync(join(sourcesDir, "microsoft-prod.sources")), false);
    assert.equal(existsSync(join(sourcesDir, "ubuntu.sources")), true);
    assert.equal(existsSync(join(sourcesDir, "other.list")), true);

    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.deepEqual(lines, [
      "FRONTEND= ARGS=-o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=3 update",
      "FRONTEND=noninteractive ARGS=-o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=3 install -y --no-install-recommends build-essential libssl-dev",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("succeeds when the sources directory has no Microsoft entries or does not exist", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-apt-missing-"));
  try {
    const { stub, logFile } = createStubApt(root);
    const result = runScript(["pkg-config"], {
      sourcesDir: join(root, "does-not-exist"),
      aptGet: stub,
    });
    assert.equal(result.status, 0, result.stderr);
    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.equal(lines.length, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("update-only mode removes Microsoft apt sources and refreshes lists without installing packages", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-apt-update-only-"));
  try {
    const sourcesDir = join(root, "sources.list.d");
    mkdirSync(sourcesDir, { recursive: true });
    writeFileSync(
      join(sourcesDir, "ubuntu.sources"),
      "Types: deb\nURIs: http://us-east-1.ec2.archive.ubuntu.com/ubuntu/\nSuites: noble\n",
    );
    writeFileSync(
      join(sourcesDir, "microsoft-prod.list"),
      "deb [arch=amd64] https://packages.microsoft.com/ubuntu/24.04/prod noble main\n",
    );

    const { stub, logFile } = createStubApt(root);
    const result = runScript(["--update-only"], { sourcesDir, aptGet: stub });
    assert.equal(result.status, 0, result.stderr);

    assert.equal(existsSync(join(sourcesDir, "microsoft-prod.list")), false);
    assert.equal(existsSync(join(sourcesDir, "ubuntu.sources")), true);

    const lines = readFileSync(logFile, "utf8").trim().split("\n");
    assert.deepEqual(lines, [
      "FRONTEND= ARGS=-o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=3 update",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("exits 2 with usage without invoking apt-get when --update-only receives extra arguments", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-apt-update-only-extra-"));
  try {
    const { stub, logFile } = createStubApt(root);
    const result = runScript(["--update-only", "pkg-config"], { sourcesDir: root, aptGet: stub });
    assert.equal(result.status, 2);
    assert.match(result.stderr, /usage:/i);
    assert.equal(existsSync(logFile), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("exits 2 with usage without invoking apt-get when no packages are given", () => {
  const root = mkdtempSync(join(tmpdir(), "koushi-ci-apt-empty-"));
  try {
    const { stub, logFile } = createStubApt(root);
    const result = runScript([], { sourcesDir: root, aptGet: stub });
    assert.equal(result.status, 2);
    assert.match(result.stderr, /usage:/i);
    assert.equal(existsSync(logFile), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("CI Ubuntu jobs guard apt sources through scripts/ci-apt-install.sh instead of bare apt-get update", () => {
  const workflow = readFileSync(ciWorkflow, "utf8");
  for (const jobName of [
    "desktop-clean-install",
    "browser-headless",
    "rust",
    "core-invites",
    "core-homeserver",
    "rust-lint",
  ]) {
    const job = workflowJobSource(workflow, jobName);
    assert.doesNotMatch(job, /\bapt-get\s+update\b/, `${jobName} should not run bare apt-get update`);
    assert.match(job, /scripts\/ci-apt-install\.sh\b/, `${jobName} should use scripts/ci-apt-install.sh`);
  }

  const browserJob = workflowJobSource(workflow, "browser-headless");
  const guardIndex = browserJob.indexOf("scripts/ci-apt-install.sh --update-only");
  const playwrightIndex = browserJob.indexOf("npx playwright install --with-deps");
  assert.ok(guardIndex >= 0, "browser-headless should run scripts/ci-apt-install.sh --update-only");
  assert.ok(playwrightIndex >= 0, "browser-headless should run npx playwright install --with-deps");
  assert.ok(
    guardIndex < playwrightIndex,
    "browser-headless must run scripts/ci-apt-install.sh --update-only before npx playwright install --with-deps",
  );
});

test("nightly QA ubuntu-latest jobs install apt packages through scripts/ci-apt-install.sh instead of bare apt-get update", () => {
  const workflow = readFileSync(nightlyQaWorkflow, "utf8");
  for (const jobName of ["prepare", "aggregate", "focused"]) {
    const job = workflowJobSource(workflow, jobName);
    assert.doesNotMatch(job, /\bapt-get\s+update\b/, `${jobName} should not run bare apt-get update`);
    assert.match(job, /scripts\/ci-apt-install\.sh\b/, `${jobName} should use scripts/ci-apt-install.sh`);
  }
});
