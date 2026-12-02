#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  createWriteStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  checkInstalledHomeserver,
  freePort,
  homeserverFixtureCapabilities,
  minimalEnvironment,
  registerUser,
  selectedServers,
  startHomeserver,
  stopProcess,
  tuwunelConfig,
  waitForHomeserver
} from "./lib/local-homeserver-qa.mjs";
import { registeredScenarios } from "./lib/headless-qa-lanes.mjs";
import {
  assertNoLocalPaths,
  assertNoMatrixIdentifiers,
  assertNoRawSdkErrors,
  assertRequiredTokens,
  requiredTokensForHeadlessScenario
} from "./lib/qa-token-contract.mjs";
import { QaRunFailure, writeValidatedQaOutputFiles } from "./lib/qa-output-artifacts.mjs";
import { assertSdkSubmoduleSynced } from "./lib/sdk-submodule-status.mjs";
import {
  classifyAvatarReceiptReadback,
  setFixtureAvatar,
  seedAvatarDemandFixture
} from "./lib/avatar-demand-fixture.mjs";

import { seedHistoryKeyRecoveryFixture } from "./lib/history-key-recovery-fixture.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const localSecretsRoot = join(repoRoot, ".local-secrets", "headless-local-qa");
// The scenarios `headless-core-qa` accepts: the single source (`--list` and the
// usage text are hand-maintained subsets of it).
const coreRegistryPath = join(
  repoRoot,
  "crates/koushi-qa/src/bin/headless_core_qa/registry.rs"
);
const checks = [
  "scenario history_key_recovery_window",
  "scenario safety",
  "scenario avatar_demand",
  "scenario login_sync",
  "scenario session_status",
  "scenario e2ee_trust",
  "scenario device_cleanup",
  "scenario gate_restore",
  "scenario gate_negative",
  "scenario gate_no_proof",
  "scenario invites_dm",
  "scenario room_space",
  "scenario directory",
  "scenario room_management",
  "scenario room_people_projection",
  "scenario timeline",
  "scenario timeline_stress",
  "scenario activity",
  "scenario composer",
  "scenario credential_health",
  "scenario native_attention",
  "scenario reply",
  "scenario link_preview",
  "scenario media",
  "scenario live_signals",
  "scenario thread",
  "scenario edit_redact_search",
  "scenario redact_edit_convergence",
  "scenario search_crawler",
  "scenario search_crawler_catchup",
  "scenario room_history_export",
  "scenario scheduled_send",
  "scenario send_queue",
  "scenario restore_cleanup",
  "scenario read_state_convergence",
  "scenario cached_read_before_first_sync",
  "scenario hidden_state_acl",
  "scenario thread_late_joiner",
  "scenario mcp_message_actions",
  "scenario account_notifications",
  "scenario user_verification",
  "verify installed Tuwunel binary",
  "verify local Synapse Docker runtime when --server=synapse",
  "start disposable local homeserver",
  "register synthetic local users",
  "run headless Matrix SDK operations",
  "stop disposable local homeserver"
];

const args = new Set(process.argv.slice(2));
const serverOption = optionValue("--server") ?? "both";
const timeoutMs = Number(optionValue("--timeout-ms") ?? "90000");
const scenarioOption = optionValue("--scenario") ?? "all";
const cargoProfileOption = optionValue("--cargo-profile") ?? "dev";
const fixtureRunOption = optionValue("--fixture-run");
const fixtureReplay = args.has("--fixture-replay") || fixtureRunOption !== undefined;
const e2eeRecipientSecondDeviceOption = args.has("--e2ee-recipient-second-device");
const e2eePauseSyncBeforeMultiDeviceSendOption = args.has(
  "--e2ee-pause-sync-before-multi-device-send"
);
// --core: run the headless-core-qa binary in addition to (or instead of) the
// headless-local-qa binary. When this flag is present, both QA paths run for
// each server so both layers are exercised.
const runCoreQa = args.has("--core");

const obsoleteCoreBackendOption = optionValue("--core-backend");
if (obsoleteCoreBackendOption !== undefined) {
  console.error("--core-backend is obsolete: the production runtime has one Sliding Sync engine");
  process.exit(1);
}
if (process.env.KOUSHI_QA_FORCE_SYNC_BACKEND !== undefined) {
  console.error("KOUSHI_QA_FORCE_SYNC_BACKEND is obsolete: backend forcing is no longer supported");
  process.exit(1);
}

if (args.has("--list")) {
  for (const check of checks) {
    console.log(check);
  }
  process.exit(0);
}

if (args.has("--check-tools")) {
  for (const serverKind of selectedServers(serverOption)) {
    checkInstalledHomeserver(serverKind);
  }
  console.log("headless local QA tools available");
  process.exit(0);
}

if (args.has("--print-tuwunel-config")) {
  console.log(
    tuwunelConfig({ serverName: "localhost:8008", port: 8008, dataDir: "/tmp/tuwunel-data" })
  );
  process.exit(0);
}

if (args.has("--run")) {
  try {
    await run();
    process.exit(0);
  } catch (error) {
    console.error(`headless local QA failed: ${error.message}`);
    process.exit(1);
  }
}

printUsage();

async function run() {
  const scenarios = selectedScenarios(scenarioOption);
  if (scenarios.includes("history_key_recovery_window") && !runCoreQa) {
    throw new Error("--scenario=history_key_recovery_window requires --core");
  }

  const retiredScenario = scenarios.find((scenario) => scenario.startsWith("timeline_legacy_"));
  if (retiredScenario) {
    throw new Error(`legacy fallback scenarios are obsolete: ${retiredScenario}`);
  }

  // #2106: a name no lane accepts used to pass admission, skip the fixed SDK
  // suite, start no Core stage, and exit 0. Such a name has to fail here, from
  // its arguments alone, and before any homeserver is started. `encryption_debug`
  // was retired with the temporary Megolm debug controls and is one of these.
  const acceptedScenarios = new Set([
    "all",
    ...registeredScenarios(readFileSync(coreRegistryPath, "utf8"))
  ]);
  const unknownScenario = scenarios.find((scenario) => !acceptedScenarios.has(scenario));
  if (unknownScenario !== undefined) {
    throw new Error(
      `--scenario=${unknownScenario} is not accepted by any headless QA lane; ` +
        "see docs/agents/qa-lanes.md for the scenarios this runner accepts"
    );
  }

  if (
    (e2eeRecipientSecondDeviceOption || e2eePauseSyncBeforeMultiDeviceSendOption) &&
    !runCoreQa
  ) {
    throw new Error("E2EE multi-device options require --core");
  }
  if (scenarios.includes("timeline_stress") && !runCoreQa) {
    throw new Error("--scenario=timeline_stress requires --core because it validates Core state");
  }
  if (scenarios.includes("redact_edit_convergence") && !runCoreQa) {
    throw new Error("--scenario=redact_edit_convergence requires --core because it validates Core state");
  }
  if (scenarios.includes("avatar_demand") && !runCoreQa) {
    throw new Error("--scenario=avatar_demand requires --core because it validates Core state");
  }
  if (scenarios.includes("read_state_convergence") && !runCoreQa) {
    throw new Error("--scenario=read_state_convergence requires --core because it validates Core state");
  }
  if (scenarios.includes("cached_read_before_first_sync") && !runCoreQa) {
    throw new Error("--scenario=cached_read_before_first_sync requires --core because it validates Core state");
  }
  if (scenarios.includes("hidden_state_acl") && !runCoreQa) {
    throw new Error("--scenario=hidden_state_acl requires --core because it validates Core state");
  }
  if (scenarios.includes("search_crawler_catchup") && !runCoreQa) {
    throw new Error("--scenario=search_crawler_catchup requires --core because it validates Core state");
  }
  if (scenarios.includes("thread_late_joiner") && !runCoreQa) {
    throw new Error("--scenario=thread_late_joiner requires --core because it validates Core state");
  }
  if (scenarios.includes("mcp_message_actions") && !runCoreQa) {
    throw new Error("--scenario=mcp_message_actions requires --core because it validates Core state");
  }
  if (scenarios.includes("account_notifications") && !runCoreQa) {
    throw new Error("--scenario=account_notifications requires --core because it validates Core state");
  }
  if (scenarios.includes("user_verification") && !runCoreQa) {
    throw new Error("--scenario=user_verification requires --core because it validates Core state");
  }
  if (scenarios.includes("notification_delivery") && !runCoreQa) {
    throw new Error("--scenario=notification_delivery requires --core because it validates Core state");
  }
  if (scenarios.includes("scroll_back_cached_history") && !runCoreQa) {
    throw new Error("--scenario=scroll_back_cached_history requires --core because it validates Core state");
  }
  if (scenarios.includes("thread_receipt_fresh_session") && !runCoreQa) {
    throw new Error("--scenario=thread_receipt_fresh_session requires --core because it validates Core state");
  }
  if (fixtureRunOption !== undefined) {
    if (scenarios.length !== 1 || scenarios[0] !== "timeline_stress") {
      throw new Error("--fixture-run is currently supported only with --scenario=timeline_stress");
    }
    if (!runCoreQa) {
      throw new Error("--fixture-run requires --core");
    }
  }
  cargoProfileArgs();
  const servers = selectedServers(serverOption);
  if (fixtureRunOption !== undefined && (servers.length !== 1 || servers[0] !== "synapse")) {
    throw new Error("--fixture-run requires --server=synapse");
  }

  // Admission above answers "is this invocation well-formed" from its arguments
  // alone, so a bad one fails before an environment check can mask it.
  assertSdkSubmoduleSynced({ repoRoot });
  mkdirSync(localSecretsRoot, { recursive: true });

  for (const serverKind of servers) {
    for (const scenario of scenarios) {
      await runForServer(serverKind, scenario);
    }
  }
}

async function runForServer(serverKind, scenario) {
  checkInstalledHomeserver(serverKind);
  const fixtureCapabilities = homeserverFixtureCapabilities(serverKind);

  const fixture = fixtureRunOption ? loadQaFixture(fixtureRunOption, serverKind) : null;
  const port = await freePort();
  const serverName = fixture?.serverName ?? `localhost:${port}`;
  const homeserver = `http://127.0.0.1:${port}`;
  const runDir = mkdtempSync(join(localSecretsRoot, `${timestamp()}-${serverKind}-${scenario}-`));
  const dataDir = join(runDir, "data");
  const logPath = join(runDir, "homeserver.log");
  if (fixture) {
    copyFixtureDataDir(fixture, dataDir);
  } else {
    mkdirSync(dataDir, { recursive: true });
  }

  const configPath = join(runDir, `${serverKind}.toml`);
  if (serverKind === "tuwunel") {
    writeFileSync(
      configPath,
      tuwunelConfig({ serverName, port, dataDir })
    );
  } else if (serverKind === "synapse") {
    writeFileSync(configPath, "Synapse local QA is configured through Docker env.\n");
  }

  const serverProcess = startHomeserver(serverKind, configPath, logPath, {
    serverName,
    port,
    dataDir,
    slidingSyncEnabled: fixtureCapabilities.simplifiedSlidingSync.enabled
  });
  try {
    await waitForHomeserver(homeserver, serverProcess, timeoutMs, logPath);

    if (
      scenario !== "timeline_stress" &&
      scenario !== "avatar_demand" &&
      scenario !== "account_notifications" &&
      scenario !== "notification_delivery" &&
      scenario !== "user_verification" &&
      scenario !== "history_key_recovery_window" &&
      scenario !== "scroll_back_cached_history"
    ) {
      const sdkUsers = await registerQaUsers(homeserver, "sdk");

      const qaResult = runHeadlessQa({
        serverKind,
        homeserver,
        serverName,
        ...sdkUsers,
        logPath
      });
      console.log(qaResult.trim());
    } else {
      console.log(`headless SDK QA skipped for core-only scenario ${scenario}`);
    }

    if (runCoreQa) {
      const coreUsers = fixture ?? (await registerQaUsers(homeserver, "core", scenario));
      if (coreUsers.avatarFixture) {
        // A declared server limitation is re-verified against the measured
        // readback before it is honored, so neither an unreadable population nor
        // a server that starts reporting it can pass silently (#1168).
        const classification = classifyAvatarReceiptReadback({
          serverKind,
          capability: fixtureCapabilities.multiReaderReceipts,
          readback: coreUsers.avatarFixture.receiptReadback,
          expected: coreUsers.avatarFixture.readerCount
        });
        if (classification.limited) {
          console.log(classification.token);
          return;
        }
      }
      if (!fixture && serverKind === "synapse") {
        writeQaFixture(runDir, {
          serverKind,
          serverName,
          ...coreUsers
        });
      }
      const coreQaResult = runCoreHeadlessQa({
        serverKind,
        homeserver,
        serverName,
        ...coreUsers,
        logPath,
        scenario,
        replayExistingStress: fixtureReplay
      });
      console.log(`core QA: ${coreQaResult.trim()}`);
    }
  } finally {
    await stopProcess(serverProcess);
  }
}

async function registerQaUsers(homeserver, label, scenario) {
  const userSuffix = `${label}_${safeTimestamp()}`;
  const userA = `qa_a_${userSuffix}`;
  const userB = `qa_b_${userSuffix}`;
  const userC = `qa_c_${userSuffix}`;
  const passwordA = `koushi-desktop-local-a-${userSuffix}`;
  const passwordB = `koushi-desktop-local-b-${userSuffix}`;
  const passwordC = `koushi-desktop-local-c-${userSuffix}`;
  const registrationA = await registerUser(homeserver, userA, passwordA);
  const registrationB = await registerUser(homeserver, userB, passwordB);
  if (scenario === "live_signals" || scenario === "all") {
    await setFixtureAvatar(homeserver, registrationB);
  }
  const registrationC = await registerUser(homeserver, userC, passwordC);
  const avatarFixture = scenario === "avatar_demand"
    ? await seedAvatarDemandFixture({ homeserver, ownerAccessToken: registrationA.access_token, runId: userSuffix })
    : undefined;
  const historyLargeRoom = scenario === "history_key_recovery_window"
    ? await seedHistoryKeyRecoveryFixture({ homeserver, owner: registrationA, regular: registrationC, runId: userSuffix })
    : undefined;
  return { userA, passwordA, userB, passwordB, userC, passwordC, avatarFixture, historyLargeRoom };
}

function runHeadlessQa({
  serverKind,
  homeserver,
  serverName,
  userA,
  passwordA,
  userB,
  passwordB,
  logPath
}) {
  const result = spawnSync(
    "cargo",
    [
      "run",
      "--quiet",
      ...cargoProfileArgs(),
      "-p",
      "koushi-sdk",
      "--features",
      "smoke",
      "--bin",
      "headless-local-qa"
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env: {
        ...minimalEnvironment(),
        KOUSHI_LOCAL_QA_SERVER_KIND: serverKind,
        KOUSHI_LOCAL_QA_HOMESERVER: homeserver,
        KOUSHI_LOCAL_QA_SERVER_NAME: serverName,
        KOUSHI_LOCAL_QA_USER_A: userA,
        KOUSHI_LOCAL_QA_PASSWORD_A: passwordA,
        KOUSHI_LOCAL_QA_USER_B: userB,
        KOUSHI_LOCAL_QA_PASSWORD_B: passwordB
      },
      maxBuffer: 10 * 1024 * 1024,
      timeout: timeoutMs
    }
  );
  try {
    writeValidatedQaOutputFiles({
      directory: dirname(logPath),
      label: "sdk",
      stdout: result.stdout,
      stderr: result.stderr,
      status: result.status,
      timedOut: result.error?.code === "ETIMEDOUT",
      validate: (output) =>
        assertQaOutputIsPrivate("headless SDK QA", output, [
          ["passwordA", passwordA],
          ["passwordB", passwordB]
        ])
    });
  } catch (error) {
    throw qaRunFailure("headless SDK QA", serverKind, error);
  }
  appendQaOutput(logPath, result.stdout, result.stderr);
  return result.stdout;
}

function runCoreHeadlessQa({
  serverKind,
  homeserver,
  serverName,
  userA,
  passwordA,
  userB,
  passwordB,
  userC,
  passwordC,
  historyLargeRoom,
  logPath,
  scenario,
  qaLabel = "core",
  avatarFixture,
  replayExistingStress = false
}) {
  const runDataDir = join(logPath, "..", `core-qa-data-${qaLabel}`);
  mkdirSync(runDataDir, { recursive: true });

  // The file credential store dir keeps QA unattended (no OS keychain prompts).
  const credStoreDir = join(logPath, "..", `core-qa-cred-${qaLabel}`);
  mkdirSync(credStoreDir, { recursive: true });

  const env = {
    ...minimalEnvironment(),
    KOUSHI_LOCAL_QA_SERVER_KIND: serverKind,
    KOUSHI_LOCAL_QA_HOMESERVER: homeserver,
    KOUSHI_LOCAL_QA_SERVER_NAME: serverName,
    KOUSHI_LOCAL_QA_USER_A: userA,
    KOUSHI_LOCAL_QA_PASSWORD_A: passwordA,
    KOUSHI_LOCAL_QA_USER_B: userB,
    KOUSHI_LOCAL_QA_PASSWORD_B: passwordB,
    KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR: credStoreDir,
    KOUSHI_QA_DATA_DIR: runDataDir,
    KOUSHI_QA_SCENARIO: scenario
  };
  if (userC) {
    env.KOUSHI_LOCAL_QA_USER_C = userC;
  }
  if (scenario === "history_key_recovery_window") {
    env.KOUSHI_LOCAL_QA_PASSWORD_C = passwordC;
    env.KOUSHI_QA_HISTORY_LARGE_ROOM = historyLargeRoom;
  }
  if (avatarFixture) {
    env.KOUSHI_QA_AVATAR_FIXTURE = JSON.stringify(avatarFixture);
  }
  for (const name of [
    "KOUSHI_QA_STRESS_SPACES",
    "KOUSHI_QA_STRESS_ROOMS_PER_SPACE",
    "KOUSHI_QA_STRESS_MESSAGES_PER_ROOM",
    "KOUSHI_QA_E2EE_RECIPIENT_SECOND_DEVICE",
    "KOUSHI_QA_E2EE_PAUSE_SYNC_BEFORE_MULTI_DEVICE_SEND",
    "KOUSHI_QA_SCROLL_BACK_MESSAGES",
    "KOUSHI_QA_SCROLL_BACK_PAGE_BUDGET_MS",
    "KOUSHI_QA_SCROLL_BACK_RUNAWAY_MS",
    "KOUSHI_CORE_ACTOR_TRACE"
  ]) {
    if (process.env[name] !== undefined) {
      env[name] = process.env[name];
    }
  }
  if (e2eeRecipientSecondDeviceOption) {
    env.KOUSHI_QA_E2EE_RECIPIENT_SECOND_DEVICE = "true";
  }
  if (e2eePauseSyncBeforeMultiDeviceSendOption) {
    env.KOUSHI_QA_E2EE_PAUSE_SYNC_BEFORE_MULTI_DEVICE_SEND = "true";
  }
  if (process.env.KOUSHI_QA_RUST_LOG !== undefined) {
    env.RUST_LOG = process.env.KOUSHI_QA_RUST_LOG;
  }
  if (process.env.KOUSHI_QA_RUST_BACKTRACE !== undefined) {
    env.RUST_BACKTRACE = process.env.KOUSHI_QA_RUST_BACKTRACE;
  }
  if (replayExistingStress) {
    env.KOUSHI_QA_STRESS_REPLAY_EXISTING = "1";
  }

  const result = spawnSync(
    "cargo",
    [
      "run",
      "--quiet",
      ...cargoProfileArgs(),
      "-p",
      "koushi-qa",
      "--features",
      "qa-bin",
      "--bin",
      "headless-core-qa"
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env,
      maxBuffer: 10 * 1024 * 1024,
      timeout: timeoutMs
    }
  );
  try {
    writeValidatedQaOutputFiles({
      directory: dirname(logPath),
      label: `core-${qaLabel}`,
      stdout: result.stdout,
      stderr: result.stderr,
      status: result.status,
      timedOut: result.error?.code === "ETIMEDOUT",
      validate: (output) =>
        assertQaOutputIsPrivate("headless core QA", output, [
          ["passwordA", passwordA],
          ["passwordB", passwordB],
          ["passwordC", passwordC]
        ])
    });
  } catch (error) {
    if (error instanceof QaRunFailure && error.reason === "timeout") {
      // #1191: the outer runner deadline killed the scenario before it could
      // report its own stage. Record a validated, identifier-free coordinate so
      // the lane can tell a stalled scenario from the outer deadline.
      appendFileSync(
        join(dirname(logPath), `core-${qaLabel}-stderr.log`),
        `Headless core QA failed: timeout ${scenario}: ${lastQaProgressToken(result.stdout)}\n`
      );
    }
    throw qaRunFailure(`headless core QA (${qaLabel})`, serverKind, error);
  }
  appendQaOutput(logPath, result.stdout, result.stderr);
  const requiredTokens = requiredTokensForHeadlessScenario(scenario);
  if (requiredTokens.length > 0) {
    assertRequiredTokens(result.stdout, requiredTokens, `headless core QA ${scenario}`);
  }
  return result.stdout;
}

function qaRunFailure(label, serverKind, error) {
  if (!(error instanceof QaRunFailure)) {
    return error;
  }
  if (error.reason === "timeout") {
    return new Error(
      `${label} timed out for ${serverKind}; child output omitted because the failed run's output was not validated for private data`
    );
  }
  return new Error(
    `${label} failed for ${serverKind} with status ${error.status ?? "unknown"}; child output omitted because the failed run's output was not validated for private data`
  );
}

function assertQaOutputIsPrivate(label, result, secrets) {
  const stdout = result.stdout || "";
  const stderr = result.stderr || "";
  const output = `${stdout}\n${stderr}`;
  for (const [secretLabel, secret] of secrets) {
    if (secret && output.includes(secret)) {
      throw new Error(`${label}: ${secretLabel} leaked into QA output`);
    }
  }
  assertNoMatrixIdentifiers(output, label);
  assertNoLocalPaths(output, label);
  assertNoRawSdkErrors(output, label);
}

/**
 * #1191: the last validated `<name>=ok` scenario token, so an outer-timeout
 * failure line carries a private-data-free progress coordinate.
 */
function lastQaProgressToken(stdout) {
  const matches = [...String(stdout ?? "").matchAll(/^([a-z0-9_]+)=ok\b/gm)];
  const last = matches.at(-1)?.[1];
  return last === undefined ? "progress=none" : `last=${last}=ok`;
}

function appendQaOutput(logPath, stdout, stderr) {
  const log = createWriteStream(logPath, { flags: "a" });
  if (stdout) {
    log.write("\n[headless-local-qa stdout]\n");
    log.write(stdout);
  }
  if (stderr) {
    log.write("\n[headless-local-qa stderr]\n");
    log.write(stderr);
  }
  log.end();
}

function writeQaFixture(runDir, fixture) {
  writeFileSync(
    join(runDir, "fixture.json"),
    `${JSON.stringify(
      {
        version: 1,
        serverKind: fixture.serverKind,
        serverName: fixture.serverName,
        userA: fixture.userA,
        passwordA: fixture.passwordA,
        userB: fixture.userB,
        passwordB: fixture.passwordB
      },
      null,
      2
    )}\n`
  );
}

function loadQaFixture(runName, serverKind) {
  if (!/^[A-Za-z0-9_.-]+$/.test(runName)) {
    throw new Error("--fixture-run must be a local headless QA run directory name");
  }
  const fixtureRunDir = join(localSecretsRoot, runName);
  const fixturePath = join(fixtureRunDir, "fixture.json");
  const dataDir = join(fixtureRunDir, "data");
  if (!existsSync(fixturePath)) {
    throw new Error("--fixture-run did not contain a fixture manifest");
  }
  if (!existsSync(dataDir) || !statSync(dataDir).isDirectory()) {
    throw new Error("--fixture-run did not contain a homeserver data directory");
  }
  const fixture = JSON.parse(readFileSync(fixturePath, "utf8"));
  if (fixture.version !== 1) {
    throw new Error("--fixture-run has an unsupported fixture manifest version");
  }
  if (fixture.serverKind !== serverKind) {
    throw new Error("--fixture-run server kind does not match the selected homeserver");
  }
  for (const key of ["serverName", "userA", "passwordA", "userB", "passwordB"]) {
    if (typeof fixture[key] !== "string" || fixture[key].length === 0) {
      throw new Error("--fixture-run manifest is missing required synthetic account data");
    }
  }
  return {
    serverKind: fixture.serverKind,
    serverName: fixture.serverName,
    userA: fixture.userA,
    passwordA: fixture.passwordA,
    userB: fixture.userB,
    passwordB: fixture.passwordB,
    dataDir
  };
}

function copyFixtureDataDir(fixture, dataDir) {
  rmSync(dataDir, { recursive: true, force: true });
  cpSync(fixture.dataDir, dataDir, {
    recursive: true,
    force: true,
    errorOnExist: false
  });
}

function selectedScenarios(value) {
  const scenarios = value
    .split(",")
    .map((scenario) => scenario.trim())
    .filter(Boolean);
  if (scenarios.length === 0) {
    throw new Error("--scenario must name at least one scenario");
  }
  return scenarios;
}

function cargoProfileArgs() {
  if (cargoProfileOption === "dev") {
    return [];
  }
  if (cargoProfileOption === "release") {
    return ["--release"];
  }
  if (cargoProfileOption === "ci") {
    return ["--profile", "ci"];
  }
  throw new Error("--cargo-profile must be dev, ci, or release");
}

function optionValue(name) {
  const prefix = `${name}=`;
  for (const arg of process.argv.slice(2)) {
    if (arg.startsWith(prefix)) {
      return arg.slice(prefix.length);
    }
  }
  return undefined;
}

function timestamp() {
  return new Date().toISOString().replace(/[:.]/g, "-");
}

function safeTimestamp() {
  return `${Date.now()}_${process.pid}`.replaceAll("-", "_");
}

function printUsage() {
  console.log(
    "Usage: desktop-headless-local-qa.mjs --run [--server=tuwunel|synapse|both] [--scenario=all|session_status|device_cleanup|timeline_reconnect|timeline_stress|directory|room_management|room_people_projection|activity|composer|credential_health|native_attention|send_queue|live_signals|link_preview|search_crawler|search_crawler_catchup|read_state_convergence|cached_read_before_first_sync|hidden_state_acl|thread_late_joiner|mcp_message_actions|account_notifications|user_verification[,scenario...]] [--core] [--cargo-profile=dev|ci|release] [--fixture-run=<local-run-dir>] [--e2ee-recipient-second-device] [--e2ee-pause-sync-before-multi-device-send]"
  );
  console.log(
    "  --scenario  A scenario name any headless QA lane does not accept is rejected before a homeserver starts;"
  );
  console.log("              the accepted names are the headless-core-qa registry (docs/agents/qa-lanes.md).");
  console.log("Starts a disposable local homeserver and runs non-GUI Matrix SDK QA.");
  console.log("  --server=both  Runs the positive Sliding Sync fixtures: Tuwunel and Synapse.");
  console.log("  --server=synapse  Runs local Synapse in Docker.");
  console.log("  --core  Also run the headless-core-qa binary (Phase 2+ core runtime QA).");
  console.log("  --cargo-profile  Cargo profile for headless QA binaries: dev, ci, or release.");
  console.log("  --fixture-run  Replay a saved local Synapse fixture by copying its data dir.");
  console.log(
    "  --e2ee-recipient-second-device  Require encrypted sends to decrypt on the recipient's second verified device."
  );
  console.log(
    "  --e2ee-pause-sync-before-multi-device-send  Pause sync before the strict multi-device E2EE send for diagnostics."
  );
}
