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

function runWithFakeGh(apiOutput, { forbidMacos = false, forbidLinux = false, forbidWindows = false, allowPublishedAdd = false, assets: assetList = assets, apiStatus = 0 } = {}) {
  const root = mkdtempSync(join(tmpdir(), "koushi-release-draft-"));
  const log = join(root, "gh.log");
  const gh = join(root, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh
printf '%s\\n' "$*" >> "${log}"
if [ "$1" = "api" ]; then
  printf '%s' '${apiOutput}'
  exit ${apiStatus}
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
      ...(allowPublishedAdd ? ["--allow-published-add"] : []),
      ...(forbidMacos ? ["--forbid-macos-assets"] : []),
      ...(forbidLinux ? ["--forbid-linux-assets"] : []),
      ...(forbidWindows ? ["--forbid-windows-assets"] : []),
      ...assetList.flatMap((asset) => ["--asset", asset])
    ],
    { encoding: "utf8", env: { ...process.env, PATH: `${root}:${process.env.PATH}` } }
  );
  const calls = readFileSync(log, "utf8").trim().split("\n");
  rmSync(root, { recursive: true, force: true });
  return { result, calls };
}

test("rerunning with an existing draft uploads assets only instead of creating", () => {
  const { result, calls } = runWithFakeGh(
    JSON.stringify({ draft: true, targetCommitish: "abc123", assets: ["Koushi-macos-arm64.dmg"] }),
    { forbidLinux: true }
  );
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
  const { result, calls } = runWithFakeGh(
    JSON.stringify({ draft: true, targetCommitish: "other-sha", assets: [] })
  );
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /refusing to mix assets/);
  assert.equal(calls.length, 1);
});

test("a Mac-only run refuses to resume a draft that contains Linux assets", () => {
  const draft = JSON.stringify({
    draft: true, targetCommitish: "abc123", assets: ["Koushi-linux-x64.AppImage"]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidLinux: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has Linux files/);
  assert.equal(calls.length, 1);

  const linuxRun = runWithFakeGh(draft);
  assert.equal(linuxRun.result.status, 0, linuxRun.result.stderr);
  assert.equal(linuxRun.calls.length, 2);
  assert.match(linuxRun.calls[1], /^release upload /);
});

test("a Mac-only run refuses to resume a draft that contains Windows assets", () => {
  const draft = JSON.stringify({
    draft: true, targetCommitish: "abc123", assets: ["Koushi-windows-x64-client.exe"]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidWindows: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has Windows files/);
  assert.equal(calls.length, 1);
});

test("a run without macOS refuses to resume a draft that contains macOS assets", () => {
  const draft = JSON.stringify({
    draft: true, targetCommitish: "abc123", assets: ["Koushi-macos-arm64.dmg"]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidMacos: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has macOS files/);
  assert.equal(calls.length, 1);
});

test("a published same-version release accepts only assets it does not already have", () => {
  const published = JSON.stringify({
    draft: false,
    targetCommitish: "abc123",
    assets: ["Koushi-macos-arm64.dmg"]
  });
  const linuxAsset = ["release-assets/Koushi-linux-x64.AppImage"];
  const added = runWithFakeGh(published, { allowPublishedAdd: true, assets: linuxAsset });
  assert.equal(added.result.status, 0, added.result.stderr);
  assert.equal(added.calls.length, 2);
  assert.equal(
    added.calls[1],
    `release upload v1.2.3 --repo shinaoka/koushi-matrix ${linuxAsset[0]}`
  );

  const collision = runWithFakeGh(published, {
    allowPublishedAdd: true,
    assets: ["release-assets/Koushi-macos-arm64.dmg"]
  });
  assert.notEqual(collision.result.status, 0);
  assert.match(collision.result.stderr, /refusing to replace published assets/);
  assert.equal(collision.calls.length, 1);

  const refused = runWithFakeGh(published, { assets: linuxAsset });
  assert.notEqual(refused.result.status, 0);
  assert.match(refused.result.stderr, /already published; refusing to rewrite it/);
  assert.equal(refused.calls.length, 1);
});

test("a failed lookup stops the Mac-only run before any release mutation", () => {
  const { result, calls } = runWithFakeGh("", { forbidLinux: true, apiStatus: 1 });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /gh api failed/);
  assert.equal(calls.length, 1);
});

test("a Mac-only run refuses even a partial draft with just an Arch package checksum", () => {
  const draft = JSON.stringify({
    draft: true, targetCommitish: "abc123",
    assets: ["koushi-matrix-bin-0.43.0beta.3-1-x86_64.pkg.tar.zst.sha256"]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidLinux: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has Linux files/);
  assert.equal(calls.length, 1);
});
