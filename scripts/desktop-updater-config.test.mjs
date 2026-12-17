import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH,
  assertMatchingUpdaterFingerprints,
  auditUpdaterPublicKeyDefinitions,
  parseFingerprint,
  updaterPublicKeyFingerprint,
  validateUpdaterTrustMaterial,
  withUpdaterConfig
} from "./desktop-updater-config.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SYNTHETIC_PUBKEY = "synthetic-shared-updater-public-key";
const SYNTHETIC_PUBKEY_SHA256 = updaterPublicKeyFingerprint(SYNTHETIC_PUBKEY);
const OTHER_PUBKEY_SHA256 = updaterPublicKeyFingerprint("synthetic-different-public-key");
const SYNTHETIC_SIGNING_KEY = "synthetic-private-key";
const SYNTHETIC_SIGNING_UNLOCK = "synthetic-unlock-value";

function cleanEnv(overrides = {}) {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (
      key.includes("UPDATER_PUBLIC_KEY") ||
      key.startsWith("TAURI_SIGNING_") ||
      key.startsWith("APPLE_") ||
      key.startsWith("WINDOWS_")
    ) {
      delete env[key];
    }
  }
  return { ...env, ...overrides };
}

function makeTempRepo() {
  const root = mkdtempSync(join(tmpdir(), "koushi-updater-config-"));
  mkdirSync(join(root, "scripts"), { recursive: true });
  mkdirSync(join(root, "apps/desktop/src-tauri"), { recursive: true });
  for (const file of [
    "scripts/desktop-release-preflight.mjs",
    "scripts/desktop-updater-config.mjs",
    "apps/desktop/package.json",
    "apps/desktop/src-tauri/tauri.conf.json",
    "apps/desktop/src-tauri/tauri.macos.conf.json",
    "apps/desktop/src-tauri/tauri.linux.conf.json"
  ]) {
    writeFileSync(join(root, file), readFileSync(join(repoRoot, file)));
  }
  return root;
}

test("fingerprint parsing normalizes valid SHA-256 digests and rejects malformed input", () => {
  assert.equal(SYNTHETIC_PUBKEY_SHA256.length, 64);
  assert.equal(
    parseFingerprint(`sha256:${SYNTHETIC_PUBKEY_SHA256.toUpperCase()}`),
    SYNTHETIC_PUBKEY_SHA256
  );
  assert.equal(parseFingerprint("not-a-sha256"), null);
  assert.equal(parseFingerprint(""), null);
});

test("static config audit passes on repo and fails closed on hardcoded or divergent pubkeys", () => {
  const clean = auditUpdaterPublicKeyDefinitions({ repoRoot, env: cleanEnv() });
  assert.equal(clean.ok, true, clean.failures.join("\n"));

  const root = makeTempRepo();
  try {
    // Hardcoding a pubkey in a platform override config fails closed.
    const macosConfigPath = join(root, "apps/desktop/src-tauri/tauri.macos.conf.json");
    const macosConfig = JSON.parse(readFileSync(macosConfigPath, "utf8"));
    macosConfig.plugins.updater.pubkey = "synthetic-macos-only-key";
    writeFileSync(macosConfigPath, JSON.stringify(macosConfig, null, 2));

    const hardcoded = auditUpdaterPublicKeyDefinitions({ repoRoot: root, env: cleanEnv() });
    assert.equal(hardcoded.ok, false);
    assert.match(hardcoded.failures.join("\n"), /singleDefinition/);

    // Defining a second different pubkey in another platform config triggers divergence too.
    writeFileSync(
      join(root, "apps/desktop/src-tauri/tauri.windows.conf.json"),
      JSON.stringify({ plugins: { updater: { pubkey: "synthetic-windows-only-key" } } })
    );
    const diverged = auditUpdaterPublicKeyDefinitions({ repoRoot: root, env: cleanEnv() });
    assert.equal(diverged.ok, false);
    assert.match(diverged.failures.join("\n"), /divergence/);
    assert.ok(!diverged.failures.join("\n").includes("synthetic-macos-only-key"));
    assert.ok(!diverged.failures.join("\n").includes("synthetic-windows-only-key"));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("per-OS updater public key env variables fail closed", () => {
  const audit = auditUpdaterPublicKeyDefinitions({
    repoRoot,
    env: cleanEnv({
      KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
      KOUSHI_WINDOWS_UPDATER_PUBLIC_KEY: "synthetic-other-key"
    })
  });
  assert.equal(audit.ok, false);
  assert.match(audit.failures.join("\n"), /KOUSHI_WINDOWS_UPDATER_PUBLIC_KEY/);
});

test("validateUpdaterTrustMaterial fails closed when pubkey, private key, password, or expected fingerprint is missing or mismatched", () => {
  const missingAll = validateUpdaterTrustMaterial({
    repoRoot,
    env: cleanEnv(),
    requireSigning: true,
    requirePassword: true,
    requireExpectedFingerprint: true
  });
  assert.equal(missingAll.ok, false);
  assert.match(missingAll.failures.join("\n"), /KOUSHI_UPDATER_PUBLIC_KEY/);
  assert.match(missingAll.failures.join("\n"), /TAURI_SIGNING_PRIVATE_KEY/);
  assert.match(missingAll.failures.join("\n"), /TAURI_SIGNING_PRIVATE_KEY_PASSWORD/);
  assert.match(missingAll.failures.join("\n"), /updater\.pubkey\.fingerprint/);

  const missingPrivateKey = validateUpdaterTrustMaterial({
    repoRoot,
    env: cleanEnv({
      KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
      KOUSHI_UPDATER_PUBLIC_KEY_SHA256: SYNTHETIC_PUBKEY_SHA256,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
    }),
    requireSigning: true,
    requirePassword: true,
    requireExpectedFingerprint: true
  });
  assert.equal(missingPrivateKey.ok, false);
  assert.match(missingPrivateKey.failures.join("\n"), /TAURI_SIGNING_PRIVATE_KEY/);

  const wrongFingerprint = validateUpdaterTrustMaterial({
    repoRoot,
    env: cleanEnv({
      KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
      KOUSHI_UPDATER_PUBLIC_KEY_SHA256: OTHER_PUBKEY_SHA256,
      TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
    }),
    requireSigning: true,
    requirePassword: true,
    requireExpectedFingerprint: true
  });
  assert.equal(wrongFingerprint.ok, false);
  assert.match(wrongFingerprint.failures.join("\n"), /does not match expected/);
  assert.ok(!wrongFingerprint.failures.join("\n").includes(SYNTHETIC_SIGNING_KEY));
  assert.ok(!wrongFingerprint.failures.join("\n").includes(SYNTHETIC_SIGNING_UNLOCK));

  const matching = validateUpdaterTrustMaterial({
    repoRoot,
    env: cleanEnv({
      KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
      KOUSHI_UPDATER_PUBLIC_KEY_SHA256: SYNTHETIC_PUBKEY_SHA256,
      TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
    }),
    requireSigning: true,
    requirePassword: true,
    requireExpectedFingerprint: true
  });
  assert.equal(matching.ok, true, matching.failures.join("\n"));
  assert.equal(matching.fingerprint, SYNTHETIC_PUBKEY_SHA256);
});

test("committed fingerprint file is honored and conflicts with env fingerprint fail closed", () => {
  const root = makeTempRepo();
  try {
    writeFileSync(
      join(root, UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH),
      `# Expected shared updater public key SHA-256\n${SYNTHETIC_PUBKEY_SHA256}\n`
    );

    const fileOnly = validateUpdaterTrustMaterial({
      repoRoot: root,
      env: cleanEnv({
        KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
        TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
      }),
      requireSigning: true,
      requirePassword: true,
      requireExpectedFingerprint: true
    });
    assert.equal(fileOnly.ok, true, fileOnly.failures.join("\n"));

    const conflict = validateUpdaterTrustMaterial({
      repoRoot: root,
      env: cleanEnv({
        KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
        KOUSHI_UPDATER_PUBLIC_KEY_SHA256: OTHER_PUBKEY_SHA256,
        TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
      }),
      requireSigning: true,
      requirePassword: true,
      requireExpectedFingerprint: true
    });
    assert.equal(conflict.ok, false);
    assert.match(conflict.failures.join("\n"), /conflicting expected fingerprints/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Windows updater preflight fails closed on missing/mismatched keys and emits fingerprint output", () => {
  const missing = spawnSync(
    process.execPath,
    ["scripts/desktop-release-preflight.mjs", "--windows-updater"],
    { cwd: repoRoot, encoding: "utf8", env: cleanEnv() }
  );
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /env\.KOUSHI_UPDATER_PUBLIC_KEY/);
  assert.match(missing.stderr, /env\.TAURI_SIGNING_PRIVATE_KEY/);
  assert.match(missing.stderr, /env\.TAURI_SIGNING_PRIVATE_KEY_PASSWORD/);
  assert.match(missing.stderr, /updater\.pubkey\.fingerprint/);

  const wrongPin = spawnSync(
    process.execPath,
    ["scripts/desktop-release-preflight.mjs", "--windows-updater"],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: cleanEnv({
        KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
        KOUSHI_UPDATER_PUBLIC_KEY_SHA256: OTHER_PUBKEY_SHA256,
        TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
      })
    }
  );
  assert.equal(wrongPin.status, 1);
  assert.match(wrongPin.stderr, /does not match expected/);
  assert.ok(!(wrongPin.stdout + wrongPin.stderr).includes(SYNTHETIC_SIGNING_KEY));
  assert.ok(!(wrongPin.stdout + wrongPin.stderr).includes(SYNTHETIC_SIGNING_UNLOCK));

  const outDir = mkdtempSync(join(tmpdir(), "koushi-gh-out-"));
  const githubOutputFile = join(outDir, "output.txt");
  try {
    writeFileSync(githubOutputFile, "");
    const ok = spawnSync(
      process.execPath,
      ["scripts/desktop-release-preflight.mjs", "--windows-updater", "--github-output"],
      {
        cwd: repoRoot,
        encoding: "utf8",
        env: cleanEnv({
          GITHUB_OUTPUT: githubOutputFile,
          KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
          KOUSHI_UPDATER_PUBLIC_KEY_SHA256: SYNTHETIC_PUBKEY_SHA256,
          TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
        })
      }
    );
    assert.equal(ok.status, 0, ok.stdout + ok.stderr);
    assert.match(ok.stdout, /ok updater\.pubkey\.configParity/);
    assert.equal(
      readFileSync(githubOutputFile, "utf8").trim(),
      `updater_pubkey_sha256=${SYNTHETIC_PUBKEY_SHA256}`
    );
    assert.ok(!(ok.stdout + ok.stderr).includes(SYNTHETIC_SIGNING_KEY));
    assert.ok(!(ok.stdout + ok.stderr).includes(SYNTHETIC_SIGNING_UNLOCK));
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
});

test("--disposable-updater-key works only for --windows-updater and still requires private key", () => {
  const rejectedOnMacos = spawnSync(
    process.execPath,
    ["scripts/desktop-release-preflight.mjs", "--macos-signing", "--disposable-updater-key"],
    { cwd: repoRoot, encoding: "utf8", env: cleanEnv() }
  );
  assert.equal(rejectedOnMacos.status, 1);

  const missingPrivate = spawnSync(
    process.execPath,
    ["scripts/desktop-release-preflight.mjs", "--windows-updater", "--disposable-updater-key"],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: cleanEnv({ KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY })
    }
  );
  assert.equal(missingPrivate.status, 1);
  assert.match(missingPrivate.stderr, /TAURI_SIGNING_PRIVATE_KEY/);

  const validDisposable = spawnSync(
    process.execPath,
    ["scripts/desktop-release-preflight.mjs", "--windows-updater", "--disposable-updater-key"],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: cleanEnv({
        KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
        TAURI_SIGNING_PRIVATE_KEY: "synthetic-disposable-key",
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ""
      })
    }
  );
  assert.equal(validDisposable.status, 0, validDisposable.stdout + validDisposable.stderr);
});

test("cross-platform fingerprint verifier accepts matching digests and rejects divergence", () => {
  assert.equal(
    assertMatchingUpdaterFingerprints([
      { platform: "macos", fingerprint: SYNTHETIC_PUBKEY_SHA256 },
      { platform: "windows", fingerprint: SYNTHETIC_PUBKEY_SHA256 }
    ]),
    SYNTHETIC_PUBKEY_SHA256
  );

  const matchCli = spawnSync(
    process.execPath,
    [
      "scripts/desktop-updater-config.mjs",
      "--verify-matching-fingerprints",
      "--macos",
      SYNTHETIC_PUBKEY_SHA256,
      "--windows",
      SYNTHETIC_PUBKEY_SHA256
    ],
    { cwd: repoRoot, encoding: "utf8" }
  );
  assert.equal(matchCli.status, 0, matchCli.stdout + matchCli.stderr);

  const divergeCli = spawnSync(
    process.execPath,
    [
      "scripts/desktop-updater-config.mjs",
      "--verify-matching-fingerprints",
      "--macos",
      SYNTHETIC_PUBKEY_SHA256,
      "--windows",
      OTHER_PUBKEY_SHA256
    ],
    { cwd: repoRoot, encoding: "utf8" }
  );
  assert.equal(divergeCli.status, 1);
  assert.match(divergeCli.stderr, /diverged/);

  const missingCli = spawnSync(
    process.execPath,
    [
      "scripts/desktop-updater-config.mjs",
      "--verify-matching-fingerprints",
      "--macos",
      SYNTHETIC_PUBKEY_SHA256,
      "--windows",
      ""
    ],
    { cwd: repoRoot, encoding: "utf8" }
  );
  assert.equal(missingCli.status, 1);
});

test("macOS and Windows build scripts embed the identical pubkey from one source and fail closed without signing key", () => {
  const sharedEnv = cleanEnv({
    KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
    KOUSHI_UPDATER_PUBLIC_KEY_SHA256: SYNTHETIC_PUBKEY_SHA256,
    TAURI_SIGNING_PRIVATE_KEY: SYNTHETIC_SIGNING_KEY,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
  });

  const macos = spawnSync(
    process.execPath,
    ["scripts/desktop-build-dmg.mjs", "--print-command", "--signed"],
    { cwd: repoRoot, encoding: "utf8", env: sharedEnv }
  );
  assert.equal(macos.status, 0, macos.stdout + macos.stderr);
  const windows = spawnSync(
    process.execPath,
    ["scripts/desktop-build-windows.mjs", "--print-command", "--updater"],
    { cwd: repoRoot, encoding: "utf8", env: sharedEnv }
  );
  assert.equal(windows.status, 0, windows.stdout + windows.stderr);

  const macosConfig = JSON.parse(macos.stdout.match(/--config (.+)/)?.[1] ?? "null");
  const windowsConfig = JSON.parse(windows.stdout.match(/--config (.+)/)?.[1] ?? "null");
  assert.equal(macosConfig.plugins.updater.pubkey, SYNTHETIC_PUBKEY);
  assert.equal(windowsConfig.plugins.updater.pubkey, SYNTHETIC_PUBKEY);
  assert.equal(macosConfig.plugins.updater.pubkey, windowsConfig.plugins.updater.pubkey);

  // Missing signing private key must fail closed for both macOS and Windows.
  const noPrivateKey = cleanEnv({
    KOUSHI_UPDATER_PUBLIC_KEY: SYNTHETIC_PUBKEY,
    KOUSHI_UPDATER_PUBLIC_KEY_SHA256: SYNTHETIC_PUBKEY_SHA256,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: SYNTHETIC_SIGNING_UNLOCK
  });
  const macosNoKey = spawnSync(
    process.execPath,
    ["scripts/desktop-build-dmg.mjs", "--print-command", "--signed"],
    { cwd: repoRoot, encoding: "utf8", env: noPrivateKey }
  );
  assert.equal(macosNoKey.status, 1);
  assert.match(macosNoKey.stderr, /TAURI_SIGNING_PRIVATE_KEY/);

  const windowsNoKey = spawnSync(
    process.execPath,
    ["scripts/desktop-build-windows.mjs", "--print-command", "--updater"],
    { cwd: repoRoot, encoding: "utf8", env: noPrivateKey }
  );
  assert.equal(windowsNoKey.status, 1);
  assert.match(windowsNoKey.stderr, /TAURI_SIGNING_PRIVATE_KEY/);

  // Normal local unsigned builds carry no updater pubkey.
  const unsignedConfig = withUpdaterConfig({}, { repoRoot, env: cleanEnv(), enableUpdater: false });
  assert.equal(unsignedConfig.plugins?.updater?.pubkey, undefined);
});
