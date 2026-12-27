#!/usr/bin/env node
//
// Draft release creation is idempotent (#p240.1): with no existing release the
// script creates a hidden draft; with an existing draft for the tag it uploads
// the assets only (--clobber) and never calls `gh release create` again.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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
    JSON.stringify({ draft: true, targetCommitish: "abc123", assets: [{ name: "Koushi-macos-arm64.dmg" }] }),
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
    draft: true, targetCommitish: "abc123", assets: [{ name: "Koushi-linux-x64.AppImage" }]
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
    draft: true, targetCommitish: "abc123", assets: [{ name: "Koushi-windows-x64-client.exe" }]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidWindows: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has Windows files/);
  assert.equal(calls.length, 1);
});

test("a run without macOS refuses to resume a draft that contains macOS assets", () => {
  const draft = JSON.stringify({
    draft: true, targetCommitish: "abc123", assets: [{ name: "Koushi-macos-arm64.dmg" }]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidMacos: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has macOS files/);
  assert.equal(calls.length, 1);
});

test("a published same-version release accepts only new or identical assets", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-draft-assets-"));
  try {
    const local = (name, content) => {
      const path = join(directory, name);
      writeFileSync(path, content);
      return path;
    };
    const sameName = "Koushi-macos-arm64.dmg";
    const sameContent = "mac content\n";
    const samePath = local(sameName, sameContent);
    const digest = `sha256:${createHash("sha256").update(sameContent).digest("hex")}`;
    const published = JSON.stringify({
      draft: false,
      targetCommitish: "abc123",
      assets: [{
        name: sameName,
        size: Buffer.byteLength(sameContent),
        digest
      }]
    });
    const linuxAsset = [local("Koushi-linux-x64.AppImage", "linux content\n")];
    const added = runWithFakeGh(published, { allowPublishedAdd: true, assets: linuxAsset });
    assert.equal(added.result.status, 0, added.result.stderr);
    assert.equal(added.calls.length, 2);
    assert.equal(
      added.calls[1],
      `release upload v1.2.3 --repo shinaoka/koushi-matrix ${linuxAsset[0]}`
    );

    const unchanged = runWithFakeGh(published, { allowPublishedAdd: true, assets: [samePath] });
    assert.equal(unchanged.result.status, 0, unchanged.result.stderr);
    assert.equal(unchanged.calls.length, 1);
    assert.match(unchanged.result.stdout, /every selected asset is unchanged/);

    const collision = runWithFakeGh(published, {
      allowPublishedAdd: true,
      assets: [local(sameName, "different content\n")]
    });
    assert.notEqual(collision.result.status, 0);
    assert.match(collision.result.stderr, /different content; refusing to replace published assets/);
    assert.equal(collision.calls.length, 1);

    const refused = runWithFakeGh(published, { assets: linuxAsset });
    assert.notEqual(refused.result.status, 0);
    assert.match(refused.result.stderr, /already published; refusing to rewrite it/);
    assert.equal(refused.calls.length, 1);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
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
    assets: [{ name: "koushi-matrix-bin-0.43.0beta.3-1-x86_64.pkg.tar.zst.sha256" }]
  });
  const { result, calls } = runWithFakeGh(draft, { forbidLinux: true });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /already has Linux files/);
  assert.equal(calls.length, 1);
});
