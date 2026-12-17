#!/usr/bin/env node
// Shared Tauri updater key and config definition for macOS and Windows (#1335).
//
// Both macOS and Windows share ONE Tauri updater keypair and ONE build-time
// public-key injection path (`KOUSHI_UPDATER_PUBLIC_KEY`). Neither platform
// may hardcode a static `plugins.updater.pubkey` or define an OS-specific
// public-key variable. Production signed builds fail closed when the public
// key, expected SHA-256 fingerprint, or signing private key/password is
// missing or mismatched. Never print raw key material or signing secrets.

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const UPDATER_PUBLIC_KEY_ENV = "KOUSHI_UPDATER_PUBLIC_KEY";
export const UPDATER_PUBLIC_KEY_FINGERPRINT_ENV = "KOUSHI_UPDATER_PUBLIC_KEY_SHA256";
export const UPDATER_PRIVATE_KEY_ENV = "TAURI_SIGNING_PRIVATE_KEY";
export const UPDATER_PRIVATE_KEY_PASSWORD_ENV = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD";
export const UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH =
  "apps/desktop/src-tauri/updater-pubkey.sha256";

const HEX_SHA256_RE = /^(?:sha256:)?([0-9a-fA-F]{64})$/;
const TAURI_CONFIG_FILE_RE = /^tauri(?:\.[^.]+)?\.conf\.json$/;
const DUPLICATE_PUBKEY_ENV_RE = /UPDATER_PUBLIC_KEY/i;

export function updaterPublicKeyFingerprint(publicKey) {
  const trimmed = String(publicKey ?? "").trim();
  if (!trimmed) {
    throw new Error("cannot compute fingerprint of an empty updater public key");
  }
  return createHash("sha256").update(trimmed, "utf8").digest("hex");
}

export function parseFingerprint(raw) {
  const trimmed = String(raw ?? "").trim();
  const match = HEX_SHA256_RE.exec(trimmed);
  return match ? match[1].toLowerCase() : null;
}

export function readRecordedExpectedFingerprint({ repoRoot, env = process.env } = {}) {
  const envRaw = env[UPDATER_PUBLIC_KEY_FINGERPRINT_ENV]?.trim() ?? "";
  let envFingerprint = null;
  if (envRaw) {
    envFingerprint = parseFingerprint(envRaw);
    if (!envFingerprint) {
      return {
        ok: false,
        fingerprint: null,
        source: null,
        error: `env.${UPDATER_PUBLIC_KEY_FINGERPRINT_ENV}: must be a 64-character SHA-256 hex digest (optional sha256: prefix)`
      };
    }
  }

  let fileFingerprint = null;
  if (repoRoot) {
    const filePath = join(repoRoot, UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH);
    if (existsSync(filePath)) {
      const lines = readFileSync(filePath, "utf8")
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter((line) => line.length > 0 && !line.startsWith("#"));
      if (lines.length > 1) {
        return {
          ok: false,
          fingerprint: null,
          source: null,
          error: `${UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH}: expected at most one SHA-256 fingerprint line, found ${lines.length}`
        };
      }
      if (lines.length === 1) {
        fileFingerprint = parseFingerprint(lines[0]);
        if (!fileFingerprint) {
          return {
            ok: false,
            fingerprint: null,
            source: null,
            error: `${UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH}: must contain a 64-character SHA-256 hex digest`
          };
        }
      }
    }
  }

  if (fileFingerprint && envFingerprint && fileFingerprint !== envFingerprint) {
    return {
      ok: false,
      fingerprint: null,
      source: null,
      error:
        `updater.pubkey.fingerprint: conflicting expected fingerprints between ` +
        `${UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH} (${fileFingerprint}) and ` +
        `env.${UPDATER_PUBLIC_KEY_FINGERPRINT_ENV} (${envFingerprint})`
    };
  }

  if (fileFingerprint && envFingerprint) {
    return {
      ok: true,
      fingerprint: fileFingerprint,
      source: `${UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH} and env.${UPDATER_PUBLIC_KEY_FINGERPRINT_ENV}`,
      error: null
    };
  }
  if (fileFingerprint) {
    return {
      ok: true,
      fingerprint: fileFingerprint,
      source: UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH,
      error: null
    };
  }
  if (envFingerprint) {
    return {
      ok: true,
      fingerprint: envFingerprint,
      source: `env.${UPDATER_PUBLIC_KEY_FINGERPRINT_ENV}`,
      error: null
    };
  }
  return { ok: true, fingerprint: null, source: null, error: null };
}

export function auditUpdaterPublicKeyDefinitions({ repoRoot, env = process.env } = {}) {
  const failures = [];
  const notes = [];
  const staticDefinitions = [];

  if (repoRoot) {
    const tauriDir = join(repoRoot, "apps", "desktop", "src-tauri");
    if (existsSync(tauriDir)) {
      const configFiles = readdirSync(tauriDir)
        .filter((name) => TAURI_CONFIG_FILE_RE.test(name))
        .sort();
      for (const fileName of configFiles) {
        const relPath = `apps/desktop/src-tauri/${fileName}`;
        const parsed = JSON.parse(readFileSync(join(tauriDir, fileName), "utf8"));
        const rawPubkey = parsed?.plugins?.updater?.pubkey;
        if (typeof rawPubkey === "string" && rawPubkey.trim().length > 0) {
          staticDefinitions.push({
            file: relPath,
            fingerprint: updaterPublicKeyFingerprint(rawPubkey)
          });
          failures.push(
            `updater.pubkey.singleDefinition: ${relPath} must not hardcode plugins.updater.pubkey; ` +
              `both macOS and Windows inject ${UPDATER_PUBLIC_KEY_ENV} through scripts/desktop-updater-config.mjs`
          );
        }
      }
    }
  }

  const envPubkey = env[UPDATER_PUBLIC_KEY_ENV]?.trim() ?? "";
  const allFingerprints = new Map();
  for (const def of staticDefinitions) {
    allFingerprints.set(def.file, def.fingerprint);
  }
  if (envPubkey) {
    allFingerprints.set(`env.${UPDATER_PUBLIC_KEY_ENV}`, updaterPublicKeyFingerprint(envPubkey));
  }
  const distinctFingerprints = new Set(allFingerprints.values());
  if (distinctFingerprints.size > 1) {
    const summary = [...allFingerprints.entries()]
      .map(([source, fp]) => `${source}=${fp}`)
      .join(", ");
    failures.push(
      `updater.pubkey.divergence: multiple distinct updater public keys are defined (${summary})`
    );
  }

  const forbiddenEnvNames = Object.keys(env)
    .filter(
      (name) =>
        name !== UPDATER_PUBLIC_KEY_ENV &&
        name !== UPDATER_PUBLIC_KEY_FINGERPRINT_ENV &&
        DUPLICATE_PUBKEY_ENV_RE.test(name) &&
        String(env[name] ?? "").trim().length > 0
    )
    .sort();
  for (const envName of forbiddenEnvNames) {
    failures.push(
      `env.${envName}: per-OS or duplicate updater public key variable is forbidden; ` +
        `macOS and Windows must share ${UPDATER_PUBLIC_KEY_ENV}`
    );
  }

  if (failures.length === 0) {
    notes.push(
      "ok updater.pubkey.singleDefinition: no hardcoded or per-OS updater public keys in Tauri configs or environment"
    );
  }

  return { ok: failures.length === 0, failures, notes };
}

export function validateUpdaterTrustMaterial({
  repoRoot,
  env = process.env,
  requireSigning = false,
  requirePassword = true,
  requireExpectedFingerprint = false,
  disposableKey = false
} = {}) {
  const failures = [];
  const notes = [];

  const definitionAudit = auditUpdaterPublicKeyDefinitions({ repoRoot, env });
  failures.push(...definitionAudit.failures);
  notes.push(...definitionAudit.notes);

  const recorded = readRecordedExpectedFingerprint({ repoRoot, env });
  if (!recorded.ok) {
    failures.push(recorded.error);
  }

  const publicKey = env[UPDATER_PUBLIC_KEY_ENV]?.trim() ?? "";
  const privateKey = env[UPDATER_PRIVATE_KEY_ENV]?.trim() ?? "";
  const password = env[UPDATER_PRIVATE_KEY_PASSWORD_ENV]?.trim() ?? "";
  const fingerprint = publicKey ? updaterPublicKeyFingerprint(publicKey) : null;

  if (requireSigning) {
    if (publicKey) {
      notes.push(`ok env.${UPDATER_PUBLIC_KEY_ENV}: shared updater public key configured`);
    } else {
      failures.push(
        `env.${UPDATER_PUBLIC_KEY_ENV}: required to embed and verify signed desktop updates`
      );
    }

    if (privateKey) {
      notes.push(`ok env.${UPDATER_PRIVATE_KEY_ENV}: updater signing private key configured`);
    } else {
      failures.push(
        `env.${UPDATER_PRIVATE_KEY_ENV}: required to sign updater artifacts (fail closed; no unsigned updater artifact may be produced)`
      );
    }

    if (requirePassword && !disposableKey) {
      if (password) {
        notes.push(
          `ok env.${UPDATER_PRIVATE_KEY_PASSWORD_ENV}: updater signing key password configured`
        );
      } else {
        failures.push(
          `env.${UPDATER_PRIVATE_KEY_PASSWORD_ENV}: required to unlock the shared updater signing key`
        );
      }
    }

    if (!disposableKey && recorded.ok) {
      if (recorded.fingerprint) {
        if (fingerprint && fingerprint !== recorded.fingerprint) {
          failures.push(
            `updater.pubkey.fingerprint: ${UPDATER_PUBLIC_KEY_ENV} SHA-256 (${fingerprint}) ` +
              `does not match expected ${recorded.source} (${recorded.fingerprint}); ` +
              `do not rotate the shared updater key without an approved migration plan`
          );
        } else if (fingerprint) {
          notes.push(
            `ok updater.pubkey.fingerprint: matches ${recorded.source} (${fingerprint})`
          );
        }
      } else if (requireExpectedFingerprint) {
        failures.push(
          `updater.pubkey.fingerprint: expected updater public-key SHA-256 fingerprint is missing; ` +
            `configure ${UPDATER_PUBLIC_KEY_FINGERPRINT_ENV} or commit ${UPDATER_PUBLIC_KEY_FINGERPRINT_RELPATH}`
        );
      }
    } else if (disposableKey && fingerprint) {
      notes.push(
        `ok updater.pubkey.fingerprint: disposable trial key (${fingerprint}); production pin check skipped`
      );
    }
  } else if (recorded.ok && recorded.fingerprint) {
    notes.push(
      `ok updater.pubkey.expectedFingerprint: recorded in ${recorded.source} (${recorded.fingerprint})`
    );
  }

  return {
    ok: failures.length === 0,
    failures,
    notes,
    publicKey,
    fingerprint,
    expectedFingerprint: recorded.fingerprint,
    expectedFingerprintSource: recorded.source
  };
}

export function withUpdaterConfig(
  baseConfig = {},
  {
    repoRoot,
    env = process.env,
    enableUpdater = false,
    requirePassword = true,
    requireExpectedFingerprint = false,
    disposableKey = false,
    explicitDisableCreateUpdaterArtifacts = false
  } = {}
) {
  const validation = validateUpdaterTrustMaterial({
    repoRoot,
    env,
    requireSigning: enableUpdater,
    requirePassword,
    requireExpectedFingerprint,
    disposableKey
  });
  if (!validation.ok) {
    const error = new Error(validation.failures.join("\n"));
    error.failures = validation.failures;
    throw error;
  }

  if (!enableUpdater) {
    if (!explicitDisableCreateUpdaterArtifacts) {
      return { ...baseConfig };
    }
    return {
      ...baseConfig,
      bundle: {
        ...(baseConfig.bundle ?? {}),
        createUpdaterArtifacts: false
      }
    };
  }

  const merged = {
    ...baseConfig,
    bundle: {
      ...(baseConfig.bundle ?? {}),
      createUpdaterArtifacts: true
    },
    plugins: {
      ...(baseConfig.plugins ?? {}),
      updater: {
        ...(baseConfig.plugins?.updater ?? {}),
        pubkey: validation.publicKey
      }
    }
  };

  if (merged.plugins.updater.pubkey !== validation.publicKey) {
    throw new Error("updater.pubkey.embed: embedded pubkey diverged from KOUSHI_UPDATER_PUBLIC_KEY");
  }
  return merged;
}

export function assertMatchingUpdaterFingerprints(entries) {
  if (!Array.isArray(entries) || entries.length < 2) {
    throw new Error("updater.pubkey.crossPlatform: at least two platform fingerprints are required");
  }
  const normalized = [];
  for (const { platform, fingerprint } of entries) {
    const parsed = parseFingerprint(fingerprint);
    if (!parsed) {
      throw new Error(
        `updater.pubkey.crossPlatform: missing or invalid SHA-256 fingerprint for ${platform}`
      );
    }
    normalized.push({ platform, fingerprint: parsed });
  }
  const unique = new Set(normalized.map((entry) => entry.fingerprint));
  if (unique.size !== 1) {
    const detail = normalized.map((entry) => `${entry.platform}=${entry.fingerprint}`).join(", ");
    throw new Error(
      `updater.pubkey.crossPlatform: macOS and Windows updater public keys diverged (${detail})`
    );
  }
  return normalized[0].fingerprint;
}

function optionValue(argv, name) {
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === name) {
      return argv[index + 1] ?? "";
    }
    if (arg.startsWith(`${name}=`)) {
      return arg.slice(name.length + 1);
    }
  }
  return "";
}

function runCli() {
  const argv = process.argv.slice(2);
  if (argv.includes("--verify-matching-fingerprints")) {
    const macos = optionValue(argv, "--macos");
    const windows = optionValue(argv, "--windows");
    try {
      const fingerprint = assertMatchingUpdaterFingerprints([
        { platform: "macos", fingerprint: macos },
        { platform: "windows", fingerprint: windows }
      ]);
      console.log(
        `ok updater.pubkey.crossPlatform: macOS and Windows share SHA-256 ${fingerprint}`
      );
      process.exit(0);
    } catch (error) {
      console.error(`desktop-updater-config: ${error.message}`);
      process.exit(1);
    }
  }

  console.log(
    "Usage: node scripts/desktop-updater-config.mjs --verify-matching-fingerprints --macos <sha256> --windows <sha256>"
  );
  process.exit(argv.includes("--help") ? 0 : 1);
}

const isDirectExecution =
  process.argv[1] &&
  resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));
if (isDirectExecution) {
  runCli();
}
