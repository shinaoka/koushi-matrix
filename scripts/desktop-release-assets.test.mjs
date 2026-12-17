#!/usr/bin/env node
//
// Asset selection for the release job (#2268). `release-assets/` is the merged
// download-artifact directory: the platform installers plus the two updater
// manifests the publish job writes into it. The stable tagged release must carry
// only the stable assets and `latest.json`; `latest-beta.json` belongs to the
// `latest-beta` channel release.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const script = resolve(dirname(fileURLToPath(import.meta.url)), "desktop-release-assets.mjs");

// What `download-artifact` (pattern: release-*) leaves behind, plus the two
// manifests the publish job writes into the same directory.
const PLATFORM_INSTALLERS = [
  "Koushi-linux-x64.AppImage",
  "Koushi-linux-x64.AppImage.sha256",
  "Koushi-linux-x64.deb",
  "Koushi-linux-x64.deb.sha256",
  "Koushi-linux-x64.rpm",
  "Koushi-linux-x64.rpm.sha256",
  "Koushi-linux-x64-pacman.tar.gz",
  "Koushi-linux-x64-pacman.tar.gz.sha256",
  "Koushi-linux-x64.PKGBUILD",
  "Koushi-linux-x64.PKGBUILD.sha256",
  "Koushi-linux-x64.SRCINFO",
  "Koushi-linux-x64.SRCINFO.sha256",
  "Koushi-macos-arm64.app.tar.gz",
  "Koushi-macos-arm64.app.tar.gz.sha256",
  "Koushi-macos-arm64.app.tar.gz.sig",
  "Koushi-macos-arm64.dmg",
  "Koushi-macos-arm64.dmg.sha256",
  "Koushi-windows-x64-unsigned.exe",
  "Koushi-windows-x64-unsigned.exe.sha256",
  "Koushi-windows-x64-unsigned.exe.sig"
];

// The beta channel release: the signed update payload plus its manifest.
const BETA_ASSETS = [
  "Koushi-macos-arm64.app.tar.gz",
  "Koushi-macos-arm64.app.tar.gz.sig",
  "Koushi-windows-x64-unsigned.exe",
  "Koushi-windows-x64-unsigned.exe.sig",
  "latest-beta.json"
];

const sorted = (names) => [...names].sort();

/** Fill a throwaway `release-assets/` directory and return its root. */
function fixture({ extra = [] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "koushi-release-assets-"));
  const assets = join(root, "release-assets");
  mkdirSync(assets);
  for (const name of [...PLATFORM_INSTALLERS, "latest.json", "latest-beta.json", ...extra]) {
    writeFileSync(join(assets, name), "x");
  }
  return root;
}

function run(root, list) {
  return spawnSync(process.execPath, [script, "--directory", join(root, "release-assets"), "--list", list], {
    encoding: "utf8"
  });
}

function select(root, list) {
  const result = run(root, list);
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.split("\n").filter(Boolean).map((line) => basename(line));
}

test("stable list carries the platform installers and latest.json but never latest-beta.json", () => {
  const root = fixture();
  try {
    const stable = select(root, "stable");
    assert.deepEqual(sorted(stable), sorted([...PLATFORM_INSTALLERS, "latest.json"]));
    assert.ok(!stable.includes("latest-beta.json"), "latest-beta.json must not reach the stable release");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("beta list keeps latest-beta.json and the signed installers the beta manifest points at", () => {
  const root = fixture();
  try {
    assert.deepEqual(sorted(select(root, "beta")), sorted(BETA_ASSETS));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// Deliberate rule for an unrecognised extra file under `release-assets/`: it
// goes to the stable tagged release and nowhere else. The stable release must
// stay complete (a newly added platform artifact must not silently vanish from
// the release it was built for), while the beta channel is a short explicit
// list that must not grow by accident. `latest-beta.json` is the one file
// pinned to the beta channel and never to stable.
test("an unrecognised extra asset belongs to the stable release only", () => {
  const extra = "Koushi-linux-arm64.AppImage";
  const root = fixture({ extra: [extra] });
  try {
    assert.deepEqual(sorted(select(root, "stable")), sorted([...PLATFORM_INSTALLERS, "latest.json", extra]));
    assert.deepEqual(sorted(select(root, "beta")), sorted(BETA_ASSETS));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a missing stable asset fails instead of producing a short release", () => {
  const root = fixture();
  try {
    rmSync(join(root, "release-assets", "latest.json"));
    const result = run(root, "stable");
    assert.equal(result.status, 1);
    assert.match(result.stderr, /latest\.json/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a missing beta asset fails instead of shipping a beta manifest with no target", () => {
  const root = fixture();
  try {
    rmSync(join(root, "release-assets", "latest-beta.json"));
    const result = run(root, "beta");
    assert.equal(result.status, 1);
    assert.match(result.stderr, /latest-beta\.json/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
