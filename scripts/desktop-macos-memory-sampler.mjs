#!/usr/bin/env node
// Repeatable per-process macOS desktop memory sampler for Koushi (Refs #2503).
//
// Observation-only harness:
// - Samples native host (`koushi-desktop` / `Koushi`) and attributed WebKit
//   XPC helper processes (`WebContent`, `GPU`, `Networking`) over a fixed
//   warm-up + idle protocol.
// - Splits WebContent graphics charge from non-graphics memory and charges
//   shared IOSurface mappings once only in `overall`.
// - Never enforces pass/fail thresholds (#2506 owns calibrated gating).
// - Enforces synthetic/disposable-local-server metadata and private-data-free
//   aggregate outputs before writing any artifact.
// - On non-macOS hosts, refuses to fabricate measurements and reports clearly
//   which macOS-only counters require a real Mac.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  DEFAULT_PROTOCOL,
  GENERATED_MD_MARKER,
  SAMPLER_SCHEMA_VERSION,
  aggregateSampleProcesses,
  assertPrivateDataFree,
  attributeAppProcesses,
  classifyProcessRole,
  computeRunSummary,
  evaluateRunOutcome,
  formatBaselineMarkdown,
  isSampleComplete,
  mergeProcessProbeMetrics,
  parseFootprintJson,
  parseHeapSummary,
  parseLaunchctlProcinfo,
  parsePsTable,
  parseVmmapIoSurfaceSharing,
  parseVmmapSummary
} from "./lib/macos-memory-parser.mjs";

const ALLOWED_SERVERS = new Set(["tuwunel", "synapse", "dummy"]);
const ALLOWED_CACHE_CLEAR_STATES = new Set(["enabled", "disabled", "unknown"]);
const SAFE_TOKEN_RE = /^[A-Za-z0-9._-]+$/;
const GIT_SHA_RE = /^[0-9a-f]{7,40}$/i;
const WINDOW_SIZE_RE = /^\d{2,5}x\d{2,5}$/;
const SUBPROCESS_TIMEOUT_MS = 30_000;
const SUBPROCESS_MAX_BUFFER = 64 * 1024 * 1024;

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export function parseCliArgs(argv) {
  const opts = {
    help: false,
    list: false,
    checkTools: false,
    json: false,
    oneShot: false,
    pid: null,
    webcontentPids: [],
    gpuPids: [],
    networkingPids: [],
    warmupSeconds: DEFAULT_PROTOCOL.warmup_seconds,
    idleSeconds: DEFAULT_PROTOCOL.idle_seconds,
    intervalSeconds: DEFAULT_PROTOCOL.interval_seconds,
    useFootprint: true,
    useHeap: true,
    useVmmapRegions: false,
    fixture: "synthetic-idle-room",
    server: "tuwunel",
    webkitCacheClear: "unknown",
    windowSize: "1280x820",
    displayScale: null,
    outJson: null,
    outMd: null,
    renderMd: null,
    replayJson: null
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const nextValue = () => {
      if (i + 1 >= argv.length) throw new Error(`Missing value for ${arg}`);
      i += 1;
      return argv[i];
    };
    const [flag, eqVal] = arg.includes("=") ? [arg.slice(0, arg.indexOf("=")), arg.slice(arg.indexOf("=") + 1)] : [arg, undefined];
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
      case "--json":
        opts.json = true;
        break;
      case "--one-shot":
        opts.oneShot = true;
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
      case "--warmup-seconds":
        opts.warmupSeconds = parseNonNegativeInt(val(), "--warmup-seconds");
        break;
      case "--idle-seconds":
        opts.idleSeconds = parseNonNegativeInt(val(), "--idle-seconds");
        break;
      case "--interval-seconds":
        opts.intervalSeconds = parsePositiveInt(val(), "--interval-seconds");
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
          throw new Error(
            `--fixture must be a synthetic token matching ${SAFE_TOKEN_RE} (got invalid value)`
          );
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
      case "--out-md":
        opts.outMd = val();
        break;
      case "--render-md":
        opts.renderMd = val();
        break;
      case "--replay-json":
        opts.replayJson = val();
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

function parsePidCsv(raw, flag) {
  return String(raw)
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => parsePositiveInt(part, flag));
}

function printUsage() {
  console.log(`Usage: node scripts/desktop-macos-memory-sampler.mjs [options]

Repeatable macOS per-process memory sampler for Koushi (Refs #2503).
Observation-only: writes aggregate, private-data-free JSON/Markdown baselines
without enforcing thresholds.

Modes:
  --check-tools                 Check OS and macOS sampling tools (exits non-zero off macOS)
  --one-shot                    Capture one immediate sample (no warm-up/idle slope)
  --render-md <json-path>       Render prescribed Markdown from an existing aggregate JSON
  --replay-json <json-path>     Recompute summary from saved aggregate JSON samples
  --list                        List sampled process roles and metric groups
  --help                        Show this help text

Targeting & attribution:
  --pid <pid>                   Native koushi-desktop/Koushi PID (auto-detects single instance)
  --webcontent-pid <csv>        Override com.apple.WebKit.WebContent PID(s)
  --gpu-pid <csv>               Override com.apple.WebKit.GPU PID(s)
  --networking-pid <csv>        Override com.apple.WebKit.Networking PID(s)

Fixed idle protocol (defaults match docs/qa/macos-memory-baseline-protocol.md):
  --warmup-seconds <sec>        Warm-up duration excluded from slope (default: 300)
  --idle-seconds <sec>          Hands-off idle window for growth/hour (default: 1800)
  --interval-seconds <sec>      Sampling cadence in seconds (default: 60)

Tool toggles:
  --no-footprint                Skip multi-PID \`footprint -j\` pass (use vmmap only)
  --no-heap                     Skip \`heap -s\` live-heap pass on native process
  --vmmap-regions               Parse full \`vmmap <pid>\` for IOSurface SM=SHM vs SM=PRV

Metadata & output (synthetic / disposable local server only):
  --fixture <token>             Synthetic fixture label (default: synthetic-idle-room)
  --server <tuwunel|synapse|dummy>  Disposable local server kind (default: tuwunel)
  --webkit-cache-clear <enabled|disabled|unknown>  #2479 15m clear state (default: unknown)
  --window-size <WxH>           Fixed window dimensions (default: 1280x820)
  --display-scale <N>           Display backing scale factor (e.g. 1 or 2)
  --out-json <path>             Write aggregate JSON baseline artifact
  --out-md <path>               Write prescribed Markdown baseline summary
  --json                        Emit JSON on stdout`);
}

function printMetricList() {
  const items = [
    "native.footprint_bytes (Physical footprint)",
    "native.footprint_peak_bytes (Physical footprint peak)",
    "native.live_heap_bytes (heap -s live allocations)",
    "native.dirty_plus_swapped_bytes (vmmap total dirty + compressed/swapped)",
    "native.empty_large_realloc_dirty_plus_swapped_bytes (MALLOC_LARGE (empty) + MALLOC_REALLOC)",
    "webcontent.footprint_bytes (WebContent total footprint)",
    "webcontent.graphics_total_bytes (IOSurface + CoreAnimation + IOAccelerator + CG/ImageIO)",
    "webcontent.iosurface_bytes (IOSurface dirty + compressed)",
    "webcontent.non_graphics_footprint_bytes (derived: WebContent total - graphics)",
    "gpu_and_networking.footprint_bytes (GPU + Networking raw combined)",
    "gpu_and_networking.non_iosurface_footprint_bytes (GPU + Networking excl. IOSurface)",
    "overall.footprint_bytes (IOSurface charged once only)"
  ];
  for (const item of items) console.log(item);
}

export function checkTools() {
  const isMac = process.platform === "darwin";
  const toolNames = ["ps", "launchctl", "vmmap", "heap", "footprint", "sw_vers"];
  const tools = {};
  for (const name of toolNames) {
    tools[name] = isMac ? commandAvailable(name) : false;
  }
  const required = ["ps", "vmmap"];
  const missingRequired = required.filter((t) => !tools[t]);

  return {
    ok: isMac && missingRequired.length === 0,
    platform: process.platform,
    arch: process.arch,
    macos_required: !isMac,
    tools,
    missing_required: missingRequired,
    note: isMac
      ? missingRequired.length === 0
        ? "macOS sampling tools available"
        : `Missing required macOS tool(s): ${missingRequired.join(", ")}`
      : `Current host is ${process.platform}/${process.arch}; macOS (WKWebView + vmmap/heap/footprint/launchctl) is required for real measurements. No numbers collected.`
  };
}

function commandAvailable(name) {
  try {
    execFileSync("/usr/bin/which", [name], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 5_000
    });
    return true;
  } catch {
    return false;
  }
}

function safeExec(command, args) {
  try {
    const stdout = execFileSync(command, args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: SUBPROCESS_TIMEOUT_MS,
      maxBuffer: SUBPROCESS_MAX_BUFFER
    });
    return { ok: true, stdout, stderr: "" };
  } catch (err) {
    return {
      ok: false,
      stdout: "",
      stderr: typeof err?.stderr === "string" ? err.stderr : "",
      code: err?.status ?? null
    };
  }
}

export function readRepoMetadata(options = {}) {
  const rootDir = options.repoRoot ?? repoRoot;
  const env = options.env ?? process.env;
  const execGit =
    options.execGit ??
    ((args) =>
      execFileSync("git", args, {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
        timeout: 5_000
      }));

  let safeDir = rootDir;
  try {
    safeDir = realpathSync(rootDir);
  } catch {
    // keep rootDir
  }

  let gitSha = "unknown";
  let appVersion = "unknown";
  try {
    const out = execGit([
      "-c",
      `safe.directory=${safeDir}`,
      "-C",
      rootDir,
      "rev-parse",
      "--short=12",
      "HEAD"
    ]).trim();
    if (GIT_SHA_RE.test(out)) {
      gitSha = out.slice(0, 12);
    }
  } catch {
    // fall back to workflow/caller env SHA below
  }
  if (gitSha === "unknown") {
    const koushiSha = String(env?.KOUSHI_GIT_SHA ?? "").trim();
    const githubSha = String(env?.GITHUB_SHA ?? "").trim();
    const envSha = koushiSha || githubSha;
    if (GIT_SHA_RE.test(envSha)) {
      gitSha = envSha.slice(0, 12);
    }
  }
  try {
    const pkg = JSON.parse(readFileSync(join(rootDir, "apps/desktop/package.json"), "utf8"));
    if (typeof pkg?.version === "string") appVersion = pkg.version;
  } catch {
    // keep unknown
  }
  let osVersion = "unavailable";
  if (process.platform === "darwin") {
    const res = safeExec("sw_vers", ["-productVersion"]);
    if (res.ok && res.stdout.trim()) osVersion = res.stdout.trim();
  }
  return { gitSha, appVersion, osVersion };
}

export function discoverProcessesOnMac(opts, execFn = safeExec) {
  // Run `comm` as the last column (`pid=,ppid=,comm=`) and `args` separately
  // (`pid=,args=`) with `-ww` so macOS never truncates `comm` to 16 chars or
  // 80 columns, then join by PID.
  const psCommRes = execFn("ps", ["-axwwo", "pid=,ppid=,comm="]);
  const psArgsRes = execFn("ps", ["-axwwo", "pid=,args="]);
  if (!psCommRes.ok || !psArgsRes.ok) {
    return {
      ok: false,
      reason: "ps_failed",
      native_pid: opts.pid,
      processes: [],
      warnings: ["Failed to run ps to inspect running processes."]
    };
  }
  const psRows = parsePsTable(psCommRes.stdout, psArgsRes.stdout);

  // Query `launchctl procinfo <pid>` only for WebKit helper candidates so we
  // never guess another app's helpers.
  const procinfoByPid = new Map();
  let procinfoRootRequired = false;
  let procinfoFailedCount = 0;
  for (const row of psRows) {
    const role = classifyProcessRole(row);
    if (role !== "webcontent" && role !== "gpu" && role !== "networking") continue;
    const infoRes = execFn("launchctl", ["procinfo", String(row.pid)]);
    if (infoRes.ok) {
      procinfoByPid.set(row.pid, parseLaunchctlProcinfo(infoRes.stdout, "chat.koushi.desktop"));
    } else {
      procinfoFailedCount += 1;
      if (/requires root privileges/i.test(String(infoRes.stderr ?? ""))) {
        procinfoRootRequired = true;
        break;
      }
    }
  }

  const result = attributeAppProcesses({
    nativePid: opts.pid,
    psRows,
    procinfoByPid,
    overrides: {
      webcontentPids: opts.webcontentPids,
      gpuPids: opts.gpuPids,
      networkingPids: opts.networkingPids
    }
  });
  if (result.ok && procinfoRootRequired) {
    result.warnings.push(
      "launchctl procinfo requires root privileges on macOS; run under sudo or pass --webcontent-pid/--gpu-pid/--networking-pid explicitly."
    );
  } else if (result.ok && procinfoFailedCount > 0 && procinfoByPid.size === 0) {
    result.warnings.push(
      "launchctl procinfo failed for WebKit helper candidates; run under sudo or pass --webcontent-pid/--gpu-pid/--networking-pid explicitly."
    );
  }
  return result;
}

function sampleFootprintMultiPid(pids) {
  if (pids.length === 0) {
    return {
      source: "footprint_json",
      status: "unavailable",
      aggregate_footprint_bytes: null,
      processes_by_pid: new Map()
    };
  }
  const tempDir = mkdtempSync(join(tmpdir(), "koushi-footprint-"));
  const outPath = join(tempDir, "footprint.json");
  try {
    const args = ["-j", outPath, "--swapped"];
    for (const pid of pids) args.push("-p", String(pid));
    const res = safeExec("footprint", args);
    if (!res.ok) {
      return {
        source: "footprint_json",
        status: "failed",
        aggregate_footprint_bytes: null,
        processes_by_pid: new Map()
      };
    }
    const jsonText = readFileSync(outPath, "utf8");
    return parseFootprintJson(jsonText, pids);
  } catch {
    return {
      source: "footprint_json",
      status: "failed",
      aggregate_footprint_bytes: null,
      processes_by_pid: new Map()
    };
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
}

export function collectSingleSampleOnMac(opts, elapsedSeconds, phase) {
  const discovery = discoverProcessesOnMac(opts);
  if (!discovery.ok) {
    return {
      ok: false,
      reason: discovery.reason,
      warnings: discovery.warnings
    };
  }

  const pids = discovery.processes.map((p) => p.pid);
  const footprintResult = opts.useFootprint
    ? sampleFootprintMultiPid(pids)
    : {
        source: "footprint_json",
        status: "unavailable",
        aggregate_footprint_bytes: null,
        processes_by_pid: new Map()
      };

  const processSamples = [];
  for (const proc of discovery.processes) {
    const vmRes = safeExec("vmmap", ["--summary", String(proc.pid)]);
    const vm = vmRes.ok
      ? parseVmmapSummary(vmRes.stdout)
      : { ...parseVmmapSummary(""), status: "failed" };

    let iosurfaceSharing = {
      status: "unavailable",
      shared_bytes: null,
      private_bytes: null,
      unknown_sharing_bytes: null,
      shared_region_count: 0,
      private_region_count: 0
    };
    if (opts.useVmmapRegions) {
      if (vm.status === "available" && vm.iosurface_bytes === 0) {
        iosurfaceSharing = {
          status: "available",
          shared_bytes: 0,
          private_bytes: 0,
          unknown_sharing_bytes: 0,
          shared_region_count: 0,
          private_region_count: 0
        };
      } else {
        const fullRes = safeExec("vmmap", [String(proc.pid)]);
        if (fullRes.ok) {
          iosurfaceSharing = parseVmmapIoSurfaceSharing(fullRes.stdout);
        }
      }
    }

    let heap = {
      source: "heap_s",
      status: "unavailable",
      live_heap_bytes: null,
      live_allocation_count: null
    };
    if (opts.useHeap && proc.role === "native") {
      const heapRes = safeExec("heap", ["-s", String(proc.pid)]);
      heap = heapRes.ok
        ? parseHeapSummary(heapRes.stdout)
        : {
            source: "heap_s",
            status: "failed",
            live_heap_bytes: null,
            live_allocation_count: null
          };
    }

    const fp = footprintResult.processes_by_pid.get(proc.pid) ?? null;
    processSamples.push(
      mergeProcessProbeMetrics({
        proc,
        vm,
        fp,
        heap,
        iosurfaceSharing,
        footprintResultStatus: footprintResult.status
      })
    );
  }

  const aggregate = aggregateSampleProcesses(processSamples, footprintResult, {
    requireWebcontent: !opts.oneShot
  });
  const warnings = [...discovery.warnings];
  if (aggregate.incomplete_roles.length > 0) {
    warnings.push(
      `Incomplete tick (${aggregate.status_detail}): ${aggregate.incomplete_roles.join(", ")}`
    );
  }

  const sample = {
    timestamp_utc: new Date().toISOString(),
    elapsed_s: Math.round(elapsedSeconds),
    phase,
    status: aggregate.status,
    status_detail: aggregate.status_detail,
    warnings,
    aggregate
  };

  if (aggregate.status === "failed") {
    return {
      ok: false,
      reason: "all_probes_failed",
      warnings: [
        ...warnings,
        "No attributed process yielded a complete footprint measurement (check hardened runtime / vmmap permissions)."
      ],
      sample
    };
  }

  return {
    ok: true,
    sample
  };
}

export async function runSamplingLoop({
  opts,
  collectTick,
  sleepFn = sleep,
  nowFn = () => Date.now(),
  abortSignal = null,
  isInterrupted = () => false,
  onStopLog = null
}) {
  const startedMs = nowFn();
  const samples = [];
  let stopReason = null;
  let stopWarnings = [];

  if (opts.oneShot) {
    const tick = collectTick(0, "single_shot");
    if (tick.sample) samples.push(tick.sample);
    if (!tick.ok) {
      stopReason = tick.reason ?? "sampling_failed";
      stopWarnings = tick.warnings ?? [];
    }
    return { samples, stopReason, stopWarnings };
  }

  const totalSeconds = opts.warmupSeconds + opts.idleSeconds;
  const intervalMs = opts.intervalSeconds * 1000;
  let tickIndex = 0;
  let firstCompleteIdleElapsedS = null;

  while (!isInterrupted()) {
    const elapsedS = (nowFn() - startedMs) / 1000;
    const roundedElapsedS = Math.round(elapsedS);
    const phase = roundedElapsedS < opts.warmupSeconds ? "warmup" : "idle";
    const tick = collectTick(roundedElapsedS, phase);
    if (!tick.ok) {
      if (tick.sample) samples.push(tick.sample);
      stopReason = tick.reason ?? "sampling_failed";
      stopWarnings = tick.warnings ?? [];
      onStopLog?.(roundedElapsedS, tick);
      break;
    }
    samples.push(tick.sample);
    if (
      phase === "idle" &&
      firstCompleteIdleElapsedS === null &&
      isSampleComplete(tick.sample)
    ) {
      firstCompleteIdleElapsedS = tick.sample.elapsed_s;
    }

    if (roundedElapsedS >= totalSeconds) {
      if (opts.idleSeconds === 0 || firstCompleteIdleElapsedS === null) {
        break;
      }
      if (
        tick.sample.elapsed_s - firstCompleteIdleElapsedS >= opts.idleSeconds ||
        roundedElapsedS >= firstCompleteIdleElapsedS + opts.idleSeconds
      ) {
        break;
      }
    }

    tickIndex += 1;
    const nextDueMs = startedMs + tickIndex * intervalMs;
    const sleepMs = Math.max(0, nextDueMs - nowFn());
    if (sleepMs > 0) {
      await sleepFn(sleepMs, abortSignal);
    }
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

export function assertSafeMarkdownTarget(filePath) {
  const abs = resolve(filePath);
  if (!existsSync(abs)) return;
  const existing = readFileSync(abs, "utf8");
  if (!existing.includes(GENERATED_MD_MARKER)) {
    throw new Error(
      `Refusing to overwrite non-generated Markdown file (${filePath}). ` +
        "Write to a separate capture file (for example /tmp/koushi-macos-baseline-main.md or " +
        "docs/qa/macos-memory-baseline-main-capture.md) so curated sections are preserved."
    );
  }
}

export function writeMarkdownArtifactSafely(filePath, content) {
  assertSafeMarkdownTarget(filePath);
  writeArtifactSafely(filePath, content);
}

/**
 * Write a live run's Markdown output without overwriting an earlier completed
 * capture when the current run exits non-zero: completed runs write to `outMd`,
 * while partial/failed runs write to `${outMd}.partial` instead.
 */
export function writeRunMarkdownArtifact(outMd, content, exitCode) {
  const targetPath = exitCode === 0 ? outMd : `${outMd}.partial`;
  writeMarkdownArtifactSafely(targetPath, content);
  return targetPath;
}

function handleRenderOrReplay(opts) {
  if (opts.outMd) {
    assertSafeMarkdownTarget(opts.outMd);
  }
  const inputPath = opts.renderMd ?? opts.replayJson;
  const raw = readFileSync(resolve(inputPath), "utf8");
  const record = JSON.parse(raw);
  if (opts.replayJson) {
    const protocol = record.summary?.protocol ?? {
      warmup_seconds: opts.warmupSeconds,
      idle_seconds: opts.idleSeconds,
      interval_seconds: opts.intervalSeconds
    };
    record.summary = computeRunSummary(record.samples ?? [], protocol);
  }
  assertPrivateDataFree(record);
  const md = formatBaselineMarkdown(record);
  assertPrivateDataFree(md);

  if (opts.outJson) {
    writeArtifactSafely(opts.outJson, `${JSON.stringify(record, null, 2)}\n`);
  }
  if (opts.outMd) {
    writeMarkdownArtifactSafely(opts.outMd, md);
  }
  if (opts.json) {
    console.log(JSON.stringify(record, null, 2));
  } else {
    process.stdout.write(md);
  }
}

async function main() {
  let opts;
  try {
    opts = parseCliArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`desktop-macos-memory-sampler: ${err.message}`);
    process.exit(1);
  }

  if (opts.help) {
    printUsage();
    process.exit(0);
  }

  if (opts.list) {
    printMetricList();
    process.exit(0);
  }

  if (opts.renderMd || opts.replayJson) {
    try {
      handleRenderOrReplay(opts);
    } catch (err) {
      console.error(`desktop-macos-memory-sampler: ${err.message}`);
      process.exit(1);
    }
    process.exit(0);
  }

  const toolStatus = checkTools();
  if (opts.checkTools) {
    if (opts.json) {
      console.log(JSON.stringify(toolStatus, null, 2));
    } else {
      console.log(toolStatus.note);
    }
    process.exit(toolStatus.ok ? 0 : 2);
  }

  if (process.platform !== "darwin") {
    const message =
      `macOS memory sampling cannot run on ${process.platform}/${process.arch}: ` +
      "WKWebView XPC helpers, vmmap, heap, footprint, and launchctl procinfo require a real macOS host. " +
      "No measurements were collected or fabricated.";
    if (opts.json) {
      console.log(
        JSON.stringify(
          {
            schema_version: SAMPLER_SCHEMA_VERSION,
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
    console.error(`desktop-macos-memory-sampler: ${toolStatus.note}`);
    process.exit(2);
  }

  if (opts.outMd) {
    try {
      assertSafeMarkdownTarget(opts.outMd);
    } catch (err) {
      console.error(`desktop-macos-memory-sampler: ${err.message}`);
      process.exit(1);
    }
  }

  const repoMeta = readRepoMetadata();
  const abortController = new AbortController();
  let interrupted = false;

  const onSignal = () => {
    interrupted = true;
    abortController.abort();
  };
  process.on("SIGINT", onSignal);
  process.on("SIGTERM", onSignal);

  let loopResult;
  try {
    loopResult = await runSamplingLoop({
      opts,
      collectTick: (elapsedS, phase) => collectSingleSampleOnMac(opts, elapsedS, phase),
      sleepFn: sleep,
      nowFn: () => Date.now(),
      abortSignal: abortController.signal,
      isInterrupted: () => interrupted,
      onStopLog: (elapsedS, tick) => {
        console.error(
          `desktop-macos-memory-sampler: sampling stopped at t=${elapsedS}s (${tick.reason}): ${(tick.warnings ?? []).join(" ")}`
        );
      }
    });
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }

  const { samples, stopReason, stopWarnings } = loopResult;
  if (samples.length === 0) {
    if (stopWarnings.length > 0) {
      console.error(`desktop-macos-memory-sampler: ${stopWarnings.join(" ")}`);
    } else if (stopReason) {
      console.error(`desktop-macos-memory-sampler: sampling failed (${stopReason})`);
    }
    process.exit(1);
  }

  const protocol = {
    warmup_seconds: opts.oneShot ? 0 : opts.warmupSeconds,
    idle_seconds: opts.oneShot ? 0 : opts.idleSeconds,
    interval_seconds: opts.intervalSeconds
  };
  const summary = computeRunSummary(samples, protocol);
  const outcome = evaluateRunOutcome({
    samples,
    summary,
    protocol,
    oneShot: opts.oneShot,
    interrupted,
    stopReason
  });

  const record = {
    schema_version: SAMPLER_SCHEMA_VERSION,
    metadata: {
      status: outcome.status,
      ...(outcome.stop_reason ? { stop_reason: outcome.stop_reason } : {}),
      captured_utc: new Date().toISOString(),
      git_sha: repoMeta.gitSha,
      app_version: repoMeta.appVersion,
      os: process.platform,
      arch: process.arch,
      os_version: repoMeta.osVersion,
      fixture: opts.fixture,
      server: opts.server,
      webkit_memory_cache_clear_15m: opts.webkitCacheClear,
      window_size: opts.windowSize,
      display_scale: opts.displayScale
    },
    summary,
    samples
  };

  assertPrivateDataFree(record);
  const md = formatBaselineMarkdown(record);
  assertPrivateDataFree(md);

  if (opts.outJson) {
    writeArtifactSafely(opts.outJson, `${JSON.stringify(record, null, 2)}\n`);
  }
  let writtenMdPath = null;
  if (opts.outMd) {
    writtenMdPath = writeRunMarkdownArtifact(opts.outMd, md, outcome.exit_code);
  }
  if (opts.json) {
    console.log(JSON.stringify(record, null, 2));
  } else {
    process.stdout.write(md);
  }
  if (outcome.exit_code !== 0) {
    const partialNote =
      writtenMdPath && opts.outMd && writtenMdPath !== opts.outMd
        ? `; preserved ${opts.outMd} and wrote partial summary to ${writtenMdPath}`
        : "";
    console.error(
      `desktop-macos-memory-sampler: run did not complete (${outcome.status}: ${outcome.stop_reason ?? "incomplete"})${partialNote}`
    );
    process.exit(outcome.exit_code);
  }
}

const invokedDirectly =
  process.argv[1] !== undefined &&
  resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));

if (invokedDirectly) {
  await main();
}
