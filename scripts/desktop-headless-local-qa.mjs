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
import {
  coreRequiredScenarios,
  headlessStageTimeoutMs,
  registeredScenarios,
  sdkSkippedScenarios
} from "./lib/headless-qa-lanes.mjs";
import {
  assertNoLocalPaths,
  assertNoMatrixIdentifiers,
  assertNoRawSdkErrors,
  assertRequiredTokens,
  requiredTokensForHeadlessScenario
} from "./lib/qa-token-contract.mjs";
import {
  QaRunFailure,
  formatErrorClassLine,
  formatStageTimingSummary,
  parseStageTimings,
  writeFailedQaCoordinate,
  writeTimedOutQaCoordinate,
  writeValidatedQaOutputFiles
} from "./lib/qa-output-artifacts.mjs";
import { assertSdkSubmoduleSynced } from "./lib/sdk-submodule-status.mjs";
import {
  classifyAvatarReceiptReadback,
  setFixtureAvatar,
  seedAvatarDemandFixture
} from "./lib/avatar-demand-fixture.mjs";

import { seedHistoryKeyRecoveryFixture } from "./lib/history-key-recovery-fixture.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const localSecretsRoot = join(repoRoot, ".local-secrets", "headless-local-qa");
// The scenarios `headless-core-qa` accepts and the stage coverage of each one.
// Both are read from the Core registry, so `--list`, the usage text, the fixed
// SDK-stage skip and the `--core` admission guards cannot drift away from it.
const coreRegistryPath = join(
  repoRoot,
  "crates/koushi-qa/src/bin/headless_core_qa/registry.rs"
);
const coreRegistrySource = readFileSync(coreRegistryPath, "utf8");
// `QaScenario::coverage` says which stages cover a scenario (#2245): a core-only
// name must not run the fixed SDK suite and must not be admitted without
// `--core`, so neither list is maintained by hand here.
const sdkSkipped = new Set(sdkSkippedScenarios(coreRegistrySource));
const coreRequired = new Set(coreRequiredScenarios(coreRegistrySource));
const registered = registeredScenarios(coreRegistrySource);
// The one stage line emitted below that is also a written contract: the redact/edit
// convergence lane (#570) is the closed-token scenario operators run by hand and
// quote, so `apps/desktop/src/scripts/headlessAndRealQa.test.ts` pins its emitted
// line by name. The line itself still comes from `registered`; this guard only
// fails closed if the Core registry stops registering the name, so the pin cannot
// rot into text while `--list` silently advertises one scenario fewer.
const pinnedCoreStageLine = "scenario redact_edit_convergence";
const coreStageChecks = registered.map((scenario) => `scenario ${scenario}`);
if (!coreStageChecks.includes(pinnedCoreStageLine)) {
  throw new Error(
    `${pinnedCoreStageLine} is no longer a registered Core scenario; ` +
      "apps/desktop/src/scripts/headlessAndRealQa.test.ts pins that stage line"
  );
}
const checks = [
  ...coreStageChecks,
  "verify installed Tuwunel binary",
  "verify local Synapse Docker runtime when --server=synapse",
  "start disposable local homeserver",
  "register synthetic local users",
  "run headless Matrix SDK operations",
  "stop disposable local homeserver"
];

const args = new Set(process.argv.slice(2));
const serverOption = optionValue("--server") ?? "both";
const timeoutOverride = optionValue("--timeout-ms");
const timeoutMs = headlessStageTimeoutMs("startup", timeoutOverride);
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
  const retiredScenario = scenarios.find((scenario) => scenario.startsWith("timeline_legacy_"));
  if (retiredScenario) {
    throw new Error(`legacy fallback scenarios are obsolete: ${retiredScenario}`);
  }

  // #2106: a name no lane accepts used to pass admission, skip the fixed SDK
  // suite, start no Core stage, and exit 0. Such a name has to fail here, from
  // its arguments alone, and before any homeserver is started. `encryption_debug`
  // was retired with the temporary Megolm debug controls and is one of these.
  const acceptedScenarios = new Set(["all", ...registered]);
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
  // #2245: which scenarios only the Core stage proves (and therefore require
  // `--core`) is `QaScenario::coverage` in the Core registry, not a list here.
  // Without `--core` such a name would run a suite that proves nothing about it
  // and exit green (#2079).
  const scenarioMissingCore = scenarios.find((scenario) => coreRequired.has(scenario));
  if (scenarioMissingCore !== undefined && !runCoreQa) {
    throw new Error(
      `--scenario=${scenarioMissingCore} requires --core because it validates Core state`
    );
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

    if (!sdkSkipped.has(scenario)) {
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
    if (error instanceof QaRunFailure) {
      // #2336: record the closed-set error-class line for a failed SDK stage
      // without writing unvalidated child output.
      writeFileSync(
        join(dirname(logPath), "sdk-stderr.log"),
        `${formatErrorClassLine({
          errorClass: error.reason === "timeout" ? "timeout" : undefined,
          lane: "sdk",
          stage: error.reason === "timeout" ? "timeout" : "sdk",
          validate: (output) =>
            assertQaOutputIsPrivate("headless SDK QA", output, [
              ["passwordA", passwordA],
              ["passwordB", passwordB]
            ])
        })}\n`
      );
    }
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
    "KOUSHI_QA_INACTIVE_HISTORY_ROOMS",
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

  const coreStartedAt = Date.now();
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
      timeout: headlessStageTimeoutMs("core", timeoutOverride)
    }
  );
  const coreElapsedMs = Date.now() - coreStartedAt;
  const timedOut = result.error?.code === "ETIMEDOUT";
  const failed = !timedOut && result.status !== 0;
  emitStageTimingSummary({
    serverKind,
    scenario,
    stdout: result.stdout,
    totalElapsedMs: coreElapsedMs,
    timedOut,
    failed,
    validate: (output) =>
      assertQaOutputIsPrivate("headless core QA", output, [
        ["passwordA", passwordA],
        ["passwordB", passwordB],
        ["passwordC", passwordC]
      ])
  });
  let failedCoordinate;
  try {
    writeValidatedQaOutputFiles({
      directory: dirname(logPath),
      label: `core-${qaLabel}`,
      stdout: result.stdout,
      stderr: result.stderr,
      status: result.status,
      timedOut,
      validate: (output) =>
        assertQaOutputIsPrivate("headless core QA", output, [
          ["passwordA", passwordA],
          ["passwordB", passwordB],
          ["passwordC", passwordC]
        ])
    });
  } catch (error) {
    if (error instanceof QaRunFailure && error.reason === "timeout") {
      // #1191 / #2336: the outer runner deadline killed the scenario before it
      // could report its own stage. Record the closed-set error-class line and
      // a validated, identifier-free coordinate naming the failing scenario so
      // both the console and the nightly reporter show where the run hung.
      failedCoordinate = writeTimedOutQaCoordinate({
        directory: dirname(logPath),
        label: `core-${qaLabel}`,
        scenario,
        lane: scenario === "all" ? "aggregate" : scenario,
        stdout: result.stdout,
        stderr: result.stderr,
        validate: (output) =>
          assertQaOutputIsPrivate("headless core QA", output, [
            ["passwordA", passwordA],
            ["passwordB", passwordB],
            ["passwordC", passwordC]
          ])
      });
    } else if (error instanceof QaRunFailure && error.reason === "failed") {
      // #2274 / #2336: a non-zero exit used to leave no artifact, so the lane
      // scraped no stage. Record only the allow-listed diagnostics, the
      // closed-set error-class line, and the validated coordinate — never the
      // raw child output — with the stage and progress checkpoint the run
      // reached.
      failedCoordinate =
        writeFailedQaCoordinate({
          directory: dirname(logPath),
          label: `core-${qaLabel}`,
          scenario,
          lane: scenario === "all" ? "aggregate" : scenario,
          stdout: result.stdout,
          stderr: result.stderr,
          validate: (output) =>
            assertQaOutputIsPrivate("headless core QA", output, [
              ["passwordA", passwordA],
              ["passwordB", passwordB],
              ["passwordC", passwordC]
            ])
        });
    }
    throw qaRunFailure(
      `headless core QA (${qaLabel})`,
      serverKind,
      error,
      failedCoordinate
    );
  }
  appendQaOutput(logPath, result.stdout, result.stderr);
  const requiredTokens = requiredTokensForHeadlessScenario(scenario);
  if (requiredTokens.length > 0) {
    assertRequiredTokens(result.stdout, requiredTokens, `headless core QA ${scenario}`);
  }
  return result.stdout;
}

function emitStageTimingSummary({
  serverKind,
  scenario,
  stdout,
  totalElapsedMs,
  timedOut,
  failed,
  validate
}) {
  const summary = formatStageTimingSummary({
    serverKind,
    scenario,
    timings: parseStageTimings(stdout),
    totalElapsedMs,
    timedOut,
    failed,
    validate
  });
  if (summary === undefined) return;
  console.log(summary.consoleLine);
  const stepSummaryPath = process.env.GITHUB_STEP_SUMMARY;
  if (typeof stepSummaryPath === "string" && stepSummaryPath.trim() !== "") {
    try {
      appendFileSync(stepSummaryPath, `\n${summary.markdownSummary}`);
    } catch {
      // Step summary reporting is best-effort and must not mask the QA outcome.
    }
  }
}

function qaRunFailure(label, serverKind, error, coordinate) {
  if (!(error instanceof QaRunFailure)) {
    return error;
  }
  // The coordinate is the validated, identifier-free stage line, so it is safe
  // to show even though the raw child output is not.
  const where = coordinate ? `; ${coordinate}` : "";
  if (error.reason === "timeout") {
    return new Error(
      `${label} timed out for ${serverKind}${where}; child output omitted because the failed run's output was not validated for private data`
    );
  }
  return new Error(
    `${label} failed for ${serverKind} with status ${error.status ?? "unknown"}${where}; child output omitted because the failed run's output was not validated for private data`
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
  // Every accepted name is named here, from the same registry `--list` prints.
  const scenarios = ["all", ...registered].join("|");
  console.log(
    `Usage: desktop-headless-local-qa.mjs --run [--server=tuwunel|synapse|both] [--scenario=${scenarios}[,scenario...]] [--core] [--cargo-profile=dev|ci|release] [--fixture-run=<local-run-dir>] [--e2ee-recipient-second-device] [--e2ee-pause-sync-before-multi-device-send]`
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
  console.log("  --timeout-ms  Override each stage's budget: default 90000 for startup/SDK, 240000 for Core (including cargo compilation).");
  console.log("  --fixture-run  Replay a saved local Synapse fixture by copying its data dir.");
  console.log(
    "  --e2ee-recipient-second-device  Require encrypted sends to decrypt on the recipient's second verified device."
  );
  console.log(
    "  --e2ee-pause-sync-before-multi-device-send  Pause sync before the strict multi-device E2EE send for diagnostics."
  );
}
