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
const assets = ["release-assets/a.dmg", "release-assets/latest.json"];

function runWithFakeGh(apiOutput) {
  const root = mkdtempSync(join(tmpdir(), "koushi-release-draft-"));
  const log = join(root, "gh.log");
  const gh = join(root, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh
printf '%s\\n' "$*" >> "${log}"
if [ "$1" = "api" ]; then
  printf '%s' '${apiOutput}'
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
      ...assets.flatMap((asset) => ["--asset", asset])
    ],
    { encoding: "utf8", env: { ...process.env, PATH: `${root}:${process.env.PATH}` } }
  );
  const calls = readFileSync(log, "utf8").trim().split("\n");
  rmSync(root, { recursive: true, force: true });
  return { result, calls };
}

test("rerunning with an existing draft uploads assets only instead of creating", () => {
  const { result, calls } = runWithFakeGh("true\tabc123\n");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 2);
  assert.match(calls[0], /^api --paginate repos\/shinaoka\/koushi-matrix\/releases --jq /);
  assert.equal(
    calls[1],
    `release upload v1.2.3 --repo shinaoka/koushi-matrix --clobber ${assets.join(" ")}`
  );
});

test("with no existing release it creates a hidden draft with the stable assets", () => {
  const { result, calls } = runWithFakeGh("");
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls.length, 2);
  assert.equal(
    calls[1],
    `release create v1.2.3 --repo shinaoka/koushi-matrix --target abc123 --title Koushi 1.2.3 --draft --generate-notes --notes-file release-notes.md --prerelease ${assets.join(" ")}`
  );
});

test("an existing draft built from another commit is refused", () => {
  const { result, calls } = runWithFakeGh("true\tother-sha\n");
  assert.notEqual(result.status, 0);
  assert.equal(calls.length, 1);
});
