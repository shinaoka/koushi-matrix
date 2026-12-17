import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { expect, test } from "vitest";
import { repoRoot } from "./releaseTestSupport";

function cleanUpdaterEnv(): NodeJS.ProcessEnv {
  const environment = { ...process.env };
  delete environment.KOUSHI_UPDATER_PUBLIC_KEY;
  delete environment.KOUSHI_UPDATER_PUBLIC_KEY_SHA256;
  delete environment.TAURI_SIGNING_PRIVATE_KEY;
  delete environment.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
  return environment;
}

test("Windows updater build requires trust material, matches macOS pubkey, and emits no private key", () => {
  const environment = cleanUpdaterEnv();
  const args = ["scripts/desktop-build-windows.mjs", "--print-command", "--updater"];

  const missing = spawnSync(process.execPath, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: environment
  });
  expect(missing.status).toBe(1);
  expect(missing.stderr).toContain("KOUSHI_UPDATER_PUBLIC_KEY");
  expect(missing.stderr).toContain("TAURI_SIGNING_PRIVATE_KEY");
  expect(missing.stderr).toContain("TAURI_SIGNING_PRIVATE_KEY_PASSWORD");

  const expectedFingerprint = createHash("sha256")
    .update("synthetic-public-key", "utf8")
    .digest("hex");
  const wrongFingerprint = createHash("sha256")
    .update("synthetic-other-key", "utf8")
    .digest("hex");

  const mismatched = spawnSync(process.execPath, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      ...environment,
      KOUSHI_UPDATER_PUBLIC_KEY: "synthetic-public-key",
      KOUSHI_UPDATER_PUBLIC_KEY_SHA256: wrongFingerprint,
      TAURI_SIGNING_PRIVATE_KEY: "synthetic-private-key",
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "synthetic-password"
    }
  });
  expect(mismatched.status).toBe(1);
  expect(mismatched.stderr).toContain("does not match expected");
  expect(mismatched.stdout + mismatched.stderr).not.toContain("synthetic-private-key");
  expect(mismatched.stdout + mismatched.stderr).not.toContain("synthetic-password");

  const configuredEnv = {
    ...environment,
    KOUSHI_UPDATER_PUBLIC_KEY: "synthetic-public-key",
    KOUSHI_UPDATER_PUBLIC_KEY_SHA256: expectedFingerprint,
    TAURI_SIGNING_PRIVATE_KEY: "synthetic-private-key",
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "synthetic-password"
  };
  const configured = spawnSync(process.execPath, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: configuredEnv
  });
  expect(configured.status).toBe(0);
  const config = JSON.parse(configured.stdout.match(/--config (.+)/)?.[1] ?? "null");
  expect(config.bundle.createUpdaterArtifacts).toBe(true);
  expect(config.plugins.updater.pubkey).toBe("synthetic-public-key");
  expect(configured.stdout + configured.stderr).not.toContain("synthetic-private-key");
  expect(configured.stdout + configured.stderr).not.toContain("synthetic-password");

  const macos = spawnSync(
    process.execPath,
    ["scripts/desktop-build-dmg.mjs", "--print-command", "--signed"],
    { cwd: repoRoot, encoding: "utf8", env: configuredEnv }
  );
  expect(macos.status).toBe(0);
  const macosConfig = JSON.parse(macos.stdout.match(/--config (.+)/)?.[1] ?? "null");
  expect(config.plugins.updater.pubkey).toBe(macosConfig.plugins.updater.pubkey);
});

test("normal local Windows build without --updater stays notification-only without updater pubkey", () => {
  const local = spawnSync(
    process.execPath,
    ["scripts/desktop-build-windows.mjs", "--print-command"],
    { cwd: repoRoot, encoding: "utf8", env: cleanUpdaterEnv() }
  );
  expect(local.status).toBe(0);
  const config = JSON.parse(local.stdout.match(/--config (.+)/)?.[1] ?? "null");
  expect(config.plugins?.updater).toBeUndefined();
  expect(config.bundle?.createUpdaterArtifacts).toBeUndefined();
});
