#!/usr/bin/env node
//
// Draft release creation is idempotent (#p240.1): with no existing release the
// script creates a hidden draft; with an existing draft for the tag it uploads
// the assets only (--clobber) and never calls `gh release create` again.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const script = resolve(dirname(fileURLToPath(import.meta.url)), "desktop-release-draft.mjs");

function runWithFakeGh(releases) {
  const root = mkdtempSync(join(tmpdir(), "koushi-release-draft-"));
  const log = join(root, "gh.log");
  const gh = join(root, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh
printf '%s\\n' "$*" >> "${log}"
if [ "$1" = "api" ]; then
  printf '%s' '${JSON.stringify([releases])}'
  exit 0
fi
exit 0
`
  );
  chmodSync(gh, 0o755);
  const result = spawnSync(
    process.execPath,
    [
      script,
      "--repo",
      "shinaoka/koushi-matrix",
      "--tag",
      "v1.2.3",
      "--target",
      "abc123",
      "--version",
      "1.2.3",
      "--notes-file",
      "release-notes.md",
      "--prerelease",
      "--asset",
      "release-assets/a.dmg",
      "--asset",
      "release-assets/latest.json"
    ],
    { encoding: "utf8", env: { ...process.env, PATH: `${root}:${process.env.PATH}` } }
  );
  const calls = readFileSync(log, "utf8").trim().split("\n");
  rmSync(root, { recursive: true, force: true });
  return { result, calls };
}

test("rerunning with an existing draft uploads assets only instead of creating", () => {
  const { result, calls } = runWithFakeGh([
    { tag_name: "v1.2.3", draft: true },
    { tag_name: "v1.0.0", draft: false }
  ]);
  assert.equal(result.status, 0, result.stderr);
  const releaseCalls = calls.filter((call) => call.startsWith("release "));
  assert.equal(releaseCalls.length, 1);
  assert.match(releaseCalls[0], /^release upload v1\.2\.3 /);
  assert.match(releaseCalls[0], /--clobber/);
  assert.ok(!releaseCalls.some((call) => call.startsWith("release create")));
});

test("with no existing release it creates a hidden draft with the stable assets", () => {
  const { result, calls } = runWithFakeGh([]);
  assert.equal(result.status, 0, result.stderr);
  const releaseCalls = calls.filter((call) => call.startsWith("release "));
  assert.equal(releaseCalls.length, 1);
  assert.match(releaseCalls[0], /^release create v1\.2\.3 /);
  assert.match(releaseCalls[0], /--draft/);
  assert.match(releaseCalls[0], /--prerelease/);
  assert.match(releaseCalls[0], /release-assets\/a\.dmg/);
});
