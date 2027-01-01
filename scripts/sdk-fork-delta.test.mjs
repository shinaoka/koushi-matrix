#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = resolve(dirname(fileURLToPath(import.meta.url)), "sdk-fork-delta.mjs");
const lib = "crates/matrix-sdk/src/event_cache/mod.rs";

function repository() {
  const repo = mkdtempSync(join(tmpdir(), "koushi-sdk-delta-"));
  const git = (...args) => {
    const identity = ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid"];
    const result = spawnSync("git", [...identity, ...args], { cwd: repo, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  const commit = (files) => {
    for (const [path, content] of Object.entries(files)) {
      mkdirSync(dirname(join(repo, path)), { recursive: true });
      writeFileSync(join(repo, path), content);
    }
    git("add", "-A");
    git("commit", "-q", "--allow-empty", "-m", "fixture");
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "main");
  return { repo, git, commit };
}

function run(repo, ...args) {
  return spawnSync(process.execPath, [script, "--repo", repo, ...args], { encoding: "utf8" });
}

test("upstream commits taken in through a second merge base are not fork changes", () => {
  const { repo, git, commit } = repository();
  commit({ [lib]: "a\n", "crates/matrix-sdk/src/room/mod.rs": "a\n" });
  // A release branch forks off, then `main` moves on.
  git("checkout", "-q", "-b", "release");
  const release = commit({ "crates/matrix-sdk/CHANGELOG.md": "release\n" });
  git("checkout", "-q", "main");
  const mainline = commit({ "crates/matrix-sdk/src/room/mod.rs": "upstream\n" });
  // The fork merges both; upstream merges the release back on its own.
  git("checkout", "-q", "-b", "fork", mainline);
  git("merge", "-q", "--no-edit", release);
  const pin = commit({ [lib]: "a\nfork\n" });
  git("checkout", "-q", "main");
  git("merge", "-q", "--no-edit", "--no-ff", release);
  const upstream = commit({ "crates/matrix-sdk/src/error.rs": "later\n" });

  const result = run(repo, "--pin", pin, "--upstream", upstream, "--paths");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, new RegExp(`all merge bases .*${release}`));
  const [single, recursive] = result.stdout.match(/\| proposed pin \| \d+ \| \+\d+ −\d+ \|/g);
  // Git may print either base; each leaves one upstream change in the diff.
  assert.match(single, /\| proposed pin \| 2 \|/);
  assert.equal(recursive, "| proposed pin | 1 | +1 −0 |");
  assert.match(result.stdout, /event_cache\/mod\.rs` \| Event cache \| unchanged \| \+1 −0 \| \+0 −0 \|/);
});

test("inline tests and test files are counted apart from shipped lines", () => {
  const { repo, git, commit } = repository();
  const shipped = "fn a() {}\n";
  const tests = "#[cfg(test)]\nmod tests {\n    fn b() {}\n}\n";
  commit({ [lib]: shipped + tests });
  git("checkout", "-q", "-b", "fork");
  const pin = commit({
    [lib]: `${shipped}fn c() {}\n${tests.replace("}\n}", "}\n    fn d() {}\n    fn e() {}\n}")}`,
    "crates/matrix-sdk/tests/integration/event_cache/mod.rs": "1\n2\n3\n",
    "Cargo.lock": "lock\n",
  });
  git("checkout", "-q", "main");
  const upstream = commit({});

  const result = run(repo, "--pin", pin, "--upstream", upstream);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /\| proposed pin \| \+1 −0 \| \+2 −0 \| \+3 −0 \| \+1 −0 \|/);
});

test("a fork path without a behaviour group fails the run", () => {
  const { repo, git, commit } = repository();
  commit({ [lib]: "a\n" });
  git("checkout", "-q", "-b", "fork");
  const pin = commit({ "crates/new-crate/src/lib.rs": "new\n" });
  git("checkout", "-q", "main");
  const upstream = commit({});

  const result = run(repo, "--pin", pin, "--upstream", upstream);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /paths without a group: crates\/new-crate\/src\/lib\.rs/);
});
