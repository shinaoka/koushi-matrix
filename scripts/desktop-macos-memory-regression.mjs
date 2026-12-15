#!/usr/bin/env node
// Repeatable macOS desktop memory regression and long-session harness (Refs #2503, #2506).
//
// Builds on scripts/desktop-macos-memory-sampler.mjs and scripts/lib/macos-memory-parser.mjs:
// - Covers deterministic synthetic workloads (smoke, idle, timeline_scroll, room_switch,
//   window_sidebar_resize, media, threads, search, minimize_restore, opt-in 8-24h mixed_long_session).
// - Measures after warm-up, at peak, on completion, and after 10 s, 60 s, and 5 min idle.
// - Tracks per-process footprint, RSS/resident, graphics/IOSurface, native heap, and DOM/resource
//   counts where available (never fabricating 0 for unavailable counters).
// - Annotates WebKit cache clears (#2479) and automatic/explicit process restarts.
// - Defaults to observation-only mode (`--mode=observe`); calibrated gating (`--mode=gate`)
//   requires a calibrated multi-run threshold profile (`--calibrate`).
// - Enforces disposable local/dummy servers, isolated temp-profile cleanup, and private-data-free
//   aggregate outputs. Refuses to fabricate macOS measurements on non-macOS hosts.

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  checkTools,
  collectSingleSampleOnMac,
  readRepoMetadata
} from "./desktop-macos-memory-sampler.mjs";
import { assertPrivateDataFree } from "./lib/macos-memory-parser.mjs";
import {
  DEFAULT_CALIBRATION_OPTIONS,
  REGRESSION_GENERATED_MD_MARKER,
  REGRESSION_SCHEMA_VERSION,
  REQUIRED_CHECKPOINTS,
  analyzeMemoryTrace,
  calibrateThresholdsFromRuns,
  formatCalibrationMarkdown,
  formatRegressionMarkdown,
  formatSyntheticVerificationMarkdown,
  getWorkloadDefinition,
  listWorkloads,
  runSyntheticVerificationSuite
} from "./lib/macos-memory-regression.mjs";

const ALLOWED_SERVERS = new Set(["tuwunel", "synapse", "dummy"]);
const ALLOWED_CACHE_CLEAR_STATES = new Set(["enabled", "disabled", "unknown"]);
const ALLOWED_MODES = new Set(["observe", "gate"]);
const SAFE_TOKEN_RE = /^[A-Za-z0-9._-]+$/;
const WINDOW_SIZE_RE = /^\d{2,5}x\d{2,5}$/;
const SECRET_ENV_PATTERN = /(?:TOKEN|PASSWORD|SECRET|PRIVATE|CREDENTIAL|API[_-]?KEY|DSN|_KEY$)/i;

export function parseCliArgs(argv) {
  const opts = {
    help: false,
    list: false,
    checkTools: false,
    verifySynthetic: false,
    run: false,
    analyzePath: null,
    calibratePaths: [],
    renderMdPath: null,
    workload: "smoke",
    mode: "observe",
    optInLongSession: false,
    durationHours: null,
    warmupSeconds: null,
    activeSeconds: null,
    intervalSeconds: null,
    idleCheckpointsSeconds: [10, 60, 300],
    minRuns: DEFAULT_CALIBRATION_OPTIONS.min_runs,
    thresholdsPath: null,
    allowUncalibrated: false,
    annotationsPath: null,
    binary: null,
    sandboxRoot: null,
    keepSandbox: false,
    startupWaitSeconds: 8,
    pid: null,
    webcontentPids: [],
    gpuPids: [],
    networkingPids: [],
    useFootprint: true,
    useHeap: true,
    useVmmapRegions: false,
    fixture: null,
    server: "dummy",
    webkitCacheClear: "unknown",
    windowSize: "1280x820",
    displayScale: null,
    outJson: null,
    outTraceJson: null,
    outMd: null,
    json: false
  };

  let collectingCalibrate = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (collectingCalibrate && !arg.startsWith("-")) {
      opts.calibratePaths.push(arg);
      continue;
    }
    collectingCalibrate = false;

    const [flag, eqVal] = arg.includes("=")
      ? [arg.slice(0, arg.indexOf("=")), arg.slice(arg.indexOf("=") + 1)]
      : [arg, undefined];
    const nextValue = () => {
      if (i + 1 >= argv.length) throw new Error(`Missing value for ${flag}`);
      i += 1;
      return argv[i];
    };
    const val = () => (eqVal !== undefined ? eqVal : nextValue());

    switch (flag) {
      case "--help":
      case "-h":
        opts.help = true;
        break;
      case "--list":
        opts.list = true;
        break;
      case "--check-tools":
        opts.checkTools = true;
        break;
      case "--verify-synthetic":
      case "--self-test":
        opts.verifySynthetic = true;
        break;
      case "--run":
        opts.run = true;
        break;
      case "--analyze":
        opts.analyzePath = val();
        break;
      case "--calibrate":
        if (eqVal !== undefined) {
          opts.calibratePaths.push(eqVal);
        }
        collectingCalibrate = true;
        break;
      case "--render-md":
        opts.renderMdPath = val();
        break;
      case "--workload": {
        const w = val().trim();
        getWorkloadDefinition(w);
        opts.workload = w;
        break;
      }
      case "--mode": {
        const m = val().trim().toLowerCase();
        if (!ALLOWED_MODES.has(m)) {
          throw new Error(`--mode must be one of ${[...ALLOWED_MODES].join(", ")}`);
        }
        opts.mode = m;
        break;
      }
      case "--opt-in-long-session":
        opts.optInLongSession = true;
        break;
      case "--duration-hours":
        opts.durationHours = parsePositiveNumber(val(), "--duration-hours");
        break;
      case "--warmup-seconds":
        opts.warmupSeconds = parseNonNegativeInt(val(), "--warmup-seconds");
        break;
      case "--active-seconds":
        opts.activeSeconds = parseNonNegativeInt(val(), "--active-seconds");
        break;
      case "--interval-seconds":
        opts.intervalSeconds = parsePositiveInt(val(), "--interval-seconds");
        break;
      case "--idle-checkpoints":
        opts.idleCheckpointsSeconds = parseNonNegativeIntCsv(val(), "--idle-checkpoints");
        break;
      case "--min-runs":
        opts.minRuns = parsePositiveInt(val(), "--min-runs");
        break;
      case "--thresholds":
        opts.thresholdsPath = val();
        break;
      case "--allow-uncalibrated":
        opts.allowUncalibrated = true;
        break;
      case "--annotations-json":
        opts.annotationsPath = val();
        break;
      case "--binary":
        opts.binary = val();
        break;
      case "--sandbox-root":
        opts.sandboxRoot = val();
        break;
      case "--keep-sandbox":
        opts.keepSandbox = true;
        break;
      case "--startup-wait-seconds":
        opts.startupWaitSeconds = parseNonNegativeInt(val(), "--startup-wait-seconds");
        break;
      case "--pid":
        opts.pid = parsePositiveInt(val(), "--pid");
        break;
      case "--webcontent-pid":
        opts.webcontentPids = parsePidCsv(val(), "--webcontent-pid");
        break;
      case "--gpu-pid":
        opts.gpuPids = parsePidCsv(val(), "--gpu-pid");
        break;
      case "--networking-pid":
        opts.networkingPids = parsePidCsv(val(), "--networking-pid");
        break;
      case "--no-footprint":
        opts.useFootprint = false;
        break;
      case "--no-heap":
        opts.useHeap = false;
        break;
      case "--vmmap-regions":
        opts.useVmmapRegions = true;
        break;
      case "--fixture": {
        const fixture = val().trim();
        if (!SAFE_TOKEN_RE.test(fixture)) {
          throw new Error(`--fixture must match ${SAFE_TOKEN_RE}`);
        }
        opts.fixture = fixture;
        break;
      }
      case "--server": {
        const server = val().trim().toLowerCase();
        if (!ALLOWED_SERVERS.has(server)) {
          throw new Error(
            `--server must be one of ${[...ALLOWED_SERVERS].join(", ")} (disposable local/dummy servers only)`
          );
        }
        opts.server = server;
        break;
      }
      case "--webkit-cache-clear": {
        const state = val().trim().toLowerCase();
        if (!ALLOWED_CACHE_CLEAR_STATES.has(state)) {
          throw new Error(
            `--webkit-cache-clear must be one of ${[...ALLOWED_CACHE_CLEAR_STATES].join(", ")}`
          );
        }
        opts.webkitCacheClear = state;
        break;
      }
      case "--window-size": {
        const size = val().trim();
        if (!WINDOW_SIZE_RE.test(size)) {
          throw new Error("--window-size must look like WxH (for example 1280x820)");
        }
        opts.windowSize = size;
        break;
      }
      case "--display-scale": {
        const raw = Number(val());
        if (!Number.isFinite(raw) || raw <= 0 || raw > 8) {
          throw new Error("--display-scale must be a positive number (for example 1 or 2)");
        }
        opts.displayScale = raw;
        break;
      }
      case "--out-json":
        opts.outJson = val();
        break;
      case "--out-trace-json":
        opts.outTraceJson = val();
        break;
      case "--out-md":
        opts.outMd = val();
        break;
      case "--json":
        opts.json = true;
        break;
      default:
        throw new Error(`Unknown option: ${flag}`);
    }
  }

  return opts;
}

function parsePositiveInt(raw, flag) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n <= 0) {
    throw new Error(`${flag} must be a positive integer`);
  }
  return n;
}

function parseNonNegativeInt(raw, flag) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 0) {
    throw new Error(`${flag} must be a non-negative integer`);
  }
  return n;
}

function parsePositiveNumber(raw, flag) {
  const n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) {
    throw new Error(`${flag} must be a positive number`);
  }
  return n;
}

function parsePidCsv(raw, flag) {
  return String(raw)
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => parsePositiveInt(part, flag));
}

function parseNonNegativeIntCsv(raw, flag) {
  const values = String(raw)
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => parseNonNegativeInt(part, flag));
  if (values.length === 0) {
    throw new Error(`${flag} must list at least one checkpoint offset in seconds`);
  }
  return [...new Set(values)].sort((a, b) => a - b);
}

export function validateRunOptions(opts) {
  const def = getWorkloadDefinition(opts.workload);
  if (def.opt_in && !opts.optInLongSession) {
    throw new Error(
      `Workload "${def.id}" is opt-in (8-24h soak); pass --opt-in-long-session explicitly.`
    );
  }
  if (def.id === "mixed_long_session") {
    const hours = opts.durationHours ?? def.default_duration_hours;
    if (hours < def.min_duration_hours || hours > def.max_duration_hours) {
      throw new Error(
        `--duration-hours for mixed_long_session must be between ${def.min_duration_hours} and ${def.max_duration_hours} hours (got ${hours}).`
      );
    }
  }
  if (opts.mode === "gate" && !opts.thresholdsPath) {
    throw new Error("--mode=gate requires --thresholds=<calibrated.json>");
  }
  return def;
}

/**
 * Strip KOUSHI_* switches and secret-like environment variables before launching
 * an isolated disposable desktop binary on macOS.
 */
export function buildIsolatedLaunchEnvironment(baseEnv, profileDir) {
  const env = {};
  for (const [key, value] of Object.entries(baseEnv ?? {})) {
    if (
      !key.startsWith("KOUSHI_") &&
      !key.startsWith("VITE_KOUSHI_") &&
      !SECRET_ENV_PATTERN.test(key)
    ) {
      env[key] = value;
    }
  }
  return {
    ...env,
    KOUSHI_DATA_DIR: profileDir,
    KOUSHI_RESTORE_SESSION: "0",
    KOUSHI_SKIP_SAVED_SESSIONS: "1",
    KOUSHI_SKIP_KEYCHAIN_PERSISTENCE: "1",
    KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR: join(profileDir, "qa-credential-store")
  };
}

function checkpointNameForIdleOffset(offsetSeconds) {
  if (offsetSeconds === 10) return "idle_10s";
  if (offsetSeconds === 60) return "idle_60s";
  if (offsetSeconds === 300) return "idle_5m";
  return `idle_${offsetSeconds}s`;
}

/**
 * Build deterministic checkpoint + periodic tick schedule and execute sampling.
 */
export async function runCheckpointSamplingLoop({
  schedule,
  collectTick,
  sleepFn = sleep,
  nowFn = () => Date.now(),
  abortSignal = null,
  isInterrupted = () => false,
  onStopLog = null
}) {
  const warmupS = schedule.warmupSeconds ?? 15;
  const activeS = schedule.activeSeconds ?? 30;
  const intervalS = schedule.intervalSeconds ?? 10;
  const idleOffsets = [...(schedule.idleCheckpointsSeconds ?? [10, 60, 300])].sort((a, b) => a - b);
  const workloadEndS = warmupS + activeS;
  const maxIdleS = idleOffsets.length > 0 ? idleOffsets[idleOffsets.length - 1] : 0;

  // Build ordered timeline of events, preferring explicit checkpoints over periodic ticks.
  const eventsByTime = new Map();
  const addEvent = (t, phase, checkpoint = null, priority = 0) => {
    const existing = eventsByTime.get(t);
    if (!existing || priority > existing.priority) {
      eventsByTime.set(t, { targetS: t, phase, checkpoint, priority });
    }
  };

  for (let t = 0; t < warmupS; t += intervalS) {
    addEvent(t, "warmup", null, 0);
  }
  addEvent(warmupS, activeS > 0 ? "active" : "idle", "after_warmup", 2);

  for (let t = warmupS + intervalS; t < workloadEndS; t += intervalS) {
    addEvent(t, "active", null, 0);
  }
  if (activeS > 0) {
    addEvent(workloadEndS, "active", "on_completion", 2);
  }

  for (const offset of idleOffsets) {
    addEvent(workloadEndS + offset, "idle", checkpointNameForIdleOffset(offset), 2);
  }
  for (let t = workloadEndS + intervalS; t < workloadEndS + maxIdleS; t += intervalS) {
    // Avoid double-sampling within 2 s of a named checkpoint.
    let nearCheckpoint = false;
    for (const offset of idleOffsets) {
      if (Math.abs(t - (workloadEndS + offset)) <= 2) {
        nearCheckpoint = true;
        break;
      }
    }
    if (!nearCheckpoint) {
      addEvent(t, "idle", null, 0);
    }
  }

  const events = [...eventsByTime.values()].sort((a, b) => a.targetS - b.targetS);
  const startedMs = nowFn();
  const samples = [];
  let stopReason = null;
  let stopWarnings = [];

  for (const ev of events) {
    if (isInterrupted()) {
      stopReason = "interrupted_by_signal";
      break;
    }
    const targetMs = startedMs + ev.targetS * 1000;
    const waitMs = Math.max(0, targetMs - nowFn());
    if (waitMs > 0) {
      await sleepFn(waitMs, abortSignal);
    }
    if (isInterrupted()) {
      stopReason = "interrupted_by_signal";
      break;
    }

    const elapsedS = Math.round((nowFn() - startedMs) / 1000);
    const tick = collectTick(elapsedS, ev.phase, ev.checkpoint);
    if (!tick.ok) {
      if (tick.sample) {
        samples.push({ ...tick.sample, checkpoint: ev.checkpoint ?? tick.sample.checkpoint ?? null });
      }
      stopReason = tick.reason ?? "sampling_failed";
      stopWarnings = tick.warnings ?? [];
      onStopLog?.(elapsedS, tick);
      break;
    }
    const sample = {
      ...tick.sample,
      checkpoint: ev.checkpoint ?? tick.sample.checkpoint ?? null
    };
    samples.push(sample);
  }

  return { samples, stopReason, stopWarnings };
}

function sleep(ms, abortSignal) {
  return new Promise((resolvePromise) => {
    if (abortSignal?.aborted) {
      resolvePromise();
      return;
    }
    const timer = setTimeout(() => {
      abortSignal?.removeEventListener("abort", onAbort);
      resolvePromise();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      resolvePromise();
    };
    abortSignal?.addEventListener("abort", onAbort, { once: true });
  });
}

function writeArtifactSafely(filePath, content) {
  const abs = resolve(filePath);
  mkdirSync(dirname(abs), { recursive: true });
  writeFileSync(abs, content, "utf8");
}

export function assertSafeRegressionMarkdownTarget(filePath) {
  const abs = resolve(filePath);
  if (!existsSync(abs)) return;
  const existing = readFileSync(abs, "utf8");
  if (!existing.includes(REGRESSION_GENERATED_MD_MARKER)) {
    throw new Error(
      `Refusing to overwrite non-generated Markdown file (${filePath}). Write to a separate generated capture file.`
    );
  }
}

function writeGeneratedMarkdown(filePath, content) {
  assertSafeRegressionMarkdownTarget(filePath);
  writeArtifactSafely(filePath, content);
}

function printUsage() {
  console.log(`Usage: node scripts/desktop-macos-memory-regression.mjs [mode] [options]

Repeatable macOS desktop memory regression & long-session test harness (Refs #2503, #2506).
Observation-only by default (--mode=observe); gating (--mode=gate) requires calibration
across repeated runs (--calibrate).

Modes:
  --list                           List deterministic workloads, checkpoints, and QA tokens
  --check-tools                    Check OS and macOS sampling tools (exits 2 off macOS)
  --verify-synthetic               Run built-in synthetic trace verification suite (cross-platform)
  --analyze <trace.json>           Analyze a recorded trace JSON in observe or gate mode
  --calibrate <run1.json> ...      Calibrate threshold ceilings across repeated completed runs
  --render-md <report.json>        Re-render generated Markdown from a saved report JSON
  --run                            Run live macOS WKWebView memory measurement lane
  --help                           Show this help text

Run & analysis options:
  --workload=<id>                  Workload id (default: smoke; see --list)
  --opt-in-long-session            Required explicit opt-in for mixed_long_session (8-24h)
  --duration-hours=<8..24>         Duration for mixed_long_session (default: 8)
  --mode=<observe|gate>            Evaluation mode (default: observe)
  --thresholds=<calibrated.json>   Calibrated threshold profile JSON (required for --mode=gate)
  --allow-uncalibrated             Allow synthetic testing with uncalibrated threshold JSON
  --min-runs=<N>                   Minimum repeated runs for --calibrate (default: 3)
  --annotations-json=<path>        Optional external cache-clear / restart annotations JSON

Live macOS targeting & schedule:
  --binary=<path>                  Launch isolated disposable Koushi macOS binary (cleaned up on exit)
  --sandbox-root=<dir>             Directory for disposable profile (default: temp dir, removed on exit)
  --keep-sandbox                   Retain disposable sandbox dir for inspection
  --startup-wait-seconds=<sec>     Wait after binary launch before warm-up starts (default: 8)
  --pid=<pid>                      Attach to running native koushi-desktop / Koushi PID
  --webcontent-pid=<csv>           Override com.apple.WebKit.WebContent PID(s)
  --gpu-pid=<csv>                  Override com.apple.WebKit.GPU PID(s)
  --networking-pid=<csv>           Override com.apple.WebKit.Networking PID(s)
  --warmup-seconds=<sec>           Override workload warm-up duration
  --active-seconds=<sec>           Override workload active duration
  --interval-seconds=<sec>         Override sampling cadence
  --idle-checkpoints=<csv>         Idle checkpoint offsets in seconds (default: 10,60,300)
  --no-footprint                   Skip multi-PID footprint -j pass
  --no-heap                        Skip heap -s live-heap pass on native process
  --vmmap-regions                  Parse full vmmap <pid> for IOSurface SM=SHM vs SM=PRV

Metadata & output (synthetic / disposable local server only):
  --fixture=<token>                Synthetic fixture label
  --server=<tuwunel|synapse|dummy> Disposable local server kind (default: dummy)
  --webkit-cache-clear=<enabled|disabled|unknown>  #2479 15m clear state (default: unknown)
  --window-size=<WxH>              Fixed logical window dimensions (default: 1280x820)
  --display-scale=<N>              Display backing scale factor (e.g. 1 or 2)
  --out-json=<path>                Write aggregate JSON report
  --out-trace-json=<path>          Write raw aggregate trace JSON (private-data-free)
  --out-md=<path>                  Write generated Markdown report
  --json                           Emit JSON to stdout`);
}

function printList() {
  console.log("Workloads:");
  for (const w of listWorkloads()) {
    const flags = [w.kind, w.opt_in ? "opt-in" : "standard", w.requires_interactive_macos_session ? "interactive-macos" : "unattended-ok"].join(", ");
    console.log(`  ${w.id} (${flags}) — ${w.description}`);
  }
  console.log("\nRequired checkpoints:");
  for (const c of REQUIRED_CHECKPOINTS) {
    console.log(`  ${c}`);
  }
  console.log("\nClosed QA tokens:");
  console.log("  macos_memory_workload=<id>");
  console.log("  macos_memory_mode=<observe|gate|calibrate|synthetic_verify>");
  console.log("  macos_memory_checkpoints=<ok|incomplete>");
  console.log("  macos_memory_trend=<plateau|sustained_growth|missing_data>");
  console.log("  macos_memory_annotations=cache_clears:<n>,process_restarts:<n>");
  console.log("  macos_memory_privacy=ok");
  console.log("  macos_memory_cleanup=<ok|fail>");
  console.log("  macos_memory_regression=<ok|fail|observe_only>");
}

function terminateChildGroup(child) {
  if (!child || child.exitCode !== null || child.killed) return;
  try {
    if (child.pid) {
      process.kill(-child.pid, "SIGTERM");
    } else {
      child.kill("SIGTERM");
    }
  } catch {
    try {
      child.kill("SIGTERM");
    } catch {
      // ignore already exited
    }
  }
}

async function waitForExitOrKill(child, timeoutMs = 5_000) {
  if (!child || child.exitCode !== null) return;
  await new Promise((resolvePromise) => {
    const timer = setTimeout(() => {
      try {
        if (child.pid) process.kill(-child.pid, "SIGKILL");
      } catch {
        try {
          child.kill("SIGKILL");
        } catch {
          // ignore
        }
      }
      resolvePromise();
    }, timeoutMs);
    child.once("exit", () => {
      clearTimeout(timer);
      resolvePromise();
    });
  });
}

function loadJsonFile(filePath) {
  return JSON.parse(readFileSync(resolve(filePath), "utf8"));
}

async function runLiveMacosLane(opts) {
  const def = validateRunOptions(opts);
  const toolStatus = checkTools();
  if (process.platform !== "darwin") {
    const message =
      `macOS memory regression live lane cannot run on ${process.platform}/${process.arch}: ` +
      "WKWebView XPC helpers, vmmap, heap, footprint, and launchctl procinfo require a real macOS host. " +
      "Use --verify-synthetic or --analyze on non-macOS hosts. No measurements were collected or fabricated.";
    if (opts.json) {
      console.log(
        JSON.stringify(
          {
            schema_version: REGRESSION_SCHEMA_VERSION,
            status: "not_macos_no_measurements",
            platform: process.platform,
            arch: process.arch,
            note: message
          },
          null,
          2
        )
      );
    } else {
      console.error(message);
    }
    process.exit(2);
  }
  if (!toolStatus.ok) {
    console.error(`desktop-macos-memory-regression: ${toolStatus.note}`);
    process.exit(2);
  }
  if (opts.outMd) {
    assertSafeRegressionMarkdownTarget(opts.outMd);
  }

  const thresholdProfile = opts.thresholdsPath ? loadJsonFile(opts.thresholdsPath) : null;
  const externalAnnotations = opts.annotationsPath ? loadJsonFile(opts.annotationsPath) : [];
  const repoMeta = readRepoMetadata();

  const warmupSeconds = opts.warmupSeconds ?? def.default_warmup_seconds;
  const activeSeconds =
    opts.activeSeconds ??
    (def.id === "mixed_long_session"
      ? Math.round((opts.durationHours ?? def.default_duration_hours) * 3600)
      : def.default_active_seconds);
  const intervalSeconds = opts.intervalSeconds ?? def.default_interval_seconds;

  let launchedChild = null;
  let tempSandboxDir = null;
  let cleanupOk = true;
  const abortController = new AbortController();
  let interrupted = false;
  const onSignal = () => {
    interrupted = true;
    abortController.abort();
  };
  process.on("SIGINT", onSignal);
  process.on("SIGTERM", onSignal);

  let effectivePid = opts.pid;
  let loopResult;

  try {
    if (opts.binary) {
      if (typeof process.getuid === "function" && process.getuid() === 0) {
        throw new Error(
          "Refusing to launch a GUI macOS app (--binary) as root under sudo. Launch Koushi as the desktop user and pass --pid=<pid> to the sudo sampler."
        );
      }
      const binaryPath = resolve(opts.binary);
      if (!existsSync(binaryPath)) {
        throw new Error(`--binary does not exist: ${binaryPath}`);
      }
      tempSandboxDir = opts.sandboxRoot
        ? resolve(opts.sandboxRoot)
        : mkdtempSync(join(tmpdir(), "koushi-mem-regression-"));
      mkdirSync(tempSandboxDir, { recursive: true });
      const env = buildIsolatedLaunchEnvironment(process.env, tempSandboxDir);
      launchedChild = spawn(binaryPath, [], {
        env,
        detached: true,
        stdio: ["ignore", "ignore", "ignore"]
      });
      effectivePid = launchedChild.pid;
      if (opts.startupWaitSeconds > 0) {
        await sleep(opts.startupWaitSeconds * 1000, abortController.signal);
      }
    }

    const samplerOpts = {
      pid: effectivePid,
      webcontentPids: opts.webcontentPids,
      gpuPids: opts.gpuPids,
      networkingPids: opts.networkingPids,
      oneShot: false,
      useFootprint: opts.useFootprint,
      useHeap: opts.useHeap,
      useVmmapRegions: opts.useVmmapRegions
    };

    loopResult = await runCheckpointSamplingLoop({
      schedule: {
        warmupSeconds,
        activeSeconds,
        idleCheckpointsSeconds: opts.idleCheckpointsSeconds,
        intervalSeconds
      },
      collectTick: (elapsedS, phase) => collectSingleSampleOnMac(samplerOpts, elapsedS, phase),
      sleepFn: sleep,
      nowFn: () => Date.now(),
      abortSignal: abortController.signal,
      isInterrupted: () => interrupted,
      onStopLog: (elapsedS, tick) => {
        console.error(
          `desktop-macos-memory-regression: sampling stopped at t=${elapsedS}s (${tick.reason}): ${(tick.warnings ?? []).join(" ")}`
        );
      }
    });
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
    if (launchedChild) {
      try {
        terminateChildGroup(launchedChild);
        await waitForExitOrKill(launchedChild);
      } catch {
        cleanupOk = false;
      }
    }
    if (tempSandboxDir && !opts.keepSandbox && !opts.sandboxRoot) {
      try {
        rmSync(tempSandboxDir, { recursive: true, force: true });
      } catch {
        cleanupOk = false;
      }
    }
  }

  const maxIdleOffset =
    opts.idleCheckpointsSeconds.length > 0
      ? opts.idleCheckpointsSeconds[opts.idleCheckpointsSeconds.length - 1]
      : 0;
  const trace = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    metadata: {
      status: loopResult.stopReason ? "stopped_partial" : "completed",
      ...(loopResult.stopReason ? { stop_reason: loopResult.stopReason } : {}),
      captured_utc: new Date().toISOString(),
      git_sha: repoMeta.gitSha,
      app_version: repoMeta.appVersion,
      os: process.platform,
      arch: process.arch,
      os_version: repoMeta.osVersion,
      workload: opts.workload,
      fixture: opts.fixture ?? `synthetic-${opts.workload}`,
      server: opts.server,
      webkit_memory_cache_clear_15m: opts.webkitCacheClear,
      window_size: opts.windowSize,
      display_scale: opts.displayScale
    },
    protocol: {
      warmup_seconds: warmupSeconds,
      active_seconds: activeSeconds,
      idle_seconds: maxIdleOffset,
      interval_seconds: intervalSeconds,
      workload_end_seconds: warmupSeconds + activeSeconds
    },
    annotations: Array.isArray(externalAnnotations) ? externalAnnotations : [],
    samples: loopResult.samples
  };

  assertPrivateDataFree(trace);
  if (opts.outTraceJson) {
    writeArtifactSafely(opts.outTraceJson, `${JSON.stringify(trace, null, 2)}\n`);
  }

  const analysis = analyzeMemoryTrace(trace, {
    mode: opts.mode,
    thresholds: thresholdProfile,
    allowUncalibrated: opts.allowUncalibrated,
    cleanupOk
  });
  const md = formatRegressionMarkdown(analysis);

  const isCleanPass = !loopResult.stopReason && analysis.evaluation.exit_code === 0 && cleanupOk;
  if (opts.outJson) {
    writeArtifactSafely(opts.outJson, `${JSON.stringify(analysis, null, 2)}\n`);
  }
  if (opts.outMd) {
    const targetMd = isCleanPass ? opts.outMd : `${opts.outMd}.partial`;
    writeGeneratedMarkdown(targetMd, md);
  }
  if (opts.json) {
    console.log(JSON.stringify(analysis, null, 2));
  } else {
    console.log(analysis.tokens);
  }

  if (!isCleanPass) {
    process.exit(1);
  }
}

async function main() {
  let opts;
  try {
    opts = parseCliArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`desktop-macos-memory-regression: ${err.message}`);
    process.exit(1);
  }

  if (opts.help) {
    printUsage();
    process.exit(0);
  }

  if (opts.list) {
    printList();
    process.exit(0);
  }

  if (opts.checkTools) {
    const status = checkTools();
    if (opts.json) {
      console.log(JSON.stringify(status, null, 2));
    } else {
      console.log(status.note);
    }
    process.exit(status.ok ? 0 : 2);
  }

  if (opts.verifySynthetic) {
    try {
      if (opts.outMd) assertSafeRegressionMarkdownTarget(opts.outMd);
      const suite = runSyntheticVerificationSuite();
      const md = formatSyntheticVerificationMarkdown(suite);
      if (opts.outJson) writeArtifactSafely(opts.outJson, `${JSON.stringify(suite, null, 2)}\n`);
      if (opts.outMd) writeGeneratedMarkdown(opts.outMd, md);
      if (opts.json) {
        console.log(JSON.stringify(suite, null, 2));
      } else {
        console.log(suite.tokens);
      }
      process.exit(suite.ok ? 0 : 1);
    } catch (err) {
      console.error(`desktop-macos-memory-regression: ${err.message}`);
      process.exit(1);
    }
  }

  if (opts.calibratePaths.length > 0) {
    try {
      if (opts.outMd) assertSafeRegressionMarkdownTarget(opts.outMd);
      const runs = opts.calibratePaths.map((p) => loadJsonFile(p));
      const profile = calibrateThresholdsFromRuns(runs, { min_runs: opts.minRuns });
      const md = formatCalibrationMarkdown(profile);
      if (opts.outJson) writeArtifactSafely(opts.outJson, `${JSON.stringify(profile, null, 2)}\n`);
      if (opts.outMd) writeGeneratedMarkdown(opts.outMd, md);
      if (opts.json) {
        console.log(JSON.stringify(profile, null, 2));
      } else {
        console.log(
          [
            "macos_memory_mode=calibrate",
            `macos_memory_calibration_runs=${profile.run_count}`,
            `macos_memory_calibration_ready=${profile.ready_for_gating ? "ok" : "noisy"}`,
            "macos_memory_privacy=ok"
          ].join("\n")
        );
      }
      process.exit(0);
    } catch (err) {
      console.error(`desktop-macos-memory-regression: ${err.message}`);
      process.exit(1);
    }
  }

  if (opts.analyzePath) {
    try {
      if (opts.outMd) assertSafeRegressionMarkdownTarget(opts.outMd);
      const trace = loadJsonFile(opts.analyzePath);
      if (opts.annotationsPath) {
        const extra = loadJsonFile(opts.annotationsPath);
        trace.annotations = [
          ...(Array.isArray(trace.annotations) ? trace.annotations : []),
          ...(Array.isArray(extra) ? extra : [])
        ];
      }
      const thresholdProfile = opts.thresholdsPath ? loadJsonFile(opts.thresholdsPath) : null;
      const analysis = analyzeMemoryTrace(trace, {
        mode: opts.mode,
        thresholds: thresholdProfile,
        allowUncalibrated: opts.allowUncalibrated
      });
      const md = formatRegressionMarkdown(analysis);
      if (opts.outJson) writeArtifactSafely(opts.outJson, `${JSON.stringify(analysis, null, 2)}\n`);
      if (opts.outMd) writeGeneratedMarkdown(opts.outMd, md);
      if (opts.json) {
        console.log(JSON.stringify(analysis, null, 2));
      } else {
        console.log(analysis.tokens);
      }
      process.exit(analysis.evaluation.exit_code);
    } catch (err) {
      console.error(`desktop-macos-memory-regression: ${err.message}`);
      process.exit(1);
    }
  }

  if (opts.renderMdPath) {
    try {
      if (opts.outMd) assertSafeRegressionMarkdownTarget(opts.outMd);
      const data = loadJsonFile(opts.renderMdPath);
      let md;
      if (data.mode === "synthetic_verify" && Array.isArray(data.cases)) {
        md = formatSyntheticVerificationMarkdown(data);
      } else if (data.calibrated === true && data.thresholds) {
        md = formatCalibrationMarkdown(data);
      } else {
        md = formatRegressionMarkdown(data);
      }
      if (opts.outMd) writeGeneratedMarkdown(opts.outMd, md);
      process.stdout.write(md);
      process.exit(0);
    } catch (err) {
      console.error(`desktop-macos-memory-regression: ${err.message}`);
      process.exit(1);
    }
  }

  if (opts.run) {
    try {
      await runLiveMacosLane(opts);
      process.exit(0);
    } catch (err) {
      console.error(`desktop-macos-memory-regression: ${err.message}`);
      process.exit(1);
    }
  }

  printUsage();
  process.exit(0);
}

const invokedDirectly =
  process.argv[1] !== undefined &&
  resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));

if (invokedDirectly) {
  await main();
}
