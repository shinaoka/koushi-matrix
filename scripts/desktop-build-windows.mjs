#!/usr/bin/env node
// Windows x64 build entry point (issue #441 Phase A).
//
// The default mode produces ONE unsigned NSIS trial installer. The explicit
// build-only and bundle-only modes are also used by the future external
// signing pipeline so a signed main executable can be inserted between the
// two Tauri operations.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { requireStagedSidecar, stageMcpSidecar, withMcpSidecar } from "./desktop-mcp-sidecar.mjs";
import { withUpdaterConfig } from "./desktop-updater-config.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const desktopDir = join(repoRoot, "apps", "desktop");
const nsisDir = join(
  repoRoot,
  "target",
  "x86_64-pc-windows-msvc",
  "release",
  "bundle",
  "nsis"
);
const executable = join(
  repoRoot,
  "target",
  "x86_64-pc-windows-msvc",
  "release",
  "koushi-desktop.exe"
);
const args = new Set(process.argv.slice(2));
const modes = ["--build-only", "--bundle-only"].filter((mode) => args.has(mode));
const mode = modes[0] ?? "--trial";
const signedInput = args.has("--signed-input");
const updater = args.has("--updater");
const disposableUpdaterKey = args.has("--disposable-updater-key");
// Windows has no bare npm executable: route child processes through cmd.exe
// (shell: true) so .cmd shims like npm.cmd resolve via PATHEXT. spawnSync
// returns {error} on ENOENT instead of throwing, so surface it explicitly.
const isWindows = process.platform === "win32";

if (args.has("--help")) {
  printUsage();
  process.exit(0);
}

if (modes.length > 1) {
  console.error("desktop-build-windows: choose at most one build mode");
  process.exit(1);
}
if (signedInput && mode !== "--bundle-only") {
  console.error("desktop-build-windows: --signed-input requires --bundle-only");
  process.exit(1);
}
if (disposableUpdaterKey && !updater) {
  console.error("desktop-build-windows: --disposable-updater-key requires --updater");
  process.exit(1);
}

if (process.platform !== "win32" && !args.has("--print-command")) {
  console.error("desktop-build-windows: Windows NSIS bundling is only available on Windows.");
  process.exit(1);
}

printStorageNotice();

let buildConfig;
try {
  // Every mode carries the bundled MCP launcher (#1536); updater builds inject
  // the shared public key through scripts/desktop-updater-config.mjs (#1335).
  buildConfig = withUpdaterConfig(withMcpSidecar({}), {
    repoRoot,
    env: process.env,
    enableUpdater: updater,
    requirePassword: !disposableUpdaterKey,
    disposableKey: disposableUpdaterKey
  });
} catch (error) {
  console.error(`desktop-build-windows: ${error.message}`);
  process.exit(1);
}

const buildCommand = ["run", "tauri", "--"];
if (mode === "--build-only") {
  buildCommand.push("build");
  buildCommand.push("--no-bundle");
} else if (mode === "--bundle-only") {
  buildCommand.push("bundle");
  buildCommand.push("--bundles", "nsis", "--no-binary-patching");
} else {
  buildCommand.push("build");
  buildCommand.push("--bundles", "nsis");
}
const windowsTarget = "x86_64-pc-windows-msvc";
buildCommand.push("--target", windowsTarget);
buildCommand.push("--config", JSON.stringify(buildConfig));
if (args.has("--print-command")) {
  console.log(`desktop-build-windows: npm ${buildCommand.join(" ")}`);
  process.exit(0);
}

// cmd.exe consumes JSON quotes in shell arguments. Use a config file for real
// Windows builds; the file contains only public configuration, never secrets.
const configDirectory = mkdtempSync(join(tmpdir(), "koushi-build-config-"));
const configPath = join(configDirectory, "build.json");
writeFileSync(configPath, buildCommand[buildCommand.length - 1], "utf8");
buildCommand[buildCommand.length - 1] = `"${configPath}"`;

if (updater) {
  const preflightArgs = ["scripts/desktop-release-preflight.mjs", "--windows-updater"];
  if (disposableUpdaterKey) {
    preflightArgs.push("--disposable-updater-key");
  }
  run("node", preflightArgs, repoRoot);
} else if (!args.has("--skip-preflight")) {
  run("node", ["scripts/desktop-release-preflight.mjs", "--check-config"], repoRoot);
}

const buildStartMs = Date.now();
if (mode === "--bundle-only" && signedInput) {
  validateFile(executable, "signed main executable");
}
// The build stage stages the launcher; a separate bundle stage reuses it.
if (mode === "--bundle-only") {
  requireStagedSidecar(repoRoot, windowsTarget);
} else {
  stageMcpSidecar({ repoRoot, target: windowsTarget, shell: isWindows });
}
run("npm", buildCommand, desktopDir);
rmSync(configDirectory, { recursive: true, force: true });

if (mode === "--build-only") {
  validateFile(executable, "main executable", buildStartMs);
  console.log("desktop-build-windows: build-only main executable");
  console.log("  artifact: " + executable);
  console.log("  sha256:   " + sha256Of(executable));
  process.exit(0);
}

const installers = listNsisInstallers();
if (installers.length !== 1) {
  console.error(
    `desktop-build-windows: expected exactly one NSIS installer under ${nsisDir}, found ${installers.length}`
  );
  process.exit(1);
}

const installer = installers[0];
validateFile(installer, "NSIS installer", buildStartMs);
if (updater) validateFile(`${installer}.sig`, "updater signature", buildStartMs);

const sha256 = sha256Of(installer);
console.log(
  mode === "--bundle-only" && signedInput
    ? "desktop-build-windows: NSIS bundle created from verified signed input"
    : "desktop-build-windows: UNSIGNED trial installer (not code-signed; Windows SmartScreen may warn)"
);
console.log("  artifact: " + installer);
console.log("  sha256:   " + sha256);

function run(command, commandArgs, cwd) {
  const result = spawnSync(command, commandArgs, {
    cwd,
    stdio: "inherit",
    env: process.env,
    shell: isWindows
  });
  if (result.error) {
    console.error(`desktop-build-windows: failed to spawn ${command}: ${result.error.message}`);
    process.exit(1);
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

function listNsisInstallers() {
  if (!existsSync(nsisDir)) {
    return [];
  }
  return readdirSync(nsisDir)
    .filter((file) => file.endsWith(".exe"))
    .sort()
    .map((file) => join(nsisDir, file));
}

function validateFile(file, label, minimumMtimeMs = undefined) {
  if (!existsSync(file)) {
    console.error(`desktop-build-windows: ${label} not found: ${file}`);
    process.exit(1);
  }
  const stat = statSync(file);
  if (stat.size === 0) {
    console.error(`desktop-build-windows: ${label} is empty: ${file}`);
    process.exit(1);
  }
  if (minimumMtimeMs !== undefined && stat.mtimeMs < minimumMtimeMs) {
    console.error(`desktop-build-windows: ${label} is stale (not produced by this run): ${file}`);
    process.exit(1);
  }
}

function sha256Of(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

function printStorageNotice() {
  console.log("desktop-build-windows: local installed-app storage");
  console.log("  data: %APPDATA%\\koushi-desktop (encrypted Matrix store/search/cache)");
  console.log("  credential service: Windows Credential Manager (koushi-desktop)");
}

function printUsage() {
  console.log(
    "Usage: npm --prefix apps/desktop run build:windows [-- --build-only|--bundle-only [--signed-input]|--updater [--disposable-updater-key]|--print-command|--skip-preflight]"
  );
  console.log("Builds or bundles the Windows x64 NSIS installer via Tauri.");
  printStorageNotice();
}
