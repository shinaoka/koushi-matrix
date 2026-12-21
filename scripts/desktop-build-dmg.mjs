#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { hostTarget, stageMcpSidecar, withMcpSidecar } from "./desktop-mcp-sidecar.mjs";
import { withUpdaterConfig } from "./desktop-updater-config.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const desktopDir = join(repoRoot, "apps", "desktop");
const args = new Set(process.argv.slice(2));
const target = optionValue("--target");
if (target && !["aarch64-apple-darwin", "x86_64-apple-darwin"].includes(target)) {
  console.error(`desktop-build-dmg: unsupported macOS target: ${target}`);
  process.exit(1);
}
const bundleDir = target
  ? join(repoRoot, "target", target, "release", "bundle")
  : join(repoRoot, "target", "release", "bundle");
const dmgDir = join(bundleDir, "dmg");

if (args.has("--help")) {
  printUsage();
  process.exit(0);
}

if (process.platform !== "darwin" && !args.has("--print-command")) {
  console.error("desktop-build-dmg: DMG bundling is only available on macOS.");
  process.exit(1);
}

printStorageNotice();

const bundleVersion = macOSBundleVersion();
const buildEnvironment = localSigningEnvironment();
const signedBuild = args.has("--signed");
const enableUpdater =
  signedBuild || Boolean(buildEnvironment.KOUSHI_UPDATER_PUBLIC_KEY?.trim());
let buildConfig;
try {
  buildConfig = withUpdaterConfig(
    withMcpSidecar({
      bundle: {
        macOS: {
          bundleVersion,
          // A linker-signed executable is not a signed app bundle. With no identity,
          // Tauri otherwise skips sealing Contents/Info.plist and Resources entirely.
          ...(!signedBuild &&
          !buildEnvironment.APPLE_SIGNING_IDENTITY &&
          !buildEnvironment.APPLE_CERTIFICATE &&
          !buildEnvironment.APPLE_CERTIFICATE_PASSWORD
            ? { signingIdentity: "-" }
            : {})
        }
      }
    }),
    {
      repoRoot,
      env: buildEnvironment,
      enableUpdater,
      requirePassword: signedBuild,
      explicitDisableCreateUpdaterArtifacts: true
    }
  );
} catch (error) {
  console.error(`desktop-build-dmg: ${error.message}`);
  process.exit(1);
}
const buildCommand = [
  "run",
  "tauri",
  "--",
  "build",
  "--bundles",
  "app,dmg",
  ...(webviewRecreateEnabled() ? ["--features", "webview-recreate"] : []),
  "--config",
  JSON.stringify(buildConfig)
];
if (target) {
  buildCommand.push("--target", target);
}
if (args.has("--print-command")) {
  console.log(`desktop-build-dmg: npm ${buildCommand.join(" ")}`);
  process.exit(0);
}

if (args.has("--signed")) {
  run(
    "node",
    ["scripts/desktop-release-preflight.mjs", "--macos-signing"],
    repoRoot
  );
} else if (!args.has("--skip-preflight")) {
  run(
    "node",
    ["scripts/desktop-release-preflight.mjs", "--check-config"],
    repoRoot
  );
}

stageMcpSidecar({ repoRoot, target: target ?? hostTarget(), env: buildEnvironment });
// Tauri notarizes when Apple API or Apple ID credentials are present, then
// staples with `xcrun stapler staple` without checking its exit status. Route
// xcrun through scripts/macos/xcrun so that staple is retried and logged, and
// fail below unless the app the DMG and updater archive were built from
// actually carries its ticket.
const notarizing =
  args.has("--signed") && Boolean(buildEnvironment.APPLE_API_KEY || buildEnvironment.APPLE_ID);
const stapleLog = notarizing
  ? join(mkdtempSync(join(tmpdir(), "koushi-staple-")), "stapler.log")
  : null;
if (notarizing) {
  buildEnvironment.PATH = `${join(repoRoot, "scripts", "macos")}:${buildEnvironment.PATH ?? ""}`;
  buildEnvironment.KOUSHI_STAPLE_LOG = stapleLog;
}
run("npm", buildCommand, desktopDir, () => printStapleLog(stapleLog));
printStapleLog(stapleLog);
const app = join(bundleDir, "macos", "Koushi.app");
if (notarizing) {
  run(join(repoRoot, "scripts", "macos", "xcrun"), ["stapler", "validate", app], repoRoot, () => {
    printStapleLog(stapleLog);
    console.error(`desktop-build-dmg: the notarized app has no stapled ticket: ${app}`);
  });
}
for (const binary of ["koushi-mcp", "koushi"]) {
  const launcher = join(bundleDir, "macos", "Koushi.app", "Contents", "MacOS", binary);
  if (!existsSync(launcher)) {
    console.error(`desktop-build-dmg: the ${binary} executable is missing from the app bundle: ${launcher}`);
    process.exit(1);
  }
}
run("codesign", ["--verify", "--deep", "--strict", app], repoRoot);

const dmgFiles = listDmgArtifacts();
if (dmgFiles.length === 0) {
  console.error(`desktop-build-dmg: build finished but no .dmg was found under ${dmgDir}`);
  process.exit(1);
}

console.log("desktop-build-dmg: artifacts");
for (const artifact of dmgFiles) {
  console.log(`  ${artifact}`);
}

function run(command, commandArgs, cwd, onFailure) {
  const result = spawnSync(command, commandArgs, {
    cwd,
    stdio: "inherit",
    env: buildEnvironment
  });
  if (result.status !== 0) {
    onFailure?.();
    process.exit(result.status ?? 1);
  }
}

function printStapleLog(path) {
  if (!path || !existsSync(path)) {
    return;
  }
  console.log("desktop-build-dmg: xcrun stapler attempts");
  process.stdout.write(readFileSync(path, "utf8"));
}

function localSigningEnvironment() {
  const environment = { ...process.env };
  if (process.platform !== "darwin") {
    return environment;
  }

  const identities = spawnSync("security", ["find-identity", "-v", "-p", "codesigning"], {
    encoding: "utf8"
  });
  if (identities.status !== 0) {
    if (environment.APPLE_SIGNING_IDENTITY) {
      console.error("desktop-build-dmg: could not validate APPLE_SIGNING_IDENTITY");
      process.exit(1);
    }
    console.warn("desktop-build-dmg: no usable signing identity; falling back to ad-hoc signing");
    return environment;
  }
  // `security find-identity -v` returns only identities whose certificate and
  // private key currently form a valid code-signing identity.  Keep both the
  // fingerprint and display name so an explicit environment value can use
  // either representation without bypassing validation.
  const validIdentities = [...identities.stdout.matchAll(/\b([0-9A-F]{40})\s+"([^"]+)"/g)]
    .map((match) => ({ fingerprint: match[1], name: match[2] }));
  if (environment.APPLE_SIGNING_IDENTITY) {
    const requested = environment.APPLE_SIGNING_IDENTITY;
    if (!validIdentities.some(({ fingerprint, name }) => requested === fingerprint || requested === name)) {
      console.error("desktop-build-dmg: APPLE_SIGNING_IDENTITY is not a valid local code-signing identity");
      process.exit(1);
    }
    console.log("desktop-build-dmg: using validated APPLE_SIGNING_IDENTITY from the environment");
    return environment;
  }

  const developerIds = validIdentities
    .map(({ name }) => name)
    .filter((name) => name.startsWith("Developer ID Application: "));
  const uniqueDeveloperIds = [...new Set(developerIds)];
  if (uniqueDeveloperIds.length !== 1) {
    console.warn(
      `desktop-build-dmg: expected one Developer ID Application identity, found ${uniqueDeveloperIds.length}; ` +
        "set APPLE_SIGNING_IDENTITY to select one, otherwise this build is ad-hoc signed"
    );
    return environment;
  }

  environment.APPLE_SIGNING_IDENTITY = uniqueDeveloperIds[0];
  console.log("desktop-build-dmg: using the locally installed Developer ID Application identity");
  return environment;
}

function listDmgArtifacts() {
  if (!existsSync(dmgDir)) {
    return [];
  }
  return readdirSync(dmgDir)
    .filter((file) => file.endsWith(".dmg"))
    .sort()
    .map((file) => join(dmgDir, file));
}

/**
 * #2626: the experimental Recreate WebView diagnostic (and the Tauri
 * multiwebview embedding it needs) ships only in pre-release builds, where it
 * is still off until the user opts in. A stable version never gets it.
 * `KOUSHI_WEBVIEW_RECREATE=0` leaves it out of a pre-release build too.
 */
function webviewRecreateEnabled() {
  if (process.env.KOUSHI_WEBVIEW_RECREATE === "0") return false;
  const { version } = JSON.parse(readFileSync(join(desktopDir, "package.json"), "utf8"));
  return /^\d+\.\d+\.\d+-/.test(version);
}

function macOSBundleVersion() {
  const commitCount = spawnSync("git", ["rev-list", "--count", "HEAD"], {
    cwd: repoRoot,
    encoding: "utf8"
  });
  if (commitCount.status !== 0 || !/^\d+$/.test(commitCount.stdout.trim())) {
    console.error("desktop-build-dmg: failed to derive a macOS bundle version from git");
    process.exit(commitCount.status ?? 1);
  }

  const dirty = spawnSync("git", ["status", "--porcelain", "--untracked-files=no"], {
    cwd: repoRoot,
    encoding: "utf8"
  });
  if (dirty.status !== 0) {
    console.error("desktop-build-dmg: failed to inspect the worktree");
    process.exit(dirty.status ?? 1);
  }
  return `${commitCount.stdout.trim()}.${dirty.stdout.trim() ? "1" : "0"}`;
}

function optionValue(name) {
  const argumentsList = process.argv.slice(2);
  for (let index = 0; index < argumentsList.length; index += 1) {
    const argument = argumentsList[index];
    if (argument === name) {
      return argumentsList[index + 1] ?? null;
    }
    if (argument.startsWith(`${name}=`)) {
      return argument.slice(name.length + 1);
    }
  }
  return null;
}

function printStorageNotice() {
  console.log("desktop-build-dmg: local installed-app storage");
  console.log("  data: ~/Library/Application Support/koushi-desktop");
  console.log("  encrypted Matrix store/search/cache: data/accounts/<account>/");
  console.log("  credential service: macOS Keychain service koushi-desktop");
}

function printUsage() {
  console.log(
    "Usage: npm --prefix apps/desktop run build:dmg [-- --signed|--skip-preflight] [--target TARGET]"
  );
  console.log("Builds the local macOS app and DMG via Tauri: tauri build --bundles app,dmg");
  printStorageNotice();
}
