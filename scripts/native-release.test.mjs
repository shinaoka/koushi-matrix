import assert from "node:assert/strict";
import { test } from "node:test";

import { checkLinuxAssets, checkWindowsAssets, mayPublishBeta, nativeVersion } from "./native-release.mjs";

const manifest = (version) =>
  `[workspace]\nmembers = []\n\n[workspace.package]\nversion = "${version}"\n\n[profile.dev]\n`;

test("the native client is released as a pre-release after the Tauri client", () => {
  assert.equal(nativeVersion(manifest("0.43.0-beta.1"), "0.42.5"), "0.43.0-beta.1");
  assert.throws(() => nativeVersion(manifest("0.43.0"), "0.42.5"), /only pre-releases/);
  assert.throws(() => nativeVersion(manifest("0.42.5-beta.2"), "0.42.5"), /must come after/);
  assert.throws(() => nativeVersion(manifest("0.0.0-beta.1"), "0.42.5"), /must come after/);
  assert.throws(() => nativeVersion("[workspace]\n", "0.42.5"), /not a release version/);
});

test("a Tauri release leaves the beta feed alone once it offers the native client", () => {
  const feed = (version) => JSON.stringify({ version });
  assert.equal(mayPublishBeta("0.42.5", feed("0.42.5-alpha.1")), true);
  assert.equal(mayPublishBeta("0.42.5", feed("0.42.4")), true);
  assert.equal(mayPublishBeta("0.42.6", feed("0.43.0-beta.1")), false);
});

test("a Linux beta requires all four packages, metadata, checksums and updater signature", () => {
  const version = "0.43.0-beta.3";
  const files = [
    "Koushi-linux-x64.AppImage",
    "Koushi-linux-x64.deb",
    "Koushi-linux-x64.rpm",
    "Koushi-linux-x64-pacman.tar.gz",
    "Koushi-linux-x64.PKGBUILD",
    "Koushi-linux-x64.SRCINFO",
    "koushi-matrix-bin-0.43.0beta.3-1-x86_64.pkg.tar.zst"
  ].flatMap((file) => [file, `${file}.sha256`]);
  files.push("Koushi-linux-x64.AppImage.sig", "Koushi-macos-arm64.dmg");
  checkLinuxAssets(version, files);
  for (const missing of files.slice(0, -1)) {
    assert.throws(
      () => checkLinuxAssets(version, files.filter((file) => file !== missing)),
      (error) => error.message.includes(missing)
    );
  }
  assert.throws(() => checkLinuxAssets("0.43.0-beta.4", files), /0\.43\.0beta\.4/);
});

test("a Windows beta requires the signed installer and every executable with checksums", () => {
  const files = [
    "Koushi-windows-x64-unsigned.exe",
    "Koushi-windows-x64-client.exe",
    "Koushi-windows-x64-mcp.exe",
    "Koushi-windows-x64-cli.exe"
  ].flatMap((file) => [file, `${file}.sha256`]);
  files.push("Koushi-windows-x64-unsigned.exe.sig");
  checkWindowsAssets("0.43.0-beta.3", files);
  for (const missing of files) {
    assert.throws(
      () => checkWindowsAssets("0.43.0-beta.3", files.filter((file) => file !== missing)),
      (error) => error.message.includes(missing)
    );
  }
});
