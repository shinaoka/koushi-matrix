#!/usr/bin/env node
//
// The releases of the native client (#2566), which are pre-releases for now.
//
//   native-release.mjs version [--github-output]
//     Checks and prints the version of spikes/gpui-client/Cargo.toml. It has to
//     be a pre-release of a version after the Tauri client's: both have the same
//     feeds, and an update never goes back.
//   native-release.mjs check-linux-assets --version V --directory DIR
//     Require all Linux downloads before creating or resuming a draft.
//   native-release.mjs check-windows-assets --version V --directory DIR
//     Require the Windows installer, updater signature and downloads.
//   native-release.mjs may-publish-beta --version V --feed FILE
//     Whether the Tauri client's release V may replace the beta feed in FILE.
//     Prints `true` or `false`. Not once the feed offers the native client.

import { appendFileSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export function parse(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$/.exec(version ?? "");
  if (!match) throw new Error(`not a release version: ${version}`);
  return { core: match.slice(1, 4).map(Number), prerelease: match[4] !== undefined };
}

/** Compares major, minor and patch only. */
export function compareCore(left, right) {
  const [a, b] = [parse(left).core, parse(right).core];
  const at = a.findIndex((part, index) => part !== b[index]);
  return at === -1 ? 0 : a[at] - b[at];
}

export function nativeVersion(manifest, desktopVersion) {
  const section = manifest.split("[workspace.package]")[1]?.split(/^\[/m)[0];
  const version = /^version = "([^"]+)"$/m.exec(section ?? "")?.[1];
  if (!parse(version).prerelease) throw new Error(`only pre-releases yet, not ${version}`);
  if (compareCore(version, desktopVersion) <= 0) {
    throw new Error(`${version} must come after the Tauri client's ${desktopVersion}`);
  }
  return version;
}

export function mayPublishBeta(version, feed) {
  return compareCore(version, JSON.parse(feed).version) >= 0;
}

// Checking *.sha256 alone misses an omitted package and its checksum.
export function checkLinuxAssets(version, files) {
  const packages = [
    "Koushi-linux-x64.AppImage",
    "Koushi-linux-x64.deb",
    "Koushi-linux-x64.rpm",
    "Koushi-linux-x64-pacman.tar.gz",
    "Koushi-linux-x64.PKGBUILD",
    "Koushi-linux-x64.SRCINFO",
    `koushi-matrix-bin-${version.replace("-", "")}-1-x86_64.pkg.tar.zst`
  ];
  const required = packages.flatMap((file) => [file, `${file}.sha256`]);
  required.push("Koushi-linux-x64.AppImage.sig");
  for (const file of required) {
    if (!files.includes(file)) throw new Error(`missing Linux release asset: ${file}`);
  }
}

export function checkWindowsAssets(version, files) {
  parse(version);
  const packages = [
    "Koushi-windows-x64-unsigned.exe",
    "Koushi-windows-x64-client.exe",
    "Koushi-windows-x64-mcp.exe",
    "Koushi-windows-x64-cli.exe"
  ];
  const required = packages.flatMap((file) => [file, `${file}.sha256`]);
  required.push("Koushi-windows-x64-unsigned.exe.sig");
  for (const file of required) {
    if (!files.includes(file)) throw new Error(`missing Windows release asset: ${file}`);
  }
}

function value(name) {
  const at = process.argv.indexOf(name);
  if (at === -1 || !process.argv[at + 1]) throw new Error(`missing ${name}`);
  return process.argv[at + 1];
}

function main() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const read = (path) => readFileSync(join(root, path), "utf8");
  const command = process.argv[2];
  if (command === "version") {
    const desktop = JSON.parse(read("apps/desktop/package.json")).version;
    const version = nativeVersion(read("spikes/gpui-client/Cargo.toml"), desktop);
    const lines = `version=${version}\ntag=v${version}\n`;
    process.stdout.write(lines);
    if (process.argv.includes("--github-output")) appendFileSync(process.env.GITHUB_OUTPUT, lines);
  } else if (command === "check-linux-assets") {
    checkLinuxAssets(value("--version"), readdirSync(value("--directory")));
  } else if (command === "check-windows-assets") {
    checkWindowsAssets(value("--version"), readdirSync(value("--directory")));
  } else if (command === "may-publish-beta") {
    console.log(mayPublishBeta(value("--version"), readFileSync(value("--feed"), "utf8")));
  } else {
    throw new Error(`unknown command: ${command}`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (error) {
    console.error(`native-release: ${error.message}`);
    process.exit(1);
  }
}
