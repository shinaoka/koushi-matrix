#!/usr/bin/env node
// Scripted macOS WebKit graphics memory attribution harness (Refs #2503, #2504).
//
// Reuses scripts/lib/macos-memory-parser.mjs and
// scripts/lib/macos-memory-regression.mjs helpers:
// - Samples the WebContent process (plus co-mapped GPU/Host/Networking helpers)
//   recording per sample: graphics charge, live & active layer counts, summed
//   layer area, compositing reasons, deduplicated IOSurface count/bytes,
//   physical footprint, dirty/purgeable, retention breakdown (active layers vs
//   reusable buffers vs unexplained retention), and process identity
//   (pid + start_time). Aggregates only.
// - Runs a controlled macOS WKWebView comparison against a disposable local
//   127.0.0.1 server: (a) static control page vs (b) Koushi's virtualized
//   3,000-row timeline across scrolling, room switching, width changes,
//   leaving the room, and post-idle settle checkpoints.
// - Also supports sampling a live koushi-desktop app instance (--sample-app)
//   using non-root responsibility lookup (with launchctl procinfo & CLI
//   override fallbacks).

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  assertPrivateDataFree,
  attributeAppProcesses,
  classifyProcessRole,
  parseLaunchctlProcinfo,
  parsePsTable
} from "./lib/macos-memory-parser.mjs";
import {
  ATTRIBUTION_GENERATED_MD_MARKER,
  CLOSED_COMPOSITING_REASON_KEYS,
  REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS,
  analyzeComparisonReport,
  buildAttributionSample,
  formatAttributionMarkdown,
  parseCaLayerTree,
  parseFootprintGraphicsBreakdown,
  parsePsWithStartTime,
  parseScrollingTree,
  parseVmmapGraphicsSummary,
  summarizeCompositingReasons,
  validateAttributionReport,
  validateAttributionSample
} from "./lib/macos-webkit-graphics.mjs";
import { checkTools, readRepoMetadata } from "./desktop-macos-memory-sampler.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const NODE_MAX_TIMER_MS = 2_147_483_647;
const SUBPROCESS_TIMEOUT_MS = 30_000;
const SUBPROCESS_MAX_BUFFER = 64 * 1024 * 1024;

export function parseCliArgs(argv) {
  const opts = {
    help: false,
    list: false,
    checkTools: false,
    compare: false,
    sampleApp: false,
    analyzePath: null,
    renderMdPath: null,
    pid: null,
    webcontentPids: [],
    gpuPids: [],
    networkingPids: [],
    samples: 1,
    intervalSeconds: 10,
    idleSeconds: [10, 60],
    width: 1280,
    height: 820,
    rowCount: 3000,
    scrollCycles: 6,
    cycles: 3,
    scratchDir: null,
    outJson: null,
    outMd: null,
    json: false
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const [flag, eqVal] = arg.includes("=")
      ? [arg.slice(0, arg.indexOf("=")), arg.slice(arg.indexOf("=") + 1)]
      : [arg, undefined];
    const val = () => {
      if (eqVal !== undefined) return eqVal;
      if (i + 1 >= argv.length) throw new Error(`Missing value for ${flag}`);
      i += 1;
      return argv[i];
    };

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
      case "--compare":
        opts.compare = true;
        break;
      case "--sample-app":
        opts.sampleApp = true;
        break;
      case "--analyze":
        opts.analyzePath = val();
        break;
      case "--render-md":
        opts.renderMdPath = val();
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
      case "--samples":
        opts.samples = parsePositiveInt(val(), "--samples");
        break;
      case "--interval-seconds":
        opts.intervalSeconds = parsePositiveInt(val(), "--interval-seconds");
        break;
      case "--idle-seconds":
        opts.idleSeconds = val()
          .split(",")
          .map((s) => parseNonNegativeInt(s.trim(), "--idle-seconds"))
          .sort((a, b) => a - b);
        break;
      case "--width":
        opts.width = parsePositiveInt(val(), "--width");
        break;
      case "--height":
        opts.height = parsePositiveInt(val(), "--height");
        break;
      case "--row-count":
        opts.rowCount = parsePositiveInt(val(), "--row-count");
        break;
      case "--scroll-cycles":
        opts.scrollCycles = parsePositiveInt(val(), "--scroll-cycles");
        break;
      case "--cycles":
        opts.cycles = parseCycleCount(val());
        break;
      case "--scratch-dir":
        opts.scratchDir = val();
        break;
      case "--out-json":
        opts.outJson = val();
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
  if (opts.compare) comparisonTimeoutMs(opts);
  return opts;
}

function comparisonTimeoutMs(opts) {
  const maxIdle = opts.idleSeconds.at(-1) ?? 0;
  const timeoutMs = (maxIdle + 180 + opts.cycles * 30) * 1000;
  if (timeoutMs > NODE_MAX_TIMER_MS) {
    const maxCycles = Math.floor((NODE_MAX_TIMER_MS / 1000 - maxIdle - 180) / 30);
    const limit = maxCycles >= 3 ? `maximum is ${maxCycles}` : "no cycle count of at least 3 fits";
    throw new Error(`--cycles: ${limit} with these idle settings (Node timer limit: ${NODE_MAX_TIMER_MS} ms)`);
  }
  return timeoutMs;
}

function parsePositiveInt(raw, flag) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n <= 0) throw new Error(`${flag} must be a positive integer`);
  return n;
}

function parseCycleCount(raw) {
  const n = Number(raw);
  if (!Number.isInteger(n)) throw new Error("--cycles must be an integer");
  if (n < 3) throw new Error("--cycles must be >= 3");
  return n;
}

function parseNonNegativeInt(raw, flag) {
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 0) throw new Error(`${flag} must be a non-negative integer`);
  return n;
}

function parsePidCsv(raw, flag) {
  return String(raw)
    .split(",")
    .map((p) => p.trim())
    .filter(Boolean)
    .map((p) => parsePositiveInt(p, flag));
}

function safeExec(command, args, timeoutMs = SUBPROCESS_TIMEOUT_MS) {
  try {
    const stdout = execFileSync(command, args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: timeoutMs,
      maxBuffer: SUBPROCESS_MAX_BUFFER
    });
    return { ok: true, stdout, stderr: "" };
  } catch (err) {
    return {
      ok: false,
      stdout: typeof err?.stdout === "string" ? err.stdout : "",
      stderr: typeof err?.stderr === "string" ? err.stderr : "",
      code: err?.status ?? null
    };
  }
}

function safeExecAsync(command, args, timeoutMs = SUBPROCESS_TIMEOUT_MS) {
  return new Promise((resolvePromise) => {
    const child = spawn(command, args, {
      stdio: ["ignore", "pipe", "pipe"]
    });
    let stdout = "";
    let stderr = "";
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolvePromise(result);
    };
    const timer = setTimeout(() => {
      try {
        child.kill("SIGTERM");
      } catch {
        // ignore
      }
      setTimeout(() => {
        try {
          child.kill("SIGKILL");
        } catch {
          // ignore
        }
      }, 2000);
      finish({ ok: false, stdout, stderr: `${stderr}\nTimed out after ${timeoutMs}ms`, code: null });
    }, timeoutMs);
    child.stdout.on("data", (chunk) => {
      const s = chunk.toString("utf8");
      stdout += s;
      process.stderr.write(s);
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk.toString("utf8");
    });
    child.on("error", (err) => {
      finish({ ok: false, stdout, stderr: `${stderr}\n${err.message}`, code: null });
    });
    child.on("close", (code) => {
      finish({ ok: code === 0, stdout, stderr, code });
    });
  });
}

function printUsage() {
  console.log(`Usage: node scripts/desktop-macos-webkit-graphics.mjs [mode] [options]

Scripted macOS WebKit graphics memory attribution harness (Refs #2503, #2504).
Records aggregate-only metrics (never raw dumps or private room content).

Modes:
  --list                         List required sample fields and closed compositing reasons
  --check-tools                  Verify macOS sampling & Swift compilation tools
  --compare                      Run controlled macOS WKWebView comparison:
                                 (a) static control vs (b) 3,000-row virtualized timeline
  --sample-app                   Sample a running koushi-desktop app's WebContent process
  --analyze <report.json>        Validate and re-analyze a saved aggregate report JSON
  --render-md <report.json>      Render Markdown summary from a saved aggregate report JSON
  --help                         Show this help text

Options:
  --pid=<pid>                    Native koushi-desktop PID (auto-detects single instance)
  --webcontent-pid=<csv>         Explicit WebContent PID override(s)
  --gpu-pid=<csv>                Explicit GPU PID override(s)
  --networking-pid=<csv>         Explicit Networking PID override(s)
  --samples=<N>                  Number of samples for --sample-app (default: 1)
  --interval-seconds=<sec>       Interval between --sample-app ticks (default: 10)
  --idle-seconds=<csv>           Idle settle offsets in seconds for --compare (default: 10,60)
  --width=<px> --height=<px>     Fixed logical window dimensions (default: 1280x820)
  --row-count=<N>                Timeline row count for --compare (default: 3000)
  --cycles=<N>                   Repeated width+room cycles for --compare (default: 3, minimum 3)
  --scratch-dir=<dir>            Directory for temporary raw captures (outside repo)
  --out-json=<path>              Write private-data-free aggregate JSON report
  --out-md=<path>                Write generated Markdown report
  --json                         Print aggregate JSON to stdout`);
}

function printList() {
  console.log("Required sample fields:");
  for (const field of REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS) {
    console.log(`  ${field}`);
  }
  console.log("  memory.physical_footprint_bytes");
  console.log("  memory.dirty_bytes");
  console.log("  memory.purgeable_bytes");
  console.log("  memory.graphics_charge_bytes");
  console.log("  iosurface.count");
  console.log("  iosurface.bytes");
  console.log("  layers.live_layer_count");
  console.log("  layers.active_layer_count");
  console.log("  layers.summed_layer_area_px2");
  console.log("  process_identity.pid");
  console.log("  process_identity.start_time");
  console.log("\nClosed compositing reason keys:");
  for (const reason of CLOSED_COMPOSITING_REASON_KEYS) {
    console.log(`  ${reason}`);
  }
}

function compileSwiftHelper(srcRelPath, binName, buildDir) {
  const srcPath = join(repoRoot, srcRelPath);
  const outPath = join(buildDir, binName);
  const res = safeExec("swiftc", ["-O", srcPath, "-o", outPath], 120_000);
  if (!res.ok) {
    throw new Error(`Failed to compile ${srcRelPath}: ${res.stderr}`);
  }
  return outPath;
}

/**
 * Attribute WebKit helpers to a native koushi-desktop PID on macOS without
 * requiring root by preferring `responsibility_get_pid_responsible_for_pid`
 * and falling back to `launchctl procinfo`, PPID ancestry, or CLI overrides.
 */
export function discoverAppProcessesWithStartTimes(opts, buildDir) {
  const psCommRes = safeExec("ps", ["-axwwo", "pid=,ppid=,comm="]);
  const psArgsRes = safeExec("ps", ["-axwwo", "pid=,args="]);
  const psStartRes = safeExec("ps", ["-axwwo", "pid=,ppid=,lstart=,comm="]);
  if (!psCommRes.ok || !psArgsRes.ok || !psStartRes.ok) {
    throw new Error("Failed to query macOS ps table.");
  }
  const psRows = parsePsTable(psCommRes.stdout, psArgsRes.stdout);
  const startRows = parsePsWithStartTime(psStartRes.stdout);
  const startByPid = new Map(startRows.map((r) => [r.pid, r.start_time]));

  const helperPids = psRows
    .filter((r) => {
      const role = classifyProcessRole(r);
      return role === "webcontent" || role === "gpu" || role === "networking";
    })
    .map((r) => r.pid);

  const procinfoByPid = new Map();
  if (helperPids.length > 0) {
    try {
      const helperBin = compileSwiftHelper(
        "scripts/macos/macos-responsible-pids.swift",
        "macos-responsible-pids",
        buildDir
      );
      const respRes = safeExec(helperBin, helperPids.map(String));
      if (respRes.ok) {
        const parsed = JSON.parse(respRes.stdout);
        for (const [pidStr, respPid] of Object.entries(parsed?.responsible_by_pid ?? {})) {
          const pid = Number(pidStr);
          if (Number.isInteger(pid) && Number.isInteger(respPid)) {
            procinfoByPid.set(pid, {
              responsible_pid: respPid,
              parent_pid: null,
              domain_pid: null,
              matches_bundle_id: false
            });
          }
        }
      }
    } catch {
      // Fallback to launchctl procinfo below
    }

    if (procinfoByPid.size === 0) {
      for (const pid of helperPids) {
        const infoRes = safeExec("launchctl", ["procinfo", String(pid)]);
        if (infoRes.ok) {
          procinfoByPid.set(pid, parseLaunchctlProcinfo(infoRes.stdout, "chat.koushi.desktop"));
        }
      }
    }
  }

  const attribution = attributeAppProcesses({
    nativePid: opts.pid,
    psRows,
    procinfoByPid,
    overrides: {
      webcontentPids: opts.webcontentPids,
      gpuPids: opts.gpuPids,
      networkingPids: opts.networkingPids
    }
  });

  return {
    ...attribution,
    startByPid
  };
}

function collectLiveAppSample(opts, buildDir, elapsedS, checkpoint) {
  const discovery = discoverAppProcessesWithStartTimes(opts, buildDir);
  if (!discovery.ok) {
    throw new Error(`Process discovery failed (${discovery.reason}): ${discovery.warnings.join(" ")}`);
  }

  const webProcs = discovery.processes.filter((p) => p.role === "webcontent");
  const gpuProcs = discovery.processes.filter((p) => p.role === "gpu");
  const netProcs = discovery.processes.filter((p) => p.role === "networking");
  const allPids = discovery.processes.map((p) => p.pid);

  const primaryWeb = webProcs[0] ?? null;
  const vmRes = primaryWeb ? safeExec("vmmap", ["--summary", String(primaryWeb.pid)]) : { ok: false, stdout: "" };
  const vmSummary = vmRes.ok ? parseVmmapGraphicsSummary(vmRes.stdout) : parseVmmapGraphicsSummary("");

  const fpTempDir = mkdtempSync(join(tmpdir(), "koushi-gfx-fp-"));
  const fpPath = join(fpTempDir, "footprint.json");
  let fpBreakdown = parseFootprintGraphicsBreakdown("");
  try {
    const fpArgs = ["-j", fpPath, "--swapped"];
    for (const pid of allPids) fpArgs.push("-p", String(pid));
    const fpRes = safeExec("footprint", fpArgs);
    if (fpRes.ok && existsSync(fpPath)) {
      fpBreakdown = parseFootprintGraphicsBreakdown(readFileSync(fpPath, "utf8"), {
        webcontentPids: webProcs.map((p) => p.pid),
        gpuPids: gpuProcs.map((p) => p.pid),
        nativePid: discovery.native_pid,
        networkingPids: netProcs.map((p) => p.pid)
      });
    }
  } finally {
    rmSync(fpTempDir, { recursive: true, force: true });
  }

  const startTime =
    vmSummary.launch_time ??
    (primaryWeb ? discovery.startByPid.get(primaryWeb.pid) ?? null : null);

  const sample = buildAttributionSample({
    timestampUtc: new Date().toISOString(),
    elapsedS,
    checkpoint,
    scenario: "live_app",
    displayScale: 2,
    processIdentity: primaryWeb ? { pid: primaryWeb.pid, start_time: startTime } : null,
    footprintBreakdown: fpBreakdown,
    vmmapSummary: vmSummary,
    layers: null,
    compositingReasons: null
  });
  validateAttributionSample(sample);
  return sample;
}

function startStaticControlServer() {
  return new Promise((resolvePromise, reject) => {
    const html = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Static Control</title>
<style>body{margin:0;padding:24px;font-family:-apple-system,sans-serif;background:#fff;color:#111;}</style>
</head>
<body><main><h1>Static Control Page</h1><p>Fixed layout baseline without virtualized timeline, sticky blur, or scroll activity.</p></main></body>
</html>`;
    const server = http.createServer((_req, res) => {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(html);
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolvePromise({
        url: `http://127.0.0.1:${addr.port}/`,
        close: () => new Promise((r) => server.close(() => r()))
      });
    });
  });
}

async function waitForHttpReady(url, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`Timed out waiting for local server at ${url}`);
}

async function startDisposableViteHarnessServer() {
  const desktopDir = join(repoRoot, "apps/desktop");
  // Pick a free ephemeral port on 127.0.0.1
  const port = await new Promise((resolvePromise, reject) => {
    const srv = http.createServer();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const p = srv.address().port;
      srv.close(() => resolvePromise(p));
    });
  });

  const viteBin = join(desktopDir, "node_modules/.bin/vite");
  if (!existsSync(viteBin)) {
    throw new Error(
      `apps/desktop/node_modules/.bin/vite not found; run \`npm --prefix apps/desktop ci\` first.`
    );
  }
  const child = spawn(viteBin, ["--host", "127.0.0.1", "--port", String(port), "--strictPort"], {
    cwd: desktopDir,
    stdio: ["ignore", "pipe", "pipe"],
    detached: true
  });
  const url = `http://127.0.0.1:${port}/appHarness.html`;
  try {
    await waitForHttpReady(url, 30_000);
  } catch (err) {
    try {
      process.kill(-child.pid, "SIGTERM");
    } catch {
      // ignore
    }
    throw err;
  }
  return {
    url,
    close: async () => {
      try {
        process.kill(-child.pid, "SIGTERM");
      } catch {
        try {
          child.kill("SIGTERM");
        } catch {
          // ignore
        }
      }
      await new Promise((r) => setTimeout(r, 300));
    }
  };
}

export function parseRunnerCheckpoints(outDir, staticBaselineGraphicsBytes = 0) {
  const checkpoints = readdirSync(outDir)
    .filter((f) => f.startsWith("checkpoint-") && f.endsWith(".json"))
    .map((file) => ({
      file,
      raw: JSON.parse(readFileSync(join(outDir, file), "utf8"))
    }))
    .sort((a, b) => Number(a.raw.index) - Number(b.raw.index));
  const samples = [];
  for (const { raw } of checkpoints) {
    const displayScale = Number.isFinite(raw.display_scale) && raw.display_scale > 0 ? raw.display_scale : 2;
    const fpBreakdown = parseFootprintGraphicsBreakdown(raw.footprint_json ?? "", {
      webcontentPids: raw.web_pid > 0 ? [raw.web_pid] : [],
      gpuPids: raw.gpu_pid > 0 ? [raw.gpu_pid] : [],
      nativePid: raw.host_pid > 0 ? raw.host_pid : null,
      networkingPids: raw.net_pid > 0 ? [raw.net_pid] : []
    });
    const vmSummary = parseVmmapGraphicsSummary(raw.vmmap_web_summary ?? "");
    const layers = parseCaLayerTree(raw.ca_layer_tree ?? "", { displayScale });
    const scrolling = parseScrollingTree(raw.scrolling_tree ?? "");
    let domProbe = {};
    try {
      domProbe = JSON.parse(raw.dom_probe_json ?? "{}");
    } catch {
      domProbe = {};
    }
    const reasons = summarizeCompositingReasons({
      scrollingTree: scrolling,
      domReasons: domProbe.dom_reasons ?? null,
      backingTileLayerCount: layers.backing_tile_layer_count,
      domNodeCount: domProbe.dom_node_count ?? null,
      mountedTimelineRows: domProbe.mounted_timeline_rows ?? null
    });
    const startTime = vmSummary.launch_time ?? (raw.ps_lstart || null);
    const sample = buildAttributionSample({
      timestampUtc: raw.timestamp_utc,
      elapsedS: raw.elapsed_s,
      checkpoint: raw.checkpoint,
      scenario: raw.scenario,
      displayScale,
      processIdentity: raw.web_pid > 0 ? { pid: raw.web_pid, start_time: startTime } : null,
      footprintBreakdown: fpBreakdown,
      vmmapSummary: vmSummary,
      layers,
      compositingReasons: reasons,
      staticBaselineGraphicsBytes,
      displayLinkCadence: raw.display_link_callback_cadence_json ?? raw.display_link_callback_cadence ?? null
    });
    validateAttributionSample(sample);
    samples.push(sample);
  }
  return samples;
}

async function runControlledComparison(opts) {
  if (process.platform !== "darwin") {
    console.error("desktop-macos-webkit-graphics: --compare requires real macOS WKWebView.");
    process.exit(2);
  }
  const scratchRoot = opts.scratchDir
    ? resolve(opts.scratchDir)
    : mkdtempSync(join(tmpdir(), "koushi-wk-graphics-"));
  mkdirSync(scratchRoot, { recursive: true });
  const buildDir = join(scratchRoot, "bin");
  mkdirSync(buildDir, { recursive: true });

  const runnerBin = compileSwiftHelper(
    "scripts/macos/wkwebview-graphics-runner.swift",
    "wkwebview-graphics-runner",
    buildDir
  );

  const staticOutDir = join(scratchRoot, "static-control");
  const timelineOutDir = join(scratchRoot, "timeline-3000-rows");
  rmSync(staticOutDir, { recursive: true, force: true });
  rmSync(timelineOutDir, { recursive: true, force: true });
  mkdirSync(staticOutDir, { recursive: true });
  mkdirSync(timelineOutDir, { recursive: true });

  const idleArg = opts.idleSeconds.join(",");
  const runTimeoutMs = comparisonTimeoutMs(opts);
  const widthSequence = [1440, 960, 1120, opts.width];
  const roomSequence = ["Room A", "Room B", "Room A"];

  // (a) Static control page
  const staticSrv = await startStaticControlServer();
  try {
    const res = await safeExecAsync(
      runnerBin,
      [
        "--mode=static_control",
        `--url=${staticSrv.url}`,
        `--width=${opts.width}`,
        `--height=${opts.height}`,
        `--idle-seconds=${idleArg}`,
        `--out-dir=${staticOutDir}`
      ],
      runTimeoutMs
    );
    if (!res.ok) {
      throw new Error(`static_control runner failed (code=${res.code}): ${res.stderr}`);
    }
  } finally {
    await staticSrv.close();
  }

  const staticSamples = parseRunnerCheckpoints(staticOutDir, 0);
  const staticBaseline =
    staticSamples[staticSamples.length - 1]?.memory?.graphics_charge_bytes ?? 0;

  // (b) Virtualized 3,000-row Koushi timeline
  const viteSrv = await startDisposableViteHarnessServer();
  try {
    const res = await safeExecAsync(
      runnerBin,
      [
        "--mode=timeline_3000_rows",
        `--url=${viteSrv.url}`,
        `--width=${opts.width}`,
        `--height=${opts.height}`,
        `--row-count=${opts.rowCount}`,
        `--scroll-cycles=${opts.scrollCycles}`,
        `--cycles=${opts.cycles}`,
        `--cycle-widths=${widthSequence.join(",")}`,
        `--room-sequence=${roomSequence.join(",")}`,
        `--idle-seconds=${idleArg}`,
        `--out-dir=${timelineOutDir}`
      ],
      runTimeoutMs
    );
    if (!res.ok) {
      throw new Error(`timeline_3000_rows runner failed (code=${res.code}): ${res.stderr}`);
    }
  } finally {
    await viteSrv.close();
  }

  const timelineSamples = parseRunnerCheckpoints(timelineOutDir, staticBaseline);
  const repoMeta = readRepoMetadata();
  const displayScale = timelineSamples[0]?.layers?.display_scale ?? 2;

  const report = analyzeComparisonReport({
    metadata: {
      captured_utc: new Date().toISOString(),
      git_sha: repoMeta.gitSha,
      os: process.platform,
      arch: process.arch,
      os_version: repoMeta.osVersion,
      fixture: `synthetic-${opts.rowCount}-row-timeline`,
      server: "local-http-disposable",
      window_size: `${opts.width}x${opts.height}`,
      display_scale: displayScale,
      cycles: opts.cycles,
      width_sequence: widthSequence,
      room_sequence: roomSequence
    },
    staticControlSamples: staticSamples,
    timelineSamples
  });

  if (!opts.scratchDir) {
    rmSync(scratchRoot, { recursive: true, force: true });
  }
  return report;
}

function writeSafeArtifact(filePath, content, { requireMarker = false } = {}) {
  const abs = resolve(filePath);
  if (requireMarker && existsSync(abs)) {
    const existing = readFileSync(abs, "utf8");
    if (!existing.includes(ATTRIBUTION_GENERATED_MD_MARKER)) {
      throw new Error(`Refusing to overwrite hand-authored Markdown file: ${filePath}`);
    }
  }
  mkdirSync(dirname(abs), { recursive: true });
  writeFileSync(abs, content, "utf8");
}

async function main() {
  let opts;
  try {
    opts = parseCliArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`desktop-macos-webkit-graphics: ${err.message}`);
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
    const base = checkTools();
    const hasSwiftc = process.platform === "darwin" && safeExec("/usr/bin/which", ["swiftc"]).ok;
    const result = { ...base, swiftc: hasSwiftc, ok: base.ok && hasSwiftc };
    console.log(opts.json ? JSON.stringify(result, null, 2) : result.note);
    process.exit(result.ok ? 0 : 2);
  }

  if (opts.analyzePath || opts.renderMdPath) {
    const input = JSON.parse(readFileSync(resolve(opts.analyzePath ?? opts.renderMdPath), "utf8"));
    const report = opts.analyzePath
      ? analyzeComparisonReport({
          metadata: input.metadata,
          staticControlSamples: input.static_control?.samples ?? [],
          timelineSamples: input.timeline?.samples ?? [],
          liveAppSamples: input.live_app?.samples ?? []
        })
      : input;
    validateAttributionReport(report);
    const md = formatAttributionMarkdown(report);
    // Older reports mislabeled display-link callbacks as WebKit frames.
    const json = `${JSON.stringify(
      { ...report, webkit_frame_pacing: { status: "unavailable" } },
      (key, value) => key === "frame_pacing" ? undefined : value,
      2
    )}\n`;
    if (opts.outJson) writeSafeArtifact(opts.outJson, json);
    if (opts.outMd) writeSafeArtifact(opts.outMd, md, { requireMarker: true });
    process.stdout.write(opts.json ? json : md);
    process.exit(0);
  }

  if (opts.sampleApp) {
    if (process.platform !== "darwin") {
      console.error("desktop-macos-webkit-graphics: --sample-app requires real macOS.");
      process.exit(2);
    }
    const buildDir = mkdtempSync(join(tmpdir(), "koushi-gfx-helper-"));
    try {
      const liveSamples = [];
      for (let i = 0; i < opts.samples; i += 1) {
        if (i > 0) await new Promise((r) => setTimeout(r, opts.intervalSeconds * 1000));
        const sample = collectLiveAppSample(
          opts,
          buildDir,
          i * opts.intervalSeconds,
          `live_sample_${i + 1}`
        );
        liveSamples.push(sample);
      }
      const repoMeta = readRepoMetadata();
      const report = analyzeComparisonReport({
        metadata: {
          captured_utc: new Date().toISOString(),
          git_sha: repoMeta.gitSha,
          os: process.platform,
          arch: process.arch,
          os_version: repoMeta.osVersion,
          fixture: "synthetic-live-app",
          server: "tuwunel",
          window_size: `${opts.width}x${opts.height}`,
          display_scale: 2
        },
        staticControlSamples: [],
        timelineSamples: [],
        liveAppSamples: liveSamples
      });
      assertPrivateDataFree(report);
      const md = formatAttributionMarkdown(report);
      if (opts.outJson) writeSafeArtifact(opts.outJson, `${JSON.stringify(report, null, 2)}\n`);
      if (opts.outMd) writeSafeArtifact(opts.outMd, md, { requireMarker: true });
      process.stdout.write(opts.json ? `${JSON.stringify(report, null, 2)}\n` : md);
      process.exit(0);
    } finally {
      rmSync(buildDir, { recursive: true, force: true });
    }
  }

  if (opts.compare) {
    const report = await runControlledComparison(opts);
    const md = formatAttributionMarkdown(report);
    if (opts.outJson) writeSafeArtifact(opts.outJson, `${JSON.stringify(report, null, 2)}\n`);
    if (opts.outMd) writeSafeArtifact(opts.outMd, md, { requireMarker: true });
    process.stdout.write(opts.json ? `${JSON.stringify(report, null, 2)}\n` : md);
    process.exit(0);
  }

  printUsage();
  process.exit(1);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((err) => {
    console.error(`desktop-macos-webkit-graphics: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  });
}
