#!/usr/bin/env node
import { chmodSync, closeSync, mkdirSync, openSync, writeFileSync } from "node:fs";
import { spawn, spawnSync } from "node:child_process";
import net from "node:net";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

export const SYNAPSE_QA_IMAGE_REPOSITORY = "koushi-synapse-local-qa";
export const SYNAPSE_QA_IMAGE_LABEL = "koushi.synapse-local-qa=1";
const STALE_DOCKER_IMAGE_AGE_MS = 24 * 60 * 60 * 1000;
const DOCKER_CLEANUP_TIMEOUT_MS = 15_000;
const DOCKER_CLEANUP_POLL_MS = 100;

/** @typedef {"tuwunel" | "synapse"} LocalHomeserverKind */

/**
 * @typedef {object} SynapseFixtureOptions
 * @property {boolean} [slidingSyncEnabled]
 */

/**
 * @typedef {LocalHomeserverKind | "both"}
 *   HomeserverSelection
 */

export function minimalEnvironment() {
  const env = {};
  for (const key of [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
    "RUSTC_WRAPPER",
    "RUSTFLAGS",
    // kache records dependency digests for `kache why-miss` when this is set (AGENTS.md).
    "KACHE_EXPLAIN_MISS",
    // Rootless Docker daemons are commonly selected via DOCKER_HOST, DOCKER_CONTEXT, or DOCKER_CONFIG.
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "TERM"
  ]) {
    if (process.env[key] !== undefined) {
      env[key] = process.env[key];
    }
  }
  return env;
}

export function checkInstalledHomeserver(name) {
  if (name === "synapse") {
    checkDockerAvailable();
    return;
  }

  const result = spawnSync(name, ["--version"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment(),
    stdio: "ignore"
  });
  if (result.status !== 0) {
    throw new Error(`${name} is not installed or not runnable with --version`);
  }
}

function checkDockerAvailable() {
  const version = spawnSync("docker", ["--version"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment(),
    stdio: "ignore"
  });
  if (version.status !== 0) {
    throw new Error("docker is not installed or not runnable with --version");
  }

  const info = spawnSync("docker", ["info"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment(),
    stdio: "ignore"
  });
  if (info.status !== 0) {
    throw new Error("docker daemon is not available for local Synapse QA");
  }
}

export function tuwunelConfig({ serverName, port, dataDir }) {
  return `[global]
server_name = ${tomlString(serverName)}
database_path = ${tomlString(dataDir)}
address = ["127.0.0.1"]
port = ${port}
new_user_displayname_suffix = ""
allow_registration = true
yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = true
allow_federation = false
allow_room_creation = true
trusted_servers = []

# Scenarios sign in the same identity repeatedly. Tuwunel mirrors Synapse's
# default of five successful sign-ins per account, so a sixth login is refused
# and the SDK retries until the QA deadline. Match the Synapse fixture instead.
[global.rate_limiting.login.account]
per_second = 1000
burst_count = 1000

[global.rate_limiting.login.address]
per_second = 1000
burst_count = 1000

[global.rate_limiting.login.failed]
per_second = 1000
burst_count = 1000
`;
}

/**
 * @typedef {"intrinsic" | "synapse_experimental_feature" | "unsupported"}
 *   SimplifiedSlidingSyncConfiguration
 */

/**
 * @typedef {object} SimplifiedSlidingSyncCapability
 * @property {"org.matrix.simplified_msc3575"} unstableFeature
 * @property {boolean} enabled
 * @property {SimplifiedSlidingSyncConfiguration} configuration
 */

/**
 * @typedef {object} MultiReaderReceiptsCapability
 * @property {boolean} supported Whether the Simplified Sliding Sync receipts
 *   extension can report more than one reader for the same event.
 * @property {string} limitation Private-data-free reason token when
 *   `supported` is false.
 */

/**
 * @typedef {object} HomeserverFixtureCapabilities
 * @property {SimplifiedSlidingSyncCapability} simplifiedSlidingSync
 * @property {MultiReaderReceiptsCapability} multiReaderReceipts
 */

/**
 * @param {LocalHomeserverKind} serverKind
 * @param {SynapseFixtureOptions} [options]
 * @returns {HomeserverFixtureCapabilities}
 */
export function homeserverFixtureCapabilities(
  serverKind,
  { slidingSyncEnabled = true } = {}
) {
  /** @type {SimplifiedSlidingSyncConfiguration} */
  let configuration;
  let enabled;
  if (serverKind === "tuwunel") {
    configuration = "intrinsic";
    enabled = true;
  } else if (serverKind === "synapse") {
    configuration = "synapse_experimental_feature";
    enabled = slidingSyncEnabled;
  } else {
    throw new Error(`unknown local homeserver kind: ${serverKind}`);
  }

  // Both pinned servers report the full receipt population. Tuwunel before
  // 2.0 packed every receipt of one event into a single user (fixed upstream
  // in 2.0.0); the avatar fixture re-checks this on every run, so a server
  // that regresses fails the lane. See docs/agents/troubleshooting.md.
  const multiReaderReceipts = { supported: true, limitation: "" };

  return {
    simplifiedSlidingSync: {
      unstableFeature: "org.matrix.simplified_msc3575",
      enabled,
      configuration
    },
    multiReaderReceipts
  };
}

/**
 * @param {HomeserverSelection} value Requested CLI homeserver selection.
 * @returns {LocalHomeserverKind[]} Concrete homeserver fixtures to run.
 */
export function selectedServers(value) {
  if (value === "both") {
    return ["tuwunel", "synapse"];
  }
  if (value === "tuwunel" || value === "synapse") {
    return [value];
  }
  throw new Error("--server must be tuwunel, synapse, or both");
}

export function startHomeserver(serverKind, configPath, logPath, options = {}) {
  // Redirect child stdout/stderr directly to the log file descriptor instead of
  // piping through Node's event loop: desktop-headless-local-qa runs cargo via
  // spawnSync, which blocks the event loop and otherwise fills the OS pipe /
  // container stdio buffer (~1.3 MiB on Synapse --scenario=all) and deadlocks
  // the homeserver mid-run (#2422).
  const logFd = openSync(logPath, "a");
  try {
    return startHomeserverProcess(serverKind, configPath, { ...options, logFd });
  } finally {
    closeSync(logFd);
  }
}

function startHomeserverProcess(serverKind, configPath, options) {
  if (serverKind === "tuwunel") {
    return spawn("tuwunel", ["--config", configPath], {
      cwd: repoRoot,
      env: minimalEnvironment(),
      stdio: ["ignore", options.logFd, options.logFd]
    });
  }
  if (serverKind === "synapse") {
    return startSynapseHomeserver(configPath, options);
  }
  throw new Error(`unknown local homeserver kind: ${serverKind}`);
}

function startSynapseHomeserver(
  configPath,
  { serverName, port, dataDir, slidingSyncEnabled = true, logFd }
) {
  if (!serverName || !port || !dataDir) {
    throw new Error("Synapse local QA requires serverName, port, and dataDir");
  }
  checkDockerAvailable();
  cleanupStaleDockerImages();

  const runDir = dirname(configPath);
  mkdirSync(dataDir, { recursive: true });
  const entrypointPath = resolve(runDir, "synapse-local-qa-start.sh");
  const dockerfilePath = resolve(runDir, "Dockerfile.synapse-local-qa");
  writeFileSync(entrypointPath, synapseEntrypoint({ slidingSyncEnabled }), { mode: 0o770 });
  chmodSync(entrypointPath, 0o770);
  writeFileSync(dockerfilePath, synapseDockerfile());

  const imageTag = `${SYNAPSE_QA_IMAGE_REPOSITORY}:${process.pid}-${Date.now()}`;
  const owner = registerActiveDockerRun({ koushiDockerImageTag: imageTag });
  const build = spawnSync(
    "docker",
    ["build", "-q", "--label", SYNAPSE_QA_IMAGE_LABEL, "-t", imageTag, "-f", dockerfilePath, runDir],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: minimalEnvironment(),
      maxBuffer: 10 * 1024 * 1024
    }
  );
  if (build.status !== 0) {
    unregisterActiveDockerRun(owner);
    // Docker's stderr is never echoed (it can carry local paths); report only
    // an allow-listed failure kind so CI shows why the build failed.
    const kind = dockerBuildFailureKind(`${build.stderr ?? ""}\n${build.stdout ?? ""}`, build.error);
    const exit = build.signal ? `signal=${build.signal}` : `exit=${build.status}`;
    throw new Error(`local Synapse Docker image build failed (kind=${kind}, ${exit})`);
  }

  try {
    const containerName = `koushi-synapse-local-qa-${process.pid}-${Date.now()}`;
    const child = spawn(
      "docker",
      [
        "run",
        "--rm",
        ...synapseRuntimeIdentity({ rootless: dockerIsRootless() }),
        "--name",
        containerName,
        "-p",
        `127.0.0.1:${port}:8008`,
        "-v",
        `${dataDir}:/data`,
        "-e",
        `SYNAPSE_SERVER_NAME=${serverName}`,
        "-e",
        "SYNAPSE_REPORT_STATS=no",
        "-e",
        "SYNAPSE_HTTP_PORT=8008",
        "-e",
        "SYNAPSE_NO_TLS=1",
        imageTag
      ],
      {
        cwd: repoRoot,
        env: minimalEnvironment(),
        stdio: ["ignore", logFd, logFd]
      }
    );
    owner.koushiDockerContainerName = containerName;
    owner.child = child;
    child.koushiDockerContainerName = containerName;
    child.koushiDockerImageTag = imageTag;
    child.koushiDockerOwner = owner;
    return child;
  } catch (error) {
    try {
      removeDockerImage(imageTag);
    } finally {
      unregisterActiveDockerRun(owner);
    }
    throw error;
  }
}

/**
 * Whether `docker info --format '{{json .SecurityOptions}}'` (or plain
 * `{{.SecurityOptions}}`) reports a rootless Docker daemon.
 * @param {string | null | undefined} securityOptionsOutput
 * @returns {boolean}
 */
export function isRootlessDockerSecurityOptions(securityOptionsOutput) {
  const trimmed = String(securityOptionsOutput ?? "").trim();
  if (!trimmed) return false;
  let options;
  try {
    const parsed = JSON.parse(trimmed);
    options = Array.isArray(parsed) ? parsed : [];
  } catch {
    if (!trimmed.startsWith("[") || !trimmed.endsWith("]")) return false;
    options = trimmed.slice(1, -1).trim().split(/\s+/).filter(Boolean);
  }
  return options.some(
    (entry) =>
      typeof entry === "string" &&
      entry.split(",").some((part) => part.trim() === "name=rootless")
  );
}

/** @returns {boolean} whether the Docker daemon runs rootless. */
export function dockerIsRootless() {
  const info = spawnSync("docker", ["info", "--format", "{{json .SecurityOptions}}"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment()
  });
  return info.status === 0 && isRootlessDockerSecurityOptions(info.stdout);
}

/** Docker's numeric identity preserves ownership of retained host fixtures. */
export function synapseRuntimeIdentity({
  uid = process.getuid?.() ?? null,
  gid = process.getgid?.() ?? null,
  rootless = false
} = {}) {
  // Rootless Docker maps container root to the invoking host user. A numeric
  // host UID would land in a subordinate-UID range and could not write the
  // bind-mounted data directory, so run as container root (still the host user).
  if (rootless) return ["--user", "0:0", "-e", "UID=0", "-e", "GID=0"];
  // Windows Docker Desktop maps host bind permissions and has no POSIX IDs.
  if (uid === null || gid === null) return ["--user", "991:991"];
  const identity = ["--user", `${uid}:${gid}`];
  // Upstream defaults root to 991. Only root may request its explicit UID:
  // setting UID for non-root would make /start.py attempt chown and gosu.
  if (uid === 0) identity.push("-e", "UID=0", "-e", `GID=${gid}`);
  return identity;
}

/** Allow-listed `docker build` failure kinds, matched in order against its output. */
const DOCKER_BUILD_FAILURE_KINDS = [
  ["daemon_unavailable", /cannot connect to the docker daemon|permission denied while trying to connect|is the docker daemon running/i],
  ["buildx_missing", /buildx (?:component|plugin) is missing|buildkit is enabled but the buildx/i],
  ["registry_rate_limited", /toomanyrequests|too many requests|pull rate limit|rate limit exceeded/i],
  ["registry_auth", /unauthorized|authentication required|access denied|denied: |error getting credentials|credential helper|docker-credential-/i],
  ["manifest_unknown", /manifest unknown|manifest for .* not found|not found: manifest|no matching manifest/i],
  ["registry_network", /dial tcp|i\/o timeout|tls handshake|no such host|connection refused|connection reset|context deadline exceeded|temporary failure in name resolution|net\/http|eof$|server misbehaving|503 service unavailable|502 bad gateway|500 internal server error/im],
  ["disk_full", /no space left on device/i],
  ["dockerfile_step", /executor failed running|process ".*" did not complete successfully|failed to solve/i]
];

/**
 * Classifies a failed `docker build` without exposing its output.
 *
 * @param {string} output Combined stderr/stdout of the build.
 * @param {Error | undefined} [spawnError] spawnSync error, if the process did not run.
 * @returns {string} One allow-listed failure-kind token.
 */
export function dockerBuildFailureKind(output, spawnError) {
  if (spawnError) {
    return "spawn_failed";
  }
  for (const [kind, pattern] of DOCKER_BUILD_FAILURE_KINDS) {
    if (pattern.test(output)) {
      return kind;
    }
  }
  return "unknown";
}

/** Allow-listed Docker cleanup failure kinds, matched in order against its output. */
const DOCKER_CLEANUP_FAILURE_KINDS = [
  ["daemon_unavailable", /cannot connect to the docker daemon|permission denied while trying to connect|is the docker daemon running/i],
  ["permission_denied", /permission denied/i],
  ["image_in_use", /image is being used by (?:a )?(?:running |stopped )?container|container .* is using its referenced image/i],
  ["referenced_multiple_repositories", /image is referenced in multiple repositories/i],
  ["dependent_child_images", /image has dependent child images/i],
  ["not_found", /no such (?:image|container|object)/i]
];

/**
 * Classifies a failed Docker cleanup command without exposing its output.
 *
 * @param {string} output Combined stderr/stdout of the command.
 * @param {Error | undefined} [spawnError] spawnSync error, if the process did not run.
 * @returns {string} One allow-listed failure-kind token.
 */
export function dockerCleanupFailureKind(output, spawnError) {
  if (spawnError) {
    return spawnError.code === "ETIMEDOUT" ? "timeout" : "spawn_failed";
  }
  for (const [kind, pattern] of DOCKER_CLEANUP_FAILURE_KINDS) {
    if (pattern.test(output)) {
      return kind;
    }
  }
  return "unknown";
}

function runDockerCleanup(args, { timeout = 15_000 } = {}) {
  return spawnSync("docker", args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment(),
    maxBuffer: 10 * 1024 * 1024,
    timeout
  });
}

function dockerCleanupFailure(result) {
  return dockerCleanupFailureKind(
    `${result.stderr ?? ""}\n${result.stdout ?? ""}`,
    result.error
  );
}

function inspectDockerContainerState(containerName) {
  const result = runDockerCleanup(
    ["container", "inspect", "--format", "{{.Id}}", containerName],
    { timeout: 10_000 }
  );
  if (result.status === 0) return { exists: true };
  const kind = dockerCleanupFailure(result);
  if (kind === "not_found") return { exists: false };
  return { exists: false, failureKind: kind };
}

async function waitForContainerGone(
  containerName,
  { timeoutMs = DOCKER_CLEANUP_TIMEOUT_MS, pollMs = DOCKER_CLEANUP_POLL_MS } = {}
) {
  const deadline = Date.now() + timeoutMs;
  let removeAttempted = false;
  let lastFailureKind = null;
  for (;;) {
    const state = inspectDockerContainerState(containerName);
    if (state.failureKind) return { ok: false, kind: state.failureKind };
    if (!state.exists) return { ok: true };
    if (!removeAttempted) {
      removeAttempted = true;
      const remove = runDockerCleanup(["rm", "-f", containerName]);
      if (remove.status !== 0) {
        const kind = dockerCleanupFailure(remove);
        if (
          kind === "daemon_unavailable" ||
          kind === "permission_denied" ||
          kind === "spawn_failed" ||
          kind === "timeout"
        ) {
          return { ok: false, kind };
        }
        if (kind !== "not_found") lastFailureKind = kind;
      }
    }
    if (Date.now() >= deadline) {
      return { ok: false, kind: lastFailureKind ?? "container_not_removed" };
    }
    await sleep(pollMs);
  }
}

function removeDockerImage(imageTag) {
  const remove = runDockerCleanup(["image", "rm", imageTag], { timeout: 30_000 });
  if (remove.status === 0) return { ok: true };
  const kind = dockerCleanupFailure(remove);
  if (kind === "not_found") return { ok: true };
  return { ok: false, kind };
}

const activeDockerHomeservers = new Set();
let dockerSignalHandlersInstalled = false;
let dockerSignalCleanupStarted = false;

function onDockerSigint() {
  handleDockerSignal("SIGINT");
}

function onDockerSigterm() {
  handleDockerSignal("SIGTERM");
}

function installDockerSignalHandlers() {
  if (dockerSignalHandlersInstalled) return;
  dockerSignalHandlersInstalled = true;
  process.on("SIGINT", onDockerSigint);
  process.on("SIGTERM", onDockerSigterm);
}

function uninstallDockerSignalHandlers() {
  if (!dockerSignalHandlersInstalled) return;
  dockerSignalHandlersInstalled = false;
  process.off("SIGINT", onDockerSigint);
  process.off("SIGTERM", onDockerSigterm);
}

function handleDockerSignal(signal) {
  if (dockerSignalCleanupStarted) {
    process.exit(signal === "SIGINT" ? 130 : 143);
  }
  dockerSignalCleanupStarted = true;
  const owners = [...activeDockerHomeservers];
  Promise.allSettled(
    owners.map((owner) =>
      owner.child ? stopProcess(owner.child) : cleanupDockerHomeserver(owner)
    )
  ).then((results) => {
    for (const result of results) {
      if (result.status === "rejected") {
        console.error(result.reason?.message ?? "local Synapse Docker cleanup failed");
      }
    }
    process.exit(signal === "SIGINT" ? 130 : 143);
  });
}

function registerActiveDockerRun(owner) {
  activeDockerHomeservers.add(owner);
  installDockerSignalHandlers();
  return owner;
}

function unregisterActiveDockerRun(owner) {
  activeDockerHomeservers.delete(owner);
  if (activeDockerHomeservers.size === 0) {
    uninstallDockerSignalHandlers();
  }
}

/**
 * Removes the Synapse container (if still present) and then its labelled,
 * per-run image tag. Never touches an image without this run's tag.
 */
export async function cleanupDockerHomeserver(childOrOwner, options = {}) {
  const owner = childOrOwner?.koushiDockerOwner ?? childOrOwner;
  if (!owner) return;
  if (!owner.koushiDockerImageTag) {
    unregisterActiveDockerRun(owner);
    return;
  }
  if (!owner.koushiDockerCleanupPromise) {
    owner.koushiDockerCleanupPromise = (async () => {
      try {
        if (owner.koushiDockerContainerName) {
          const container = await waitForContainerGone(
            owner.koushiDockerContainerName,
            options
          );
          if (!container.ok) {
            throw new Error(`local Synapse Docker cleanup failed (kind=${container.kind})`);
          }
        }
        const image = removeDockerImage(owner.koushiDockerImageTag);
        if (!image.ok) {
          throw new Error(`local Synapse Docker cleanup failed (kind=${image.kind})`);
        }
      } finally {
        unregisterActiveDockerRun(owner);
      }
    })();
  }
  return owner.koushiDockerCleanupPromise;
}

/**
 * Removes only images carrying this QA label, older than a day, and not used
 * by any container. Never runs a general Docker prune.
 */
function parseDockerImageInspect(output) {
  const [createdLine, repoTagsLine = ""] = String(output ?? "").split("\t");
  const createdAt = Date.parse(createdLine.trim());
  let repoTags = [];
  try {
    const parsed = JSON.parse(repoTagsLine.trim() || "[]");
    if (Array.isArray(parsed)) {
      repoTags = parsed.filter(
        (tag) => typeof tag === "string" && tag !== "" && tag !== "<none>:<none>"
      );
    }
  } catch {
    repoTags = [];
  }
  return { createdAt, repoTags };
}

function synapseQaTagTimestampMs(tag) {
  const prefix = `${SYNAPSE_QA_IMAGE_REPOSITORY}:`;
  if (!tag.startsWith(prefix)) return null;
  const match = /^\d+-(\d+)$/.exec(tag.slice(prefix.length));
  if (!match) return null;
  const timestamp = Number(match[1]);
  return Number.isFinite(timestamp) ? timestamp : null;
}

export function cleanupStaleDockerImages({
  now = Date.now(),
  maxAgeMs = STALE_DOCKER_IMAGE_AGE_MS
} = {}) {
  const list = runDockerCleanup([
    "image", "ls",
    "--filter", `label=${SYNAPSE_QA_IMAGE_LABEL}`,
    "--no-trunc",
    "--format", "{{.ID}}"
  ]);
  if (list.status !== 0) {
    throw new Error(
      `local Synapse Docker stale image cleanup failed (kind=${dockerCleanupFailure(list)})`
    );
  }
  const imageIds = [...new Set(String(list.stdout ?? "").split(/\s+/).filter(Boolean))];
  for (const imageId of imageIds) {
    const inspect = runDockerCleanup(
      ["image", "inspect", "--format", "{{.Created}}\t{{json .RepoTags}}", imageId],
      { timeout: 10_000 }
    );
    if (inspect.status !== 0) {
      const kind = dockerCleanupFailure(inspect);
      if (kind === "not_found") continue;
      throw new Error(`local Synapse Docker stale image cleanup failed (kind=${kind})`);
    }
    const { createdAt, repoTags } = parseDockerImageInspect(inspect.stdout);
    if (!Number.isFinite(createdAt)) continue;
    const qaTagPrefix = `${SYNAPSE_QA_IMAGE_REPOSITORY}:`;
    const staleQaTags = repoTags
      .filter((tag) => tag.startsWith(qaTagPrefix))
      .filter((tag) => {
        const tagMs = synapseQaTagTimestampMs(tag);
        const referenceMs = tagMs === null ? createdAt : Math.max(createdAt, tagMs);
        return now - referenceMs > maxAgeMs;
      });
    if (repoTags.length === 0) {
      if (now - createdAt <= maxAgeMs) continue;
    } else if (staleQaTags.length === 0) {
      continue;
    }
    const containers = runDockerCleanup(
      [
        "container", "ls", "-a",
        "--filter", `ancestor=${imageId}`,
        "--format", "{{.ID}}"
      ],
      { timeout: 10_000 }
    );
    if (containers.status !== 0) {
      const kind = dockerCleanupFailure(containers);
      if (kind === "not_found") continue;
      throw new Error(`local Synapse Docker stale image cleanup failed (kind=${kind})`);
    }
    if (String(containers.stdout ?? "").trim() !== "") continue;
    if (repoTags.length > 0) {
      for (const tag of staleQaTags) {
        const remove = runDockerCleanup(["image", "rm", tag], { timeout: 30_000 });
        if (remove.status !== 0) {
          const kind = dockerCleanupFailure(remove);
          if (kind === "not_found") continue;
          throw new Error(`local Synapse Docker stale image cleanup failed (kind=${kind})`);
        }
      }
      continue;
    }
    const remove = runDockerCleanup(["image", "rm", imageId], { timeout: 30_000 });
    if (remove.status !== 0) {
      const kind = dockerCleanupFailure(remove);
      if (kind === "not_found") continue;
      throw new Error(`local Synapse Docker stale image cleanup failed (kind=${kind})`);
    }
  }
}

/** @returns {string} Dockerfile for the pinned local Synapse QA image. */
export function synapseDockerfile() {
  return `FROM docker.io/matrixdotorg/synapse:v1.157.0
COPY synapse-local-qa-start.sh /synapse-local-qa-start.sh
RUN chmod 755 /synapse-local-qa-start.sh
ENTRYPOINT ["/synapse-local-qa-start.sh"]
`;
}

/**
 * @param {SynapseFixtureOptions} [options] Requested Synapse fixture capabilities.
 * @returns {string} Entrypoint that creates and validates the requested fixture config.
 */
export function synapseEntrypoint({ slidingSyncEnabled = true } = {}) {
  return `#!/bin/bash
set -euo pipefail
export SYNAPSE_SERVER_NAME="\${SYNAPSE_SERVER_NAME:-localhost}"
export SYNAPSE_REPORT_STATS="\${SYNAPSE_REPORT_STATS:-no}"
if [ ! -f /data/homeserver.yaml ]; then
  /start.py migrate_config
  printf '\\n' >> /data/homeserver.yaml
  cat >> /data/homeserver.yaml <<'YAML'
enable_registration: true
enable_registration_without_verification: true
allow_public_rooms_without_auth: true
allow_public_rooms_over_federation: false
room_list_publication_rules:
  - action: allow
trusted_key_servers: []
rc_message:
  per_second: 1000
  burst_count: 1000
rc_room_creation:
  per_second: 1000
  burst_count: 1000
rc_registration:
  per_second: 1000
  burst_count: 1000
rc_login:
  address:
    per_second: 1000
    burst_count: 1000
  account:
    per_second: 1000
    burst_count: 1000
  failed_attempts:
    per_second: 1000
    burst_count: 1000
rc_admin_redaction:
  per_second: 1000
  burst_count: 1000
rc_joins:
  local:
    per_second: 1000
    burst_count: 1000
  remote:
    per_second: 1000
    burst_count: 1000
rc_joins_per_room:
  per_second: 1000
  burst_count: 1000
rc_invites:
  per_room:
    per_second: 1000
    burst_count: 1000
  per_user:
    per_second: 1000
    burst_count: 1000
  per_issuer:
    per_second: 1000
    burst_count: 1000
experimental_features:
  msc3266_enabled: true
YAML
fi
export KOUSHI_SYNAPSE_MSC3575_ENABLED=${slidingSyncEnabled ? "true" : "false"}
python3 - /data/homeserver.yaml <<'PYTHON'
import os
from pathlib import Path
import sys

import yaml

config_path = Path(sys.argv[1])
requested_value = os.environ["KOUSHI_SYNAPSE_MSC3575_ENABLED"]
if requested_value not in {"true", "false"}:
    raise RuntimeError("invalid simplified Sliding Sync fixture value")
expected = requested_value == "true"

with config_path.open("r", encoding="utf-8") as config_file:
    config = yaml.safe_load(config_file) or {}
if not isinstance(config, dict):
    raise RuntimeError("Synapse config root must be a mapping")
experimental_features = config.get("experimental_features")
if experimental_features is None:
    experimental_features = {}
elif not isinstance(experimental_features, dict):
    raise RuntimeError("Synapse experimental_features must be a mapping")
experimental_features["msc3575_enabled"] = expected
config["experimental_features"] = experimental_features

with config_path.open("w", encoding="utf-8") as config_file:
    yaml.safe_dump(config, config_file, sort_keys=False)
with config_path.open("r", encoding="utf-8") as config_file:
    loaded = yaml.safe_load(config_file) or {}
actual = loaded.get("experimental_features", {}).get("msc3575_enabled")
if type(actual) is not bool or actual != expected:
    raise RuntimeError("simplified Sliding Sync fixture value did not persist")
PYTHON
/start.py run
`;
}

export async function waitForHomeserver(homeserver, child, maxWaitMs, logPath) {
  const deadline = performance.now() + maxWaitMs;
  let lastError = "not attempted";
  while (performance.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`homeserver exited before readiness; see ${logPath}`);
    }
    let response;
    try {
      response = await fetch(`${homeserver}/_matrix/client/versions`, {
        signal: AbortSignal.timeout(Math.max(1, Math.ceil(deadline - performance.now())))
      });
    } catch (error) {
      lastError = error.message;
    }
    if (response?.ok) {
      const remainingMs = Math.ceil(deadline - performance.now());
      if (remainingMs <= 0) break;
      if (!child.koushiDockerContainerName) return;
      // Match the pinned Synapse native dispatcher's membership-table safety predicate.
      const probe = spawnSync("docker", ["exec", child.koushiDockerContainerName, "python3", "-c", `import sqlite3, sys
c = sqlite3.connect("file:/data/homeserver.db?mode=ro", uri=True, timeout=0)
pending = c.execute(
    "SELECT 1 FROM background_updates WHERE update_name IN (?, ?, ?) LIMIT 1",
    (
        "sliding_sync_prefill_joined_rooms_to_recalculate_table_bg_update",
        "sliding_sync_joined_rooms_bg_update",
        "sliding_sync_membership_snapshots_bg_update",
    ),
).fetchone()
sys.exit(2 if pending else 0)
`], { cwd: repoRoot, env: minimalEnvironment(), encoding: "utf8", timeout: remainingMs });
      if (probe.error || (probe.status !== 0 && probe.status !== 2)) {
        throw new Error("Synapse Sliding Sync readiness probe failed");
      }
      if (probe.status === 0 && performance.now() < deadline) return;
      lastError = probe.status === 2
        ? "Synapse Sliding Sync table migrations pending"
        : "Synapse Sliding Sync readiness deadline expired";
    } else if (response) {
      lastError = `HTTP ${response.status}`;
    }
    await sleep(Math.max(0, Math.min(500, deadline - performance.now())));
  }
  throw new Error(`homeserver did not become ready: ${lastError}; see ${logPath}`);
}

export async function registerUser(homeserver, username, password) {
  const body = {
    username,
    password,
    inhibit_login: false,
    auth: { type: "m.login.dummy" }
  };
  let response = await postJson(`${homeserver}/_matrix/client/v3/register`, body);
  if (response.status === 401 && response.json?.session) {
    response = await postJson(`${homeserver}/_matrix/client/v3/register`, {
      ...body,
      auth: { type: "m.login.dummy", session: response.json.session }
    });
  }
  if (response.status < 200 || response.status >= 300) {
    throw new Error(`register synthetic user ${username} failed with HTTP ${response.status}`);
  }
  return response.json ?? {};
}

export async function createRoom(homeserver, accessToken, body = {}) {
  const response = await fetch(`${homeserver}/_matrix/client/v3/createRoom`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${accessToken}`,
      "content-type": "application/json"
    },
    body: JSON.stringify(body)
  });
  const text = await response.text();
  let json = null;
  if (text.trim()) {
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
  }
  if (!response.ok) {
    throw new Error(`createRoom failed with HTTP ${response.status}`);
  }
  return json ?? {};
}

export async function inviteUser(homeserver, accessToken, roomId, userId) {
  const response = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/invite`,
    {
      method: "POST",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ user_id: userId })
    }
  );
  if (!response.ok) {
    throw new Error(`inviteUser failed with HTTP ${response.status}`);
  }
}

export async function joinRoom(homeserver, accessToken, roomIdOrAlias) {
  const response = await fetch(
    `${homeserver}/_matrix/client/v3/join/${encodeURIComponent(roomIdOrAlias)}`,
    {
      method: "POST",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({})
    }
  );
  if (!response.ok) {
    throw new Error(`joinRoom failed with HTTP ${response.status}`);
  }
}

export async function sendReadMarkers(homeserver, accessToken, roomId, eventId) {
  const response = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/read_markers`,
    {
      method: "POST",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ fully_read: eventId, "m.read": eventId })
    }
  );
  if (!response.ok) {
    throw new Error(`sendReadMarkers failed with HTTP ${response.status}`);
  }
}

export async function sendRoomMessage(homeserver, accessToken, roomId, body, transactionId) {
  return sendRoomMessageContent(
    homeserver,
    accessToken,
    roomId,
    { msgtype: "m.text", body },
    transactionId
  );
}

export async function sendRoomFormattedMessage(
  homeserver,
  accessToken,
  roomId,
  body,
  formattedBody,
  transactionId
) {
  return sendRoomMessageContent(
    homeserver,
    accessToken,
    roomId,
    {
      msgtype: "m.text",
      body,
      format: "org.matrix.custom.html",
      formatted_body: formattedBody
    },
    transactionId
  );
}

export async function sendRoomNoticeMessage(homeserver, accessToken, roomId, body, transactionId) {
  return sendRoomMessageContent(
    homeserver,
    accessToken,
    roomId,
    { msgtype: "m.notice", body },
    transactionId
  );
}

export async function sendRoomEmoteMessage(homeserver, accessToken, roomId, body, transactionId) {
  return sendRoomMessageContent(
    homeserver,
    accessToken,
    roomId,
    { msgtype: "m.emote", body },
    transactionId
  );
}

async function sendRoomMessageContent(homeserver, accessToken, roomId, content, transactionId) {
  const path =
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}` +
    `/send/m.room.message/${encodeURIComponent(transactionId)}`;
  const response = await fetch(
    path,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify(content)
    }
  );
  if (!response.ok) {
    throw new Error(`sendRoomMessage failed with HTTP ${response.status}`);
  }
  return response.json();
}

export async function setDisplayName(homeserver, accessToken, userId, displayName) {
  const response = await fetch(
    `${homeserver}/_matrix/client/v3/profile/${encodeURIComponent(userId)}/displayname`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ displayname: displayName })
    }
  );
  if (!response.ok) {
    throw new Error(`setDisplayName failed with HTTP ${response.status}`);
  }
}

export function freePort() {
  return new Promise((resolvePromise, rejectPromise) => {
    const server = net.createServer();
    server.once("error", rejectPromise);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        server.close(() => rejectPromise(new Error("failed to acquire a free port")));
        return;
      }
      const { port } = address;
      server.close(() => resolvePromise(port));
    });
  });
}

export async function stopProcess(child) {
  if (!child) return;
  if (!child.koushiStopPromise) {
    child.koushiStopPromise = stopProcessOnce(child);
  }
  return child.koushiStopPromise;
}

async function stopProcessOnce(child) {
  if (child.exitCode !== null || child.signalCode !== null) {
    await cleanupDockerHomeserver(child);
    return;
  }
  const exited = new Promise((resolve) => child.once("exit", resolve));
  try {
    process.kill(-child.pid, "SIGTERM");
  } catch {
    try {
      child.kill("SIGTERM");
    } catch {
      // ignore cleanup failures
    }
  }
  const settled = await Promise.race([exited.then(() => true), sleep(5000).then(() => false)]);
  if (!settled && child.exitCode === null && child.signalCode === null) {
    if (child.koushiDockerContainerName) {
      spawnSync("docker", ["stop", "--time", "5", child.koushiDockerContainerName], {
        cwd: repoRoot,
        encoding: "utf8",
        env: minimalEnvironment(),
        stdio: "ignore"
      });
    }
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      try {
        child.kill("SIGKILL");
      } catch {
        // ignore cleanup failures
      }
    }
    await exited;
  }
  await cleanupDockerHomeserver(child);
}

function postJson(url, body) {
  return fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body)
  }).then(async (response) => {
    const text = await response.text();
    let json = null;
    if (text.trim()) {
      try {
        json = JSON.parse(text);
      } catch {
        json = null;
      }
    }
    return { status: response.status, json };
  });
}

function tomlString(value) {
  return JSON.stringify(value);
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
