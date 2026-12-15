#!/usr/bin/env node
// Reproducible macOS native heap workload and CLI attribution runner (#2505, Refs #2503).
//
// Isolates in turn on the real unsigned debug `koushi-desktop` process against a
// disposable local Tuwunel homeserver:
//   1. baseline
//   2. sync
//   3. index_replay
//   4. edits
//   5. merges
//   6. media
//   7. idle (10s, 60s, 120s checkpoints)
//
// Scope: native `koushi-desktop` process only. WebKit helper processes
// (WebContent, GPU, Networking) remain explicitly unattributed here because
// `launchctl procinfo` requires sudo and WebKit graphics belongs to #2504.
//
// CLI attribution substitution (when Xcode / Instruments xctrace is absent):
//   - MallocStackLoggingNoCompact=1 + leaks --outputGraph --fullStackHistory
//   - malloc_history <memgraph> -callTree -invert / -highWaterMark
//   - heap -s --diffFrom=<prev.memgraph> <curr.memgraph> (phase generation diffs)
//   - heap -s + heap -z (live heap + per-zone allocator stats)
//   - vmmap --summary + full vmmap <pid> (dirty/compressed/empty regions)
//   - footprint -j (physical footprint)
//
// Raw captures (.memgraph, vmmap, malloc_history, app logs) are stored under
// ~/work/koushi-2503/2505/ (never in the repository or worker slot). Output
// JSON is validated private-data-free before writing.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  chmodSync,
  closeSync,
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  checkInstalledHomeserver,
  createRoom,
  freePort,
  inviteUser,
  joinRoom,
  minimalEnvironment,
  registerUser,
  startHomeserver,
  stopProcess,
  tuwunelConfig,
  waitForHomeserver
} from "./lib/local-homeserver-qa.mjs";
import { writeSensitivePayloadToPath } from "./lib/sensitive-fifo.mjs";
import {
  ATTRIBUTION_SCHEMA_VERSION,
  INSTRUMENTATION_LIMITS,
  REQUIRED_PHASES,
  buildCheckpointMetrics,
  computePhaseAndPostIdleDeltas,
  createDeterministicPrng,
  formatMiB,
  formatSignedMiB,
  generateSyntheticMessage,
  validateAttributionReport
} from "./lib/macos-native-heap-attribution.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const defaultFixturePath = join(repoRoot, "scripts", "fixtures", "macos-native-heap-workload.json");
const defaultWorkRoot = join(homedir(), "work", "koushi-2503");
const defaultLockPath = join(defaultWorkRoot, "sample.lock");
const SECRET_ENV_PATTERN = /(?:TOKEN|PASSWORD|SECRET|PRIVATE|CREDENTIAL|API[_-]?KEY|DSN|_KEY$)/i;
const SUBPROCESS_MAX_BUFFER = 128 * 1024 * 1024;
const SUBPROCESS_TIMEOUT_MS = 120_000;

export function parseArgs(argv) {
  const opts = {
    help: false,
    list: false,
    checkTools: false,
    run: false,
    binary: null,
    fixturePath: defaultFixturePath,
    captureDir: null,
    outJson: null,
    label: "main",
    stackLogging: "full", // full | lite | off
    lockPath: defaultLockPath,
    lockTimeoutSeconds: 1200,
    idleCheckpoints: null,
    keepProfile: false
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const [flag, eqVal] = arg.includes("=")
      ? [arg.slice(0, arg.indexOf("=")), arg.slice(arg.indexOf("=") + 1)]
      : [arg, undefined];
    const nextVal = () => {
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
      case "--run":
        opts.run = true;
        break;
      case "--binary":
        opts.binary = resolve(nextVal());
        break;
      case "--fixture":
        opts.fixturePath = resolve(nextVal());
        break;
      case "--capture-dir":
        opts.captureDir = resolve(nextVal());
        break;
      case "--out-json":
        opts.outJson = resolve(nextVal());
        break;
      case "--label":
        opts.label = nextVal().trim();
        break;
      case "--stack-logging": {
        const mode = nextVal().trim().toLowerCase();
        if (!["full", "lite", "off"].includes(mode)) {
          throw new Error(`--stack-logging must be full, lite, or off (got ${mode})`);
        }
        opts.stackLogging = mode;
        break;
      }
      case "--lock-path":
        opts.lockPath = resolve(nextVal());
        break;
      case "--lock-timeout-seconds":
        opts.lockTimeoutSeconds = Number(nextVal());
        break;
      case "--idle-checkpoints":
        opts.idleCheckpoints = nextVal()
          .split(",")
          .map((s) => Number(s.trim()))
          .filter((n) => Number.isFinite(n) && n >= 0);
        break;
      case "--keep-profile":
        opts.keepProfile = true;
        break;
      default:
        throw new Error(`Unknown option: ${flag}`);
    }
  }
  return opts;
}

function checkMacTools() {
  const isMac = process.platform === "darwin";
  const tools = {};
  for (const bin of ["vmmap", "heap", "footprint", "leaks", "malloc_history", "tuwunel", "mkfifo", "ffmpeg"]) {
    const r = spawnSync("which", [bin], { encoding: "utf8" });
    tools[bin] = r.status === 0;
  }
  const xctrace = spawnSync("xcrun", ["xctrace", "version"], { encoding: "utf8" });
  tools.xctrace = xctrace.status === 0;
  return {
    ok: isMac && tools.vmmap && tools.heap && tools.footprint && tools.leaks && tools.malloc_history && tools.tuwunel && tools.ffmpeg,
    platform: process.platform,
    arch: process.arch,
    tools
  };
}

function sleep(ms) {
  return new Promise((resolvePromise) => setTimeout(resolvePromise, ms));
}

function isProcessAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error?.code === "EPERM";
  }
}

function sampleLockIsStale(lockPath) {
  try {
    const owner = JSON.parse(readFileSync(join(lockPath, "owner.json"), "utf8"));
    if (typeof owner?.pid === "number" && !isProcessAlive(owner.pid)) return true;
    if (typeof owner?.started_at === "number" && Date.now() - owner.started_at > 6 * 60 * 60 * 1000) {
      return true;
    }
    return false;
  } catch {
    // Legacy or half-created lock without readable owner metadata.
    try {
      return Date.now() - statSync(lockPath).mtimeMs > 60_000;
    } catch {
      return false;
    }
  }
}

async function acquireSampleLock(lockPath, timeoutSeconds) {
  mkdirSync(dirname(lockPath), { recursive: true });
  const deadline = Date.now() + timeoutSeconds * 1000;
  let waited = false;
  while (true) {
    try {
      mkdirSync(lockPath);
      writeFileSync(
        join(lockPath, "owner.json"),
        JSON.stringify({ pid: process.pid, started_at: Date.now() })
      );
      return;
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      if (sampleLockIsStale(lockPath)) {
        const stalePath = `${lockPath}.stale-${process.pid}-${Date.now()}`;
        try {
          renameSync(lockPath, stalePath);
          rmSync(stalePath, { recursive: true, force: true });
          console.error(`[lock] Removed stale sample lock ${lockPath}`);
        } catch {
          // Another waiter already removed or replaced it; retry immediately.
        }
        continue;
      }
      if (Date.now() >= deadline) {
        throw new Error(`Timed out waiting for sample lock ${lockPath} after ${timeoutSeconds}s`);
      }
      if (!waited) {
        console.error(`[lock] Waiting for ${lockPath} (another sampler is active)...`);
        waited = true;
      }
      await sleep(2000);
    }
  }
}

function releaseSampleLock(lockPath) {
  try {
    rmSync(lockPath, { recursive: true, force: true });
  } catch {
    // Ignore if already removed
  }
}

function runProbe(bin, args, { allowFail = true } = {}) {
  const r = spawnSync(bin, args, {
    encoding: "utf8",
    maxBuffer: SUBPROCESS_MAX_BUFFER,
    timeout: SUBPROCESS_TIMEOUT_MS
  });
  if (r.status !== 0 && !allowFail) {
    throw new Error(`${bin} ${args.join(" ")} failed (exit=${r.status}): ${(r.stderr || "").slice(0, 300)}`);
  }
  return {
    ok: r.status === 0,
    status: r.status,
    stdout: r.stdout || "",
    stderr: r.stderr || ""
  };
}

/**
 * Wrap a bare unsigned debug `koushi-desktop` executable inside a throwaway
 * `.app` bundle in `sandboxDir` so macOS frameworks that require a main bundle
 * (such as `UNUserNotificationCenter`) initialize without crashing, while
 * keeping an isolated QA bundle identifier and no hardened runtime.
 */
function prepareUnsignedAppBundle(binaryPath, sandboxDir) {
  if (binaryPath.includes(".app/Contents/MacOS/")) {
    return binaryPath;
  }
  const appDir = join(sandboxDir, "KoushiQA2505.app");
  const contentsDir = join(appDir, "Contents");
  const macosDir = join(contentsDir, "MacOS");
  mkdirSync(macosDir, { recursive: true });
  const bundledBin = join(macosDir, "koushi-desktop");
  try {
    linkSync(binaryPath, bundledBin);
  } catch {
    copyFileSync(binaryPath, bundledBin);
  }
  chmodSync(bundledBin, 0o755);
  writeFileSync(
    join(contentsDir, "Info.plist"),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>koushi-desktop</string>
  <key>CFBundleIdentifier</key>
  <string>chat.koushi.desktop.qa2505</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>KoushiQA2505</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.42.1</string>
  <key>CFBundleVersion</key>
  <string>0.42.1</string>
</dict>
</plist>
`
  );
  return bundledBin;
}

function buildAppEnv(baseEnv, { profileDir, loginPipe, controlPipe, ackPath, stackLogging }) {
  const env = {};
  for (const [k, v] of Object.entries(baseEnv)) {
    if (!k.startsWith("KOUSHI_") && !k.startsWith("VITE_KOUSHI_") && !SECRET_ENV_PATTERN.test(k)) {
      env[k] = v;
    }
  }
  env.KOUSHI_DATA_DIR = profileDir;
  env.KOUSHI_RESTORE_SESSION = "0";
  env.KOUSHI_SKIP_SAVED_SESSIONS = "1";
  env.KOUSHI_SKIP_KEYCHAIN_PERSISTENCE = "1";
  env.KOUSHI_QA_DISABLE_SINGLE_INSTANCE = "1";
  env.KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR = join(profileDir, "qa-credential-store");
  env.KOUSHI_QA_LOGIN_PIPE = loginPipe;
  env.KOUSHI_QA_CONTROL_PIPE = controlPipe;
  env.KOUSHI_QA_CONTROL_ACK_PATH = ackPath;
  if (stackLogging === "full") {
    env.MallocStackLoggingNoCompact = "1";
  } else if (stackLogging === "lite") {
    env.MallocStackLogging = "1";
  }
  return env;
}

function readAckLines(ackPath) {
  if (!existsSync(ackPath)) return [];
  return readFileSync(ackPath, "utf8")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      try {
        return JSON.parse(line);
      } catch {
        return null;
      }
    })
    .filter(Boolean);
}

async function sendControlCommand(controlPipe, ackPath, payload, timeoutMs = 30_000) {
  const beforeCount = readAckLines(ackPath).length;
  await writeSensitivePayloadToPath(controlPipe, `${JSON.stringify(payload)}\n`, timeoutMs);
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const lines = readAckLines(ackPath);
    if (lines.length > beforeCount) {
      return lines[lines.length - 1];
    }
    await sleep(100);
  }
  throw new Error(`Timed out waiting for control ack for command=${payload.command}`);
}

async function sendTextMessage(homeserver, accessToken, roomId, body, txnId) {
  const res = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/send/m.room.message/${encodeURIComponent(txnId)}`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ msgtype: "m.text", body })
    }
  );
  if (!res.ok) {
    throw new Error(`send message failed HTTP ${res.status}`);
  }
  const data = await res.json();
  return data.event_id;
}

async function sendEditMessage(homeserver, accessToken, roomId, targetEventId, newBody, txnId) {
  const res = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/send/m.room.message/${encodeURIComponent(txnId)}`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({
        msgtype: "m.text",
        body: `* ${newBody}`,
        "m.new_content": { msgtype: "m.text", body: newBody },
        "m.relates_to": { rel_type: "m.replace", event_id: targetEventId }
      })
    }
  );
  if (!res.ok) {
    throw new Error(`send edit failed HTTP ${res.status}`);
  }
  const data = await res.json();
  return data.event_id;
}

async function uploadMedia(homeserver, accessToken, filename, mimetype, buffer) {
  const res = await fetch(
    `${homeserver}/_matrix/media/v3/upload?filename=${encodeURIComponent(filename)}`,
    {
      method: "POST",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": mimetype
      },
      body: buffer
    }
  );
  if (!res.ok) {
    throw new Error(`upload media ${filename} failed HTTP ${res.status}`);
  }
  const data = await res.json();
  return data.content_uri;
}

async function sendMediaMessage(homeserver, accessToken, roomId, { msgtype, body, url, mimetype, size, extraInfo = {} }, txnId) {
  const res = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/send/m.room.message/${encodeURIComponent(txnId)}`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({
        msgtype,
        body,
        url,
        info: { mimetype, size, ...extraInfo }
      })
    }
  );
  if (!res.ok) {
    throw new Error(`send media message failed HTTP ${res.status}`);
  }
  const data = await res.json();
  return data.event_id;
}

async function setRoomAvatar(homeserver, accessToken, roomId, url) {
  const res = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/state/m.room.avatar/`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ url })
    }
  );
  if (!res.ok) {
    throw new Error(`set room avatar failed HTTP ${res.status}`);
  }
}

async function runPool(items, concurrency, fn) {
  const results = new Array(items.length);
  let nextIndex = 0;
  async function worker() {
    while (nextIndex < items.length) {
      const idx = nextIndex;
      nextIndex += 1;
      results[idx] = await fn(items[idx], idx);
    }
  }
  const workers = [];
  for (let w = 0; w < Math.min(concurrency, items.length); w += 1) {
    workers.push(worker());
  }
  await Promise.all(workers);
  return results;
}

/**
 * Generate a deterministic valid PNG of exact `width`x`height` dimensions from
 * a seed-driven tiled RGB pattern, encoded with ffmpeg. Fails loudly if ffmpeg
 * is missing or fails so the workload never silently substitutes a 1x1 image.
 */
function generateDeterministicPng(width, height, seed, tempDir, filename) {
  const outPath = join(tempDir, filename);
  const rng = createDeterministicPrng(seed);
  const tile = 32;
  const tileRgb = Buffer.alloc(tile * tile * 3);
  for (let i = 0; i < tileRgb.length; i += 1) {
    tileRgb[i] = rng() & 0xff;
  }
  const rgb = Buffer.alloc(width * height * 3);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const src = ((y % tile) * tile + (x % tile)) * 3;
      const dst = (y * width + x) * 3;
      tileRgb.copy(rgb, dst, src, src + 3);
    }
  }
  const ff = spawnSync(
    "ffmpeg",
    [
      "-hide_banner", "-loglevel", "error", "-y",
      "-f", "rawvideo", "-pix_fmt", "rgb24",
      "-s", `${width}x${height}`, "-i", "pipe:0",
      "-frames:v", "1", outPath
    ],
    {
      env: minimalEnvironment(),
      input: rgb,
      stdio: ["pipe", "ignore", "pipe"],
      maxBuffer: 4 * 1024 * 1024
    }
  );
  if (ff.status !== 0 || !existsSync(outPath)) {
    const stderr = (ff.stderr ?? Buffer.alloc(0)).toString().slice(0, 300);
    throw new Error(`ffmpeg failed to generate deterministic ${width}x${height} PNG: ${stderr}`);
  }
  return readFileSync(outPath);
}

/**
 * Generate a deterministic synthetic MP4-headed buffer of exact byte length
 * (exercises DownloadMedia file write + koushi-media Range seek reads without
 * requiring slow video encoding).
 */
export function generateDeterministicSyntheticMp4(byteLength, seed) {
  const buf = Buffer.alloc(byteLength);
  // Minimal ISO BMFF ftyp header so media sniffers recognize MP4
  const ftyp = Buffer.from([
    0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70,
    0x69, 0x73, 0x6f, 0x6d, 0x00, 0x00, 0x02, 0x00,
    0x69, 0x73, 0x6f, 0x6d, 0x6d, 0x70, 0x34, 0x31
  ]);
  ftyp.copy(buf, 0);
  const rng = createDeterministicPrng(seed);
  // Fill 4 KiB blocks deterministically
  const block = Buffer.alloc(4096);
  for (let i = 0; i < block.length; i += 4) {
    block.writeUInt32LE(rng(), i);
  }
  for (let offset = ftyp.length; offset < byteLength; offset += block.length) {
    const chunk = Math.min(block.length, byteLength - offset);
    block.copy(buf, offset, 0, chunk);
  }
  return buf;
}

function findCachedMediaRef(profileDir) {
  const found = [];
  function walk(dir) {
    if (!existsSync(dir)) return;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === "media-downloads") {
          for (const roomEntry of readdirSync(full, { withFileTypes: true })) {
            if (!roomEntry.isDirectory()) continue;
            const roomDir = join(full, roomEntry.name);
            for (const file of readdirSync(roomDir)) {
              if (!file.endsWith(".bin")) continue;
              const filePath = join(roomDir, file);
              const size = statSync(filePath).size;
              found.push({
                roomHash: roomEntry.name,
                eventHash: file.slice(0, -4),
                size
              });
            }
          }
        } else {
          walk(full);
        }
      }
    }
  }
  walk(profileDir);
  return found.sort((a, b) => b.size - a.size);
}

function countSearchIndexStoreFiles(profileDir) {
  let count = 0;
  let totalBytes = 0;
  function walk(dir) {
    if (!existsSync(dir)) return;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.name.endsWith(".store")) {
        count += 1;
        totalBytes += statSync(full).size;
      }
    }
  }
  walk(profileDir);
  return { store_file_count: count, store_total_bytes: totalBytes };
}

async function captureCheckpoint({
  pid,
  phase,
  label,
  startedAt,
  captureDir,
  stackLogging,
  prevMemgraphPath,
  controlPipe,
  ackPath
}) {
  const elapsedSeconds = Math.round((Date.now() - startedAt) / 100) / 10;
  const audit = await sendControlCommand(controlPipe, ackPath, { command: "audit_memory" }, 30_000).catch(
    () => null
  );

  const vmSummary = runProbe("vmmap", ["--summary", String(pid)]);
  const vmFull = runProbe("vmmap", ["-wide", String(pid)]);
  const heapS = runProbe("heap", ["-s", String(pid)]);
  const heapZ = runProbe("heap", ["-z", String(pid)]);

  const fpJsonPath = join(captureDir, `${label}.footprint.json`);
  const fpRun = runProbe("footprint", ["-j", fpJsonPath, "--swapped", "-p", String(pid)]);
  const footprintJsonText = fpRun.ok && existsSync(fpJsonPath) ? readFileSync(fpJsonPath, "utf8") : "";

  writeFileSync(join(captureDir, `${label}.vmmap-summary.txt`), vmSummary.stdout);
  writeFileSync(join(captureDir, `${label}.vmmap-full.txt`), vmFull.stdout);
  writeFileSync(join(captureDir, `${label}.heap-s.txt`), heapS.stdout);
  writeFileSync(join(captureDir, `${label}.heap-z.txt`), heapZ.stdout);

  let memgraphPath = null;
  let heapDiffText = "";
  let callTreeText = "";
  let highWaterCallTreeText = "";

  if (stackLogging !== "off") {
    memgraphPath = join(captureDir, `${label}.memgraph`);
    const leaksArgs =
      stackLogging === "full"
        ? [`--outputGraph=${memgraphPath}`, "--fullStackHistory", String(pid)]
        : [`--outputGraph=${memgraphPath}`, String(pid)];
    const leaksRun = runProbe("leaks", leaksArgs);
    if (existsSync(memgraphPath)) {
      if (prevMemgraphPath && existsSync(prevMemgraphPath)) {
        const diffRun = runProbe("heap", ["-s", `--diffFrom=${prevMemgraphPath}`, memgraphPath]);
        heapDiffText = diffRun.stdout;
        writeFileSync(join(captureDir, `${label}.heap-diff.txt`), heapDiffText);
      }
      const mhLive = runProbe("malloc_history", [
        memgraphPath,
        "-callTree",
        "-invert",
        "-collapseRecursion",
        "-ignoreThreads",
        "-consolidateAllBySymbol"
      ]);
      callTreeText = mhLive.stdout;
      writeFileSync(join(captureDir, `${label}.malloc-history-live.txt`), callTreeText);

      if (stackLogging === "full") {
        const mhHwm = runProbe("malloc_history", [
          memgraphPath,
          "-callTree",
          "-invert",
          "-highWaterMark",
          "-collapseRecursion",
          "-ignoreThreads",
          "-consolidateAllBySymbol"
        ]);
        highWaterCallTreeText = mhHwm.stdout;
        writeFileSync(join(captureDir, `${label}.malloc-history-hwm.txt`), highWaterCallTreeText);
      }
    } else {
      memgraphPath = null;
      writeFileSync(join(captureDir, `${label}.leaks-error.txt`), leaksRun.stderr);
    }
  }

  const checkpoint = buildCheckpointMetrics({
    phase,
    label,
    elapsed_seconds: elapsedSeconds,
    vmmapSummaryText: vmSummary.stdout,
    heapSummaryText: heapS.stdout,
    heapZonesText: heapZ.stdout,
    footprintJsonText,
    pid,
    heapDiffText,
    callTreeText,
    highWaterCallTreeText,
    inProcessAudit: audit
  });

  console.log(
    `[checkpoint] ${label} (${phase}, t=${elapsedSeconds}s): ` +
      `footprint=${formatMiB(checkpoint.metrics.footprint_bytes)} ` +
      `peak=${formatMiB(checkpoint.metrics.footprint_peak_bytes)} ` +
      `live_heap=${formatMiB(checkpoint.metrics.live_heap_bytes)} ` +
      `empty_large_realloc=${formatMiB(checkpoint.metrics.empty_large_realloc_dirty_plus_swapped_bytes)} ` +
      `stack_log_vm=${formatMiB(checkpoint.metrics.stack_logging_vm_bytes)}`
  );

  return { checkpoint, memgraphPath };
}

async function runWorkload(opts) {
  const toolCheck = checkMacTools();
  if (!toolCheck.ok) {
    throw new Error(`Required macOS native attribution tools unavailable: ${JSON.stringify(toolCheck)}`);
  }
  if (!opts.binary || !existsSync(opts.binary)) {
    throw new Error(`--binary must point to an existing unsigned debug koushi-desktop executable`);
  }

  const fixture = JSON.parse(readFileSync(opts.fixturePath, "utf8"));
  const phaseById = Object.fromEntries(fixture.phases.map((p) => [p.id, p]));
  const timestamp = new Date().toISOString().replaceAll(":", "-").replaceAll(".", "-");
  const captureDir =
    opts.captureDir ?? join(defaultWorkRoot, "2505", `${opts.label}-${opts.stackLogging}-${timestamp}`);
  mkdirSync(captureDir, { recursive: true });

  let sandboxDir = null;
  let lockAcquired = false;
  let homeserverChild = null;
  let appChild = null;
  let cleanedUp = false;
  const cleanupSync = () => {
    if (cleanedUp) return;
    cleanedUp = true;
    if (appChild && appChild.exitCode === null) {
      try {
        appChild.kill("SIGKILL");
      } catch {
        // Ignore
      }
    }
    if (homeserverChild && homeserverChild.exitCode === null) {
      try {
        homeserverChild.kill("SIGKILL");
      } catch {
        // Ignore
      }
    }
    if (sandboxDir && !opts.keepProfile) {
      try {
        rmSync(sandboxDir, { recursive: true, force: true });
      } catch {
        // Ignore
      }
    }
    if (lockAcquired) releaseSampleLock(opts.lockPath);
  };
  const onSignal = (signal) => {
    cleanupSync();
    process.exit(signal === "SIGINT" ? 130 : 143);
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);

  try {
    await acquireSampleLock(opts.lockPath, opts.lockTimeoutSeconds);
    lockAcquired = true;
    sandboxDir = mkdtempSync(join(tmpdir(), "koushi-2505-"));
    const serverDir = join(sandboxDir, "tuwunel");
    const profileDir = join(sandboxDir, "profile");
    const mediaTmpDir = join(sandboxDir, "media-gen");
    mkdirSync(serverDir, { recursive: true });
    mkdirSync(profileDir, { recursive: true });
    mkdirSync(mediaTmpDir, { recursive: true });
    checkInstalledHomeserver("tuwunel");
    const port = await freePort();
    const homeserver = `http://127.0.0.1:${port}`;
    const configPath = join(serverDir, "tuwunel.toml");
    const serverLogPath = join(captureDir, "tuwunel.log");
    writeFileSync(
      configPath,
      tuwunelConfig({ serverName: "localhost", port, dataDir: join(serverDir, "db") })
    );
    homeserverChild = startHomeserver("tuwunel", configPath, serverLogPath);
    await waitForHomeserver(homeserver, homeserverChild, 30_000, serverLogPath);

    const driverPass = `drv-${randomBytes(8).toString("hex")}`;
    const viewerPass = `vwr-${randomBytes(8).toString("hex")}`;
    const driver = await registerUser(homeserver, "driver2505", driverPass);
    const viewer = await registerUser(homeserver, "viewer2505", viewerPass);
    const room = await createRoom(homeserver, driver.access_token, {
      name: fixture.room_name,
      preset: "private_chat"
    });
    await inviteUser(homeserver, driver.access_token, room.room_id, viewer.user_id);
    await joinRoom(homeserver, viewer.access_token, room.room_id);
    // Log out the temporary registration device so koushi-desktop signs in as
    // the sole device on this synthetic account (NewIdentity bootstrap).
    await fetch(`${homeserver}/_matrix/client/v3/logout`, {
      method: "POST",
      headers: { authorization: `Bearer ${viewer.access_token}`, "content-type": "application/json" },
      body: "{}"
    }).catch(() => {});
    await sendTextMessage(
      homeserver,
      driver.access_token,
      room.room_id,
      "Synthetic baseline seed message.",
      "seed-0001"
    );

    const loginPipe = join(sandboxDir, "qa-login.pipe");
    const controlPipe = join(sandboxDir, "qa-control.pipe");
    const ackPath = join(sandboxDir, "qa-control-ack.jsonl");
    for (const pipe of [loginPipe, controlPipe]) {
      const r = spawnSync("mkfifo", ["-m", "600", pipe], { stdio: "ignore" });
      if (r.status !== 0) throw new Error(`Failed to create FIFO ${pipe}`);
    }

    const launchBinary = prepareUnsignedAppBundle(opts.binary, sandboxDir);
    const appLogPath = join(captureDir, "koushi-desktop.log");
    const appLogFd = openSync(appLogPath, "a");
    appChild = spawn(launchBinary, [], {
      env: buildAppEnv(process.env, {
        profileDir,
        loginPipe,
        controlPipe,
        ackPath,
        stackLogging: opts.stackLogging
      }),
      stdio: ["ignore", appLogFd, appLogFd]
    });
    closeSync(appLogFd);

    const pid = appChild.pid;
    const startedAt = Date.now();
    console.log(`[launch] koushi-desktop pid=${pid} label=${opts.label} stack_logging=${opts.stackLogging}`);

    await writeSensitivePayloadToPath(
      loginPipe,
      `${JSON.stringify({
        homeserver,
        username: "viewer2505",
        password: viewerPass,
        device_display_name: "Native Heap Attribution 2505",
        bootstrap_new_identity: true
      })}\n`,
      30_000
    );

    // Wait for session ready & room visible
    const loginDeadline = Date.now() + 45_000;
    let readyAudit = null;
    while (Date.now() < loginDeadline) {
      await sleep(1000);
      const a = await sendControlCommand(controlPipe, ackPath, { command: "audit_memory" }, 15_000);
      if (a.session_ready && a.room_count >= 1) {
        readyAudit = a;
        break;
      }
    }
    if (!readyAudit) {
      throw new Error("koushi-desktop did not reach session_ready with joined room within 45s");
    }

    await sendControlCommand(controlPipe, ackPath, {
      command: "select_room",
      room_id: room.room_id
    });
    await sleep(4000);

    const checkpoints = [];
    let prevMemgraph = null;
    const phaseMeta = {};

    const take = async (phase, label) => {
      const { checkpoint, memgraphPath } = await captureCheckpoint({
        pid,
        phase,
        label,
        startedAt,
        captureDir,
        stackLogging: opts.stackLogging,
        prevMemgraphPath: prevMemgraph,
        controlPipe,
        ackPath
      });
      checkpoints.push(checkpoint);
      if (memgraphPath) prevMemgraph = memgraphPath;
      return checkpoint;
    };

    // Phase 0: baseline
    await take("baseline", "01_baseline");

    // Phase 1: sync
    const syncCfg = phaseById.sync;
    const syncEventIds = await runPool(
      Array.from({ length: syncCfg.message_count }, (_, i) => i),
      syncCfg.concurrency,
      async (i) => {
        const body = generateSyntheticMessage(i, {
          phase: "sync",
          markerEvery: syncCfg.marker_every,
          seed: fixture.prng_seed
        });
        return sendTextMessage(
          homeserver,
          driver.access_token,
          room.room_id,
          body,
          `sync-${String(i).padStart(5, "0")}`
        );
      }
    );
    await sleep(6000);
    phaseMeta.sync = {
      messages_sent: syncEventIds.length,
      ...countSearchIndexStoreFiles(profileDir)
    };
    await take("sync", "02_after_sync");

    // Phase 2: index_replay
    const replayCfg = phaseById.index_replay;
    await sendControlCommand(controlPipe, ackPath, { command: "rebuild_search_index" });
    await sleep(1000);
    await sendControlCommand(controlPipe, ackPath, {
      command: "start_history_crawl",
      room_id: room.room_id
    });
    const crawlDeadline = Date.now() + 45_000;
    await sleep(2000);
    while (Date.now() < crawlDeadline) {
      const a = await sendControlCommand(controlPipe, ackPath, { command: "audit_memory" });
      if (!a.crawler_active) break;
      await sleep(1500);
    }
    for (const query of replayCfg.queries) {
      await sendControlCommand(controlPipe, ackPath, {
        command: "search_query",
        query,
        room_id: room.room_id
      });
      await sleep(800);
    }
    await sleep(3000);
    phaseMeta.index_replay = {
      queries_run: replayCfg.queries.length,
      ...countSearchIndexStoreFiles(profileDir)
    };
    await take("index_replay", "03_after_index_replay");

    // Phase 3: edits
    const editsCfg = phaseById.edits;
    const editTargets = syncEventIds.slice(0, Math.min(editsCfg.edit_count, syncEventIds.length));
    await runPool(editTargets, editsCfg.concurrency, async (targetId, i) => {
      const newBody = generateSyntheticMessage(10000 + i, {
        phase: "edit",
        markerEvery: 20,
        seed: fixture.prng_seed + 1
      });
      return sendEditMessage(
        homeserver,
        driver.access_token,
        room.room_id,
        targetId,
        newBody,
        `edit-${String(i).padStart(5, "0")}`
      );
    });
    await sleep(6000);
    phaseMeta.edits = {
      edits_sent: editTargets.length,
      ...countSearchIndexStoreFiles(profileDir)
    };
    await take("edits", "04_after_edits");

    // Phase 4: merges
    const mergesCfg = phaseById.merges;
    let mergeSent = 0;
    for (let burst = 0; burst < mergesCfg.burst_count; burst += 1) {
      await runPool(
        Array.from({ length: mergesCfg.messages_per_burst }, (_, i) => i),
        mergesCfg.concurrency,
        async (i) => {
          const seq = 20000 + burst * mergesCfg.messages_per_burst + i;
          const body = `${generateSyntheticMessage(seq, {
            phase: `merge-burst-${String(burst).padStart(2, "0")}`,
            markerEvery: 25,
            seed: fixture.prng_seed + 2 + burst
          })}`;
          return sendTextMessage(
            homeserver,
            driver.access_token,
            room.room_id,
            body,
            `merge-${burst}-${String(i).padStart(4, "0")}`
          );
        }
      );
      mergeSent += mergesCfg.messages_per_burst;
      await sleep(mergesCfg.inter_burst_wait_ms);
    }
    for (const query of mergesCfg.post_merge_queries) {
      await sendControlCommand(controlPipe, ackPath, {
        command: "search_query",
        query,
        room_id: room.room_id
      });
      await sleep(800);
    }
    await sleep(5000);
    // Wait briefly if a background Tantivy merge is still holding the search lock
    const mergeSettleDeadline = Date.now() + 20_000;
    while (Date.now() < mergeSettleDeadline) {
      const a = await sendControlCommand(controlPipe, ackPath, { command: "audit_memory" }).catch(() => null);
      if (a && a.search_decrypted_bytes_total !== null && a.search_decrypted_bytes_total > 0) break;
      await sleep(1500);
    }
    phaseMeta.merges = {
      bursts: mergesCfg.burst_count,
      messages_sent: mergeSent,
      ...countSearchIndexStoreFiles(profileDir)
    };
    await take("merges", "05_after_merges");

    // Phase 5: media
    const mediaCfg = phaseById.media;
    const mediaEventIds = [];
    // Upload & set deterministic room avatars
    for (let a = 0; a < mediaCfg.avatar_count; a += 1) {
      const avatarBytes = generateDeterministicPng(256, 256, fixture.prng_seed + 100 + a, mediaTmpDir, `avatar-${a}.png`);
      const mxc = await uploadMedia(homeserver, driver.access_token, `avatar-${a}.png`, "image/png", avatarBytes);
      await setRoomAvatar(homeserver, driver.access_token, room.room_id, mxc);
      await sleep(600);
    }
    // Upload & send deterministic PNG images
    for (let im = 0; im < mediaCfg.image_count; im += 1) {
      const pngBytes = generateDeterministicPng(1280, 720, fixture.prng_seed + 200 + im, mediaTmpDir, `img-${im}.png`);
      const mxc = await uploadMedia(homeserver, driver.access_token, `img-${im}.png`, "image/png", pngBytes);
      const eid = await sendMediaMessage(
        homeserver,
        driver.access_token,
        room.room_id,
        {
          msgtype: "m.image",
          body: `img-${im}.png`,
          url: mxc,
          mimetype: "image/png",
          size: pngBytes.length,
          extraInfo: { w: 1280, h: 720 }
        },
        `media-img-${im}`
      );
      mediaEventIds.push({ eventId: eid, kind: "png", size: pngBytes.length });
    }
    // Upload & send deterministic 16 MiB seekable MP4 attachment
    const mp4Bytes = generateDeterministicSyntheticMp4(mediaCfg.large_video_bytes, fixture.prng_seed + 300);
    const mp4Mxc = await uploadMedia(homeserver, driver.access_token, "synthetic-clip.mp4", "video/mp4", mp4Bytes);
    const mp4EventId = await sendMediaMessage(
      homeserver,
      driver.access_token,
      room.room_id,
      {
        msgtype: "m.video",
        body: "synthetic-clip.mp4",
        url: mp4Mxc,
        mimetype: "video/mp4",
        size: mp4Bytes.length,
        extraInfo: { w: 1280, h: 720, duration: 10000 }
      },
      "media-mp4-0"
    );
    mediaEventIds.push({ eventId: mp4EventId, kind: "mp4", size: mp4Bytes.length });

    await sleep(3000);
    // Download all attachments into Koushi's managed cache
    for (const item of mediaEventIds) {
      await sendControlCommand(controlPipe, ackPath, {
        command: "download_media",
        room_id: room.room_id,
        event_id: item.eventId
      });
    }
    // Wait until the large MP4 lands in media-downloads cache
    let cachedMedia = [];
    const mediaDeadline = Date.now() + 30_000;
    while (Date.now() < mediaDeadline) {
      cachedMedia = findCachedMediaRef(profileDir);
      if (cachedMedia.some((c) => c.size >= mediaCfg.large_video_bytes)) break;
      await sleep(500);
    }
    const largeCached = cachedMedia.find((c) => c.size >= mediaCfg.large_video_bytes) ?? cachedMedia[0];
    let rangeProbeAck = null;
    if (largeCached) {
      rangeProbeAck = await sendControlCommand(
        controlPipe,
        ackPath,
        {
          command: "probe_media_protocol",
          path: `/download/mp4/${largeCached.roomHash}/${largeCached.eventHash}`,
          range: mediaCfg.range_probe_header,
          repeat: mediaCfg.range_probe_repeats
        },
        60_000
      );
    }
    await sleep(3000);
    phaseMeta.media = {
      avatars_sent: mediaCfg.avatar_count,
      images_sent: mediaCfg.image_count,
      large_video_bytes: mediaCfg.large_video_bytes,
      cached_files_count: cachedMedia.length,
      range_probe_ok: Boolean(rangeProbeAck?.ok),
      range_probe_status: rangeProbeAck?.status ?? null,
      range_probe_body_len: rangeProbeAck?.body_len ?? null,
      range_probe_repeats: rangeProbeAck?.repeat ?? 0
    };
    await take("media", "06_after_media");

    // Phase 6: idle
    const idleCheckpoints = opts.idleCheckpoints ?? phaseById.idle.checkpoints_seconds;
    let prevWaitSec = 0;
    for (const targetSec of idleCheckpoints) {
      const waitSec = Math.max(0, targetSec - prevWaitSec);
      if (waitSec > 0) {
        await sleep(waitSec * 1000);
      }
      prevWaitSec = targetSec;
      await take("idle", `07_idle_${targetSec}s`);
    }

    // Graceful logout before stopping child
    await sendControlCommand(controlPipe, ackPath, { command: "logout" }, 15_000).catch(() => {});
    await sleep(1000);

    const deltas = computePhaseAndPostIdleDeltas(checkpoints);
    const swVers = runProbe("sw_vers", ["-productVersion"]).stdout.trim() || "unknown";
    const gitSha = runProbe("git", ["-C", repoRoot, "rev-parse", "--short=12", "HEAD"]).stdout.trim() || "unknown";
    const sdkSha = runProbe("git", ["-C", join(repoRoot, "vendor", "matrix-rust-sdk"), "rev-parse", "--short=12", "HEAD"]).stdout.trim() || "unknown";

    const report = {
      schema_version: ATTRIBUTION_SCHEMA_VERSION,
      run_label: opts.label,
      fixture_id: fixture.fixture_id,
      git_sha: gitSha,
      sdk_sha: sdkSha,
      platform: {
        os: "darwin",
        arch: process.arch,
        macos_version: swVers
      },
      stack_logging_mode: opts.stackLogging,
      instrumentation: INSTRUMENTATION_LIMITS,
      phase_metadata: phaseMeta,
      checkpoints,
      phase_deltas: deltas.phase_deltas,
      post_idle_deltas: deltas.post_idle_deltas
    };

    validateAttributionReport(report);

    const outJson = opts.outJson ?? join(captureDir, "aggregate-summary.json");
    mkdirSync(dirname(outJson), { recursive: true });
    writeFileSync(outJson, `${JSON.stringify(report, null, 2)}\n`);
    console.log(`[done] validated private-data-free aggregate report written to ${outJson}`);
    return report;
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
    if (!cleanedUp) {
      cleanedUp = true;
      if (appChild && appChild.exitCode === null) {
        try {
          appChild.kill("SIGTERM");
          await sleep(1500);
          if (appChild.exitCode === null) appChild.kill("SIGKILL");
        } catch {
          // Ignore
        }
      }
      if (homeserverChild) {
        await stopProcess(homeserverChild).catch(() => {});
      }
      if (sandboxDir && !opts.keepProfile) {
        rmSync(sandboxDir, { recursive: true, force: true });
      }
      if (lockAcquired) releaseSampleLock(opts.lockPath);
    }
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    console.log(`Usage: node scripts/desktop-macos-native-heap-workload.mjs [options]
  --check-tools                 Check macOS native heap attribution tools
  --list                        List isolated workload phases
  --run --binary=PATH           Run the 6-phase workload on an unsigned debug koushi-desktop
  --label=NAME                  Run label (e.g. pre2434, main, post-fix)
  --stack-logging=MODE          full (default) | lite | off
  --idle-checkpoints=CSV        Idle checkpoints in seconds (default: fixture 10,60,120)
  --capture-dir=DIR             Raw capture directory (default: ~/work/koushi-2503/2505/...)
  --out-json=PATH               Private-data-free aggregate JSON output path
  --lock-path=PATH              Shared Mac sampler lock path (default: ~/work/koushi-2503/sample.lock)`);
    return;
  }
  if (opts.list) {
    const fixture = JSON.parse(readFileSync(opts.fixturePath, "utf8"));
    for (const p of fixture.phases) {
      console.log(`${p.id}: ${p.description}`);
    }
    return;
  }
  if (opts.checkTools) {
    const res = checkMacTools();
    console.log(JSON.stringify(res, null, 2));
    if (!res.ok) process.exit(1);
    return;
  }
  if (opts.run) {
    await runWorkload(opts);
    return;
  }
  console.error("Specify --check-tools, --list, --run, or --help");
  process.exit(1);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  });
}
