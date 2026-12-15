import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, hostname, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import * as regressionLib from "./lib/macos-memory-regression.mjs";
import {
  DEFAULT_CALIBRATION_OPTIONS,
  REGRESSION_GENERATED_MD_MARKER,
  REGRESSION_SCHEMA_VERSION,
  REQUIRED_CHECKPOINTS,
  WORKLOAD_DEFINITIONS,
  analyzeMemoryTrace,
  calibrateThresholdsFromRuns,
  classifyTrend,
  evaluateThresholds,
  extractAnnotations,
  extractCheckpoints,
  formatCalibrationMarkdown,
  formatQaTokens,
  formatRegressionMarkdown,
  generateSyntheticTrace,
  getWorkloadDefinition,
  listWorkloads,
  runSyntheticVerificationSuite
} from "./lib/macos-memory-regression.mjs";
import {
  MIB,
  assertPrivateDataFree,
  mergeProcessProbeMetrics,
  parseVmmapSummary
} from "./lib/macos-memory-parser.mjs";
import {
  buildIsolatedLaunchEnvironment,
  parseCliArgs,
  runCheckpointSamplingLoop,
  validateRunOptions
} from "./desktop-macos-memory-regression.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const cliPath = join(repoRoot, "scripts/desktop-macos-memory-regression.mjs");

test("workload catalog covers all required #2506 workloads, smoke run, and opt-in 8-24h mixed run", () => {
  const expectedIds = [
    "smoke",
    "idle",
    "timeline_scroll",
    "room_switch",
    "window_sidebar_resize",
    "media",
    "threads",
    "search",
    "minimize_restore",
    "mixed_long_session"
  ];
  const listed = listWorkloads().map((w) => w.id);
  for (const id of expectedIds) {
    assert.ok(listed.includes(id), `missing workload ${id}`);
    const def = getWorkloadDefinition(id);
    assert.equal(def.id, id);
    assert.ok(Array.isArray(def.deterministic_steps) && def.deterministic_steps.length > 0);
    assert.deepEqual(def.default_idle_checkpoints_seconds, [10, 60, 300]);
  }
  assert.equal(WORKLOAD_DEFINITIONS.smoke.kind, "smoke");
  assert.equal(WORKLOAD_DEFINITIONS.smoke.opt_in, false);
  assert.equal(WORKLOAD_DEFINITIONS.mixed_long_session.kind, "long_session");
  assert.equal(WORKLOAD_DEFINITIONS.mixed_long_session.opt_in, true);
  assert.equal(WORKLOAD_DEFINITIONS.mixed_long_session.min_duration_hours, 8);
  assert.equal(WORKLOAD_DEFINITIONS.mixed_long_session.max_duration_hours, 24);
  assert.throws(() => getWorkloadDefinition("unknown_workload"), /Unknown workload/i);
});

test("macos-memory-parser preserves per-process resident_bytes (RSS) in merged probe metrics", () => {
  const vmmapSample = `
Physical footprint:         256.0M
Physical footprint (peak):  310.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED ALLOCATION      BYTES DIRTY+SWAP
REGION TYPE                        SIZE     SIZE     SIZE     SIZE      COUNT  ALLOCATED   FRAGMENT  % FRAG
===========                     ======= ======== ======== ======== ========== ========== ========== =======
MALLOC_TINY                       16.0M    12.0M    10.0M       0K        100       8.0M       2.0M     20%
IOSurface                         64.0M    48.0M    40.0M       0K         10      40.0M         0K      0%
===========                     ======= ======== ======== ======== ========== ========== ========== =======
TOTAL                             80.0M    60.0M    50.0M       0K        110      48.0M       2.0M      4%
`;
  const vm = parseVmmapSummary(vmmapSample);
  assert.equal(vm.resident_bytes, 60 * MIB);

  const merged = mergeProcessProbeMetrics({
    proc: { role: "webcontent", pid: 4002, attribution: "launchctl_procinfo" },
    vm,
    fp: null,
    heap: { source: "heap_s", status: "unavailable", live_heap_bytes: null, live_allocation_count: null },
    iosurfaceSharing: { status: "unavailable", shared_bytes: null, private_bytes: null }
  });
  assert.equal(merged.resident_bytes, 60 * MIB);
});

test("checkpoints cover after_warmup, peak, on_completion, idle_10s, idle_60s, and idle_5m", () => {
  assert.deepEqual(REQUIRED_CHECKPOINTS, [
    "after_warmup",
    "peak",
    "on_completion",
    "idle_10s",
    "idle_60s",
    "idle_5m"
  ]);

  const trace = generateSyntheticTrace("plateau", { workload: "timeline_scroll" });
  const extracted = extractCheckpoints(trace.samples, trace.protocol);

  for (const name of REQUIRED_CHECKPOINTS) {
    assert.equal(extracted.checkpoints[name].status, "available", `checkpoint ${name} should be available`);
    assert.equal(typeof extracted.checkpoints[name].overall_footprint_bytes, "number");
    assert.equal(typeof extracted.checkpoints[name].native_footprint_bytes, "number");
    assert.equal(typeof extracted.checkpoints[name].webcontent_footprint_bytes, "number");
    assert.equal(typeof extracted.checkpoints[name].webcontent_graphics_bytes, "number");
    assert.equal(typeof extracted.checkpoints[name].native_live_heap_bytes, "number");
  }
  assert.equal(extracted.missing_checkpoints.length, 0);
  assert.ok(
    extracted.checkpoints.peak.overall_footprint_bytes >=
      extracted.checkpoints.after_warmup.overall_footprint_bytes
  );
  assert.ok(
    extracted.checkpoints.idle_5m.overall_footprint_bytes <=
      extracted.checkpoints.peak.overall_footprint_bytes
  );
});

test("DOM and resource counts are tracked when present and honestly unavailable when absent", () => {
  const withDom = generateSyntheticTrace("plateau", { includeDomAndResources: true });
  const analysisWithDom = analyzeMemoryTrace(withDom);
  assert.equal(analysisWithDom.dom_and_resources.status, "available");
  assert.ok(analysisWithDom.dom_and_resources.peak_dom_node_count > 0);
  assert.ok(analysisWithDom.dom_and_resources.peak_mounted_timeline_rows > 0);

  const withoutDom = generateSyntheticTrace("plateau", { includeDomAndResources: false });
  const analysisWithoutDom = analyzeMemoryTrace(withoutDom);
  assert.equal(analysisWithoutDom.dom_and_resources.status, "unavailable");
  assert.equal(analysisWithoutDom.dom_and_resources.peak_dom_node_count, null);
  assert.equal(analysisWithoutDom.dom_and_resources.peak_mounted_timeline_rows, null);
});

test("annotations record both cache clears and automatic process restarts from PID turnover", () => {
  const trace = generateSyntheticTrace("sustained_growth_with_restart");
  const annotations = extractAnnotations(trace.samples, trace.annotations);

  const cacheClears = annotations.items.filter((item) => item.kind === "cache_clear");
  const restarts = annotations.items.filter((item) => item.kind === "process_restart");

  assert.ok(cacheClears.length >= 1, "expected at least one cache_clear annotation");
  assert.ok(restarts.length >= 1, "expected at least one automatic process_restart annotation");
  assert.equal(restarts[0].role, "webcontent");
  assert.notDeepEqual(restarts[0].previous_pids, restarts[0].current_pids);
  assert.equal(annotations.counts.cache_clear, cacheClears.length);
  assert.equal(annotations.counts.process_restart, restarts.length);
});

test("synthetic traces distinguish plateau, cache-clear sawtooth, sustained growth (even below budget), missing data, and threshold breach", () => {
  // 1. Plateau -> plateau, passes calibrated gate
  const plateauTrace = generateSyntheticTrace("plateau");
  const plateauAnalysis = analyzeMemoryTrace(plateauTrace);
  assert.equal(plateauAnalysis.trends.overall_footprint_iosurface_once.classification, "plateau");
  assert.equal(plateauAnalysis.overall_trend, "plateau");
  assert.equal(plateauAnalysis.evaluation.mode, "observe");
  assert.equal(plateauAnalysis.evaluation.verdict, "observe_only");
  assert.equal(plateauAnalysis.evaluation.exit_code, 0);

  // 2. Cache-clear sawtooth -> plateau (not false-positive leak) with cache clear annotations
  const sawtoothTrace = generateSyntheticTrace("cache_clear_sawtooth");
  const sawtoothAnalysis = analyzeMemoryTrace(sawtoothTrace);
  assert.equal(sawtoothAnalysis.overall_trend, "plateau");
  assert.ok(sawtoothAnalysis.annotations.counts.cache_clear >= 2);

  // 3. Sustained growth EVEN BELOW provisional 800 MiB overall ceiling -> sustained_growth
  const growthTrace = generateSyntheticTrace("sustained_growth");
  const growthAnalysis = analyzeMemoryTrace(growthTrace);
  assert.ok(
    growthAnalysis.checkpoints.idle_5m.overall_footprint_bytes < 800 * MIB,
    "sustained growth fixture should remain below provisional 800 MiB ceiling"
  );
  assert.equal(growthAnalysis.trends.overall_footprint_iosurface_once.classification, "sustained_growth");
  assert.equal(growthAnalysis.overall_trend, "sustained_growth");
  assert.ok(growthAnalysis.trends.overall_footprint_iosurface_once.ols_mib_per_hour > 5);

  // 4. Missing data (partial tick / missing WebContent) -> fail-closed missing_data
  const missingPartialTrace = generateSyntheticTrace("missing_data_partial");
  const missingPartialAnalysis = analyzeMemoryTrace(missingPartialTrace);
  assert.equal(missingPartialAnalysis.overall_trend, "missing_data");
  assert.equal(missingPartialAnalysis.evaluation.exit_code, 1);

  // 5. Missing checkpoints (missing idle_5m) -> incomplete checkpoints, fail-closed
  const missingCkptTrace = generateSyntheticTrace("missing_data_checkpoints");
  const missingCkptAnalysis = analyzeMemoryTrace(missingCkptTrace);
  assert.ok(missingCkptAnalysis.checkpoints_summary.missing_checkpoints.includes("idle_5m"));
  assert.equal(missingCkptAnalysis.evaluation.exit_code, 1);

  // 6. Threshold breach (flat plateau above ceiling) -> plateau trend + gate failure on ceiling
  const calibrated = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 4 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 8 })
  ]);
  assert.equal(calibrated.calibrated, true);
  assert.equal(calibrated.ready_for_gating, true);

  const breachTrace = generateSyntheticTrace("threshold_breach");
  const breachAnalysis = analyzeMemoryTrace(breachTrace, {
    mode: "gate",
    thresholds: calibrated
  });
  assert.equal(breachAnalysis.overall_trend, "plateau");
  assert.equal(breachAnalysis.evaluation.verdict, "fail");
  assert.equal(breachAnalysis.evaluation.exit_code, 1);
  assert.ok(breachAnalysis.evaluation.failures.some((f) => f.kind === "ceiling_breach"));

  // Sustained growth also fails calibrated gate even while under absolute MiB ceiling
  const gatedGrowth = analyzeMemoryTrace(growthTrace, {
    mode: "gate",
    thresholds: calibrated
  });
  assert.equal(gatedGrowth.evaluation.verdict, "fail");
  assert.equal(gatedGrowth.evaluation.exit_code, 1);
  assert.ok(gatedGrowth.evaluation.failures.some((f) => f.kind === "sustained_growth"));

  // Plateau passes calibrated gate
  const gatedPlateau = analyzeMemoryTrace(plateauTrace, {
    mode: "gate",
    thresholds: calibrated
  });
  assert.equal(gatedPlateau.evaluation.verdict, "pass");
  assert.equal(gatedPlateau.evaluation.exit_code, 0);
});

test("calibration requires repeated complete runs, flags high noise, and gate mode refuses uncalibrated profiles by default", () => {
  // Too few runs rejected
  assert.throws(
    () =>
      calibrateThresholdsFromRuns([
        generateSyntheticTrace("plateau"),
        generateSyntheticTrace("plateau")
      ]),
    /at least 3/i
  );

  // Incomplete / partial run rejected
  assert.throws(
    () =>
      calibrateThresholdsFromRuns([
        generateSyntheticTrace("plateau"),
        generateSyntheticTrace("plateau"),
        generateSyntheticTrace("missing_data_partial")
      ]),
    /incomplete|partial|missing/i
  );

  // Excessive run-to-run variance sets ready_for_gating = false
  const noisyCalibration = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 180 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 400 })
  ]);
  assert.equal(noisyCalibration.calibrated, true);
  assert.equal(noisyCalibration.ready_for_gating, false);
  assert.ok(noisyCalibration.warnings.length > 0);

  // Gate mode refuses uncalibrated threshold profile unless allowUncalibrated is set
  const plateauAnalysis = analyzeMemoryTrace(generateSyntheticTrace("plateau"));
  const uncalibrated = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    calibrated: false,
    ready_for_gating: true,
    workloads: ["smoke"],
    thresholds: {
      overall_footprint_iosurface_once_mib: 800,
      sustained_growth_mib_per_hour: 5
    }
  };
  assert.throws(
    () => evaluateThresholds(plateauAnalysis, uncalibrated, { mode: "gate" }),
    /uncalibrated|calibration/i
  );

  const allowedEval = evaluateThresholds(plateauAnalysis, uncalibrated, {
    mode: "gate",
    allowUncalibrated: true
  });
  assert.equal(allowedEval.verdict, "pass");
  assert.equal(DEFAULT_CALIBRATION_OPTIONS.min_runs, 3);
});

test("classifyTrend returns missing_data for sparse or zero-duration series", () => {
  const sparse = classifyTrend(
    [{ elapsed_s: 300, phase: "idle", aggregate: { overall: { footprint_bytes: 200 * MIB } } }],
    (s) => s.aggregate.overall.footprint_bytes
  );
  assert.equal(sparse.classification, "missing_data");

  const zeroSpan = classifyTrend(
    [
      { elapsed_s: 300, phase: "idle", aggregate: { overall: { footprint_bytes: 200 * MIB } } },
      { elapsed_s: 300, phase: "idle", aggregate: { overall: { footprint_bytes: 201 * MIB } } },
      { elapsed_s: 300, phase: "idle", aggregate: { overall: { footprint_bytes: 202 * MIB } } }
    ],
    (s) => s.aggregate.overall.footprint_bytes
  );
  assert.equal(zeroSpan.classification, "missing_data");
});

test("synthetic verification suite passes end-to-end and outputs private-data-free tokens and Markdown", () => {
  const suite = runSyntheticVerificationSuite();
  assert.equal(suite.ok, true);
  assert.ok(suite.cases.length >= 6);
  for (const c of suite.cases) {
    assert.equal(c.passed, true, `synthetic verification case ${c.name} failed: ${c.detail}`);
  }
  assertPrivateDataFree(suite);

  const plateauAnalysis = analyzeMemoryTrace(generateSyntheticTrace("plateau"));
  const tokens = formatQaTokens(plateauAnalysis);
  assert.ok(tokens.includes("macos_memory_workload=smoke"));
  assert.ok(tokens.includes("macos_memory_checkpoints=ok"));
  assert.ok(tokens.includes("macos_memory_trend=plateau"));
  assert.ok(tokens.includes("macos_memory_privacy=ok"));
  assert.ok(tokens.includes("macos_memory_cleanup=ok"));
  assertPrivateDataFree(tokens);

  const md = formatRegressionMarkdown(plateauAnalysis);
  assert.ok(md.startsWith(REGRESSION_GENERATED_MD_MARKER));
  assert.ok(md.includes("after_warmup"));
  assert.ok(md.includes("idle_5m"));
  assertPrivateDataFree(md);

  const calibrated = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 2 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 4 })
  ]);
  const calMd = formatCalibrationMarkdown(calibrated);
  assert.ok(calMd.startsWith(REGRESSION_GENERATED_MD_MARKER));
  assertPrivateDataFree(calMd);
});

test("CLI argument parsing, opt-in 8-24h guard, isolated launch env, and checkpoint loop", async () => {
  // Rejects mixed_long_session without explicit --opt-in-long-session
  const longOpts = parseCliArgs(["--run", "--workload=mixed_long_session", "--duration-hours=12"]);
  assert.throws(() => validateRunOptions(longOpts), /--opt-in-long-session/i);

  // Rejects duration outside 8..24 hours for mixed_long_session
  const shortLongOpts = parseCliArgs([
    "--run",
    "--workload=mixed_long_session",
    "--opt-in-long-session",
    "--duration-hours=2"
  ]);
  assert.throws(() => validateRunOptions(shortLongOpts), /8.*24/);

  const validLongOpts = parseCliArgs([
    "--run",
    "--workload=mixed_long_session",
    "--opt-in-long-session",
    "--duration-hours=8"
  ]);
  assert.doesNotThrow(() => validateRunOptions(validLongOpts));

  // Rejects external homeserver
  assert.throws(
    () => parseCliArgs(["--run", "--server=matrix.org"]),
    /tuwunel, synapse, dummy/i
  );

  // Isolated launch environment strips secrets and KOUSHI_* switches
  const isolated = buildIsolatedLaunchEnvironment(
    {
      PATH: "/usr/bin:/bin",
      KOUSHI_DATA_DIR: "/should/not/inherit",
      VITE_KOUSHI_FOO: "1",
      ACCESS_TOKEN: "synthetic-token-fixture", // secret-scan: allow
      MY_API_KEY: "synthetic-key-fixture" // secret-scan: allow
    },
    "/tmp/koushi-regression-sandbox"
  );
  assert.equal(isolated.KOUSHI_DATA_DIR, "/tmp/koushi-regression-sandbox");
  assert.equal(isolated.KOUSHI_RESTORE_SESSION, "0");
  assert.equal(isolated.KOUSHI_SKIP_SAVED_SESSIONS, "1");
  assert.equal(isolated.KOUSHI_SKIP_KEYCHAIN_PERSISTENCE, "1");
  assert.equal(isolated.VITE_KOUSHI_FOO, undefined);
  assert.equal(isolated.ACCESS_TOKEN, undefined);
  assert.equal(isolated.MY_API_KEY, undefined);

  // Checkpoint sampling loop collects after_warmup, active, on_completion, idle_10s, idle_60s, idle_5m
  let nowMs = 1_700_000_000_000;
  const seenCheckpoints = [];
  const loopRes = await runCheckpointSamplingLoop({
    schedule: {
      warmupSeconds: 10,
      activeSeconds: 20,
      idleCheckpointsSeconds: [10, 60, 300],
      intervalSeconds: 10
    },
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase, checkpoint) => {
      if (checkpoint) seenCheckpoints.push({ checkpoint, elapsedS, phase });
      return {
        ok: true,
        sample: {
          timestamp_utc: new Date(nowMs).toISOString(),
          elapsed_s: elapsedS,
          phase,
          checkpoint: checkpoint ?? null,
          status: "available",
          aggregate: {
            status: "available",
            native: { status: "available", pids: [100], footprint_bytes: 120 * MIB },
            webcontent: { status: "available", pids: [101], footprint_bytes: 180 * MIB },
            gpu: { status: "available", pids: [102], footprint_bytes: 40 * MIB },
            networking: { status: "available", pids: [103], footprint_bytes: 20 * MIB },
            gpu_and_networking: { status: "available", footprint_bytes: 60 * MIB },
            overall: { status: "available", footprint_bytes: 330 * MIB }
          }
        }
      };
    }
  });
  assert.equal(loopRes.stopReason, null);
  assert.deepEqual(
    seenCheckpoints.map((c) => c.checkpoint),
    ["after_warmup", "on_completion", "idle_10s", "idle_60s", "idle_5m"]
  );
  assert.equal(seenCheckpoints[0].elapsedS, 10);
  assert.equal(seenCheckpoints[1].elapsedS, 30);
  assert.equal(seenCheckpoints[2].elapsedS, 40);
  assert.equal(seenCheckpoints[3].elapsedS, 90);
  assert.equal(seenCheckpoints[4].elapsedS, 330);
});

test("CLI --list, --verify-synthetic, --analyze, --calibrate, and non-generated Markdown guard", () => {
  const listOut = execFileSync(process.execPath, [cliPath, "--list"], { encoding: "utf8" });
  assert.ok(listOut.includes("smoke"));
  assert.ok(listOut.includes("mixed_long_session"));
  assert.ok(listOut.includes("idle_5m"));

  const tempDir = mkdtempSync(join(tmpdir(), "koushi-mem-reg-test-"));
  try {
    const verifyJson = join(tempDir, "verify.json");
    const verifyMd = join(tempDir, "verify.md");
    const verifyOut = execFileSync(
      process.execPath,
      [cliPath, "--verify-synthetic", `--out-json=${verifyJson}`, `--out-md=${verifyMd}`],
      { encoding: "utf8" }
    );
    assert.ok(verifyOut.includes("macos_memory_synthetic_verify=ok"));
    const parsedVerify = JSON.parse(readFileSync(verifyJson, "utf8"));
    assert.equal(parsedVerify.ok, true);
    assert.ok(readFileSync(verifyMd, "utf8").startsWith(REGRESSION_GENERATED_MD_MARKER));

    // Write 3 plateau traces and calibrate via CLI
    const runPaths = [0, 2, 4].map((offset, idx) => {
      const p = join(tempDir, `run-${idx}.json`);
      writeFileSync(p, JSON.stringify(generateSyntheticTrace("plateau", { seedOffsetMiB: offset })), "utf8");
      return p;
    });
    const calJson = join(tempDir, "calibrated.json");
    execFileSync(
      process.execPath,
      [cliPath, "--calibrate", ...runPaths, `--out-json=${calJson}`],
      { encoding: "utf8" }
    );
    const calProfile = JSON.parse(readFileSync(calJson, "utf8"));
    assert.equal(calProfile.calibrated, true);
    assert.equal(calProfile.ready_for_gating, true);

    // Analyze a sustained_growth trace in gate mode -> must exit non-zero
    const growthPath = join(tempDir, "growth.json");
    writeFileSync(growthPath, JSON.stringify(generateSyntheticTrace("sustained_growth")), "utf8");
    let gateExitedNonZero = false;
    try {
      execFileSync(
        process.execPath,
        [cliPath, "--analyze", growthPath, "--mode=gate", `--thresholds=${calJson}`],
        { encoding: "utf8", stdio: "pipe" }
      );
    } catch (err) {
      gateExitedNonZero = err.status === 1;
    }
    assert.equal(gateExitedNonZero, true, "gate mode must exit 1 on sustained growth trace");

    // Refuse to overwrite hand-authored Markdown without generated marker
    const curatedMd = join(tempDir, "curated.md");
    writeFileSync(curatedMd, "# Hand-authored QA document\n", "utf8");
    let refusedOverwrite = false;
    try {
      execFileSync(
        process.execPath,
        [cliPath, "--analyze", runPaths[0], `--out-md=${curatedMd}`],
        { encoding: "utf8", stdio: "pipe" }
      );
    } catch (err) {
      refusedOverwrite = err.status !== 0 && /Refusing to overwrite/i.test(String(err.stderr ?? ""));
    }
    assert.equal(refusedOverwrite, true, "CLI must refuse to overwrite non-generated Markdown");

    // Verify generated artifacts never leak machine hostname or home directory
    const verifyText = readFileSync(verifyJson, "utf8") + readFileSync(verifyMd, "utf8");
    const host = hostname();
    const home = homedir();
    if (host && host.length >= 4) {
      assert.equal(verifyText.includes(host), false, "artifact must not contain host machine name");
    }
    if (home && home.length >= 4) {
      assert.equal(verifyText.includes(home), false, "artifact must not contain home directory path");
    }
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});

test("pure idle workload (activeSeconds=0) avoids duplicate warmup-boundary ticks while resolving on_completion", async () => {
  let nowMs = 1_700_000_000_000;
  const loopRes = await runCheckpointSamplingLoop({
    schedule: {
      warmupSeconds: 10,
      activeSeconds: 0,
      idleCheckpointsSeconds: [10, 60, 300],
      intervalSeconds: 10
    },
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase, checkpoint) => ({
      ok: true,
      sample: {
        timestamp_utc: new Date(nowMs).toISOString(),
        elapsed_s: elapsedS,
        phase,
        checkpoint: checkpoint ?? null,
        status: "available",
        aggregate: {
          status: "available",
          native: { status: "available", pids: [100], footprint_bytes: 120 * MIB },
          webcontent: { status: "available", pids: [101], footprint_bytes: 180 * MIB },
          gpu: { status: "available", pids: [102], footprint_bytes: 40 * MIB },
          networking: { status: "available", pids: [103], footprint_bytes: 20 * MIB },
          gpu_and_networking: { status: "available", footprint_bytes: 60 * MIB },
          overall: { status: "available", footprint_bytes: 330 * MIB }
        }
      }
    })
  });
  const atWarmupEnd = loopRes.samples.filter((s) => s.elapsed_s === 10);
  assert.equal(atWarmupEnd.length, 1, "must not duplicate sample at warmup boundary");
  const ck = extractCheckpoints(loopRes.samples, {
    warmup_seconds: 10,
    active_seconds: 0,
    interval_seconds: 10
  });
  assert.equal(ck.checkpoints.after_warmup.status, "available");
  assert.equal(ck.checkpoints.on_completion.status, "available");
  assert.equal(ck.checkpoints.idle_10s.status, "available");
  assert.equal(ck.checkpoints.idle_60s.status, "available");
  assert.equal(ck.checkpoints.idle_5m.status, "available");
  assert.equal(ck.missing_checkpoints.length, 0);
});

test("stopped_partial trace fails closed in analyzeMemoryTrace and is rejected by calibration", () => {
  const stoppedTrace = generateSyntheticTrace("plateau");
  stoppedTrace.metadata.status = "stopped_partial";
  stoppedTrace.metadata.stop_reason = "interrupted_by_signal";

  const analysis = analyzeMemoryTrace(stoppedTrace, { mode: "observe" });
  assert.equal(analysis.overall_trend, "missing_data");
  assert.equal(analysis.evaluation.verdict, "fail");
  assert.equal(analysis.evaluation.exit_code, 1);
  assert.ok(analysis.evaluation.failures.some((f) => f.metric === "run_status"));

  assert.throws(
    () =>
      calibrateThresholdsFromRuns([
        generateSyntheticTrace("plateau"),
        generateSyntheticTrace("plateau"),
        stoppedTrace
      ]),
    /incomplete|partial|missing/i
  );
});

test("CLI --list prints deterministic_steps for every workload and matches documented and emitted QA tokens", () => {
  const listOut = execFileSync(process.execPath, [cliPath, "--list"], { encoding: "utf8" });

  // Every workload's deterministic_steps must appear in --list output
  for (const w of listWorkloads()) {
    assert.ok(listOut.includes(w.id), `--list missing workload ${w.id}`);
    for (const step of w.deterministic_steps) {
      assert.ok(listOut.includes(step), `--list missing deterministic step "${step}" for workload ${w.id}`);
    }
  }

  // Parse "Closed QA tokens:" section from --list
  const tokenSectionMatch = listOut.match(/Closed QA tokens:\n([\s\S]*)$/);
  assert.ok(tokenSectionMatch, "--list must print a Closed QA tokens section");
  const listTokens = tokenSectionMatch[1]
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.startsWith("macos_memory_"));

  // Parse documented token list from docs/qa/macos-memory-regression.md
  const regressionDoc = readFileSync(join(repoRoot, "docs/qa/macos-memory-regression.md"), "utf8");
  const docSectionMatch = regressionDoc.match(/## Closed QA evidence tokens\n([\s\S]*?)(?:\n## |$)/);
  assert.ok(docSectionMatch, "docs/qa/macos-memory-regression.md must contain Closed QA evidence tokens section");
  const docTokens = [];
  for (const line of docSectionMatch[1].split("\n")) {
    const m = line.match(/^\s*-\s+`(macos_memory_[^`]+)`/);
    if (m) docTokens.push(m[1]);
  }

  assert.deepEqual(
    listTokens,
    docTokens,
    "--list Closed QA tokens must match docs/qa/macos-memory-regression.md exactly"
  );

  // Every token key and value emitted across all modes/branches must match documented specs
  assert.equal(
    typeof regressionLib.assertValidQaTokens,
    "function",
    "lib must export assertValidQaTokens to enforce closed QA token value specs"
  );
  assert.ok(
    Array.isArray(regressionLib.CLOSED_QA_TOKEN_SPECS),
    "lib must export CLOSED_QA_TOKEN_SPECS"
  );
  assert.deepEqual(
    regressionLib.CLOSED_QA_TOKEN_SPECS.map((s) => `${s.key}=${s.valueSpec}`),
    listTokens,
    "CLOSED_QA_TOKEN_SPECS must match --list Closed QA tokens exactly"
  );

  // Build independent allowed-value checkers from the documented token specs
  const knownWorkloadIds = new Set(listWorkloads().map((w) => w.id));
  const docSpecMap = new Map();
  const observedValuesByKey = new Map();
  for (const tokenSpec of docTokens) {
    const eqIdx = tokenSpec.indexOf("=");
    assert.ok(eqIdx > 0, `malformed documented token spec: ${tokenSpec}`);
    const key = tokenSpec.slice(0, eqIdx);
    const valueSpec = tokenSpec.slice(eqIdx + 1);
    let enumValues = null;
    let matcher;
    if (valueSpec === "<id>") {
      matcher = (v) => knownWorkloadIds.has(v);
    } else if (valueSpec === "<n>") {
      matcher = (v) => /^\d+$/.test(v);
    } else if (valueSpec === "<passed>/<total>") {
      matcher = (v) => /^\d+\/\d+$/.test(v);
    } else if (valueSpec === "cache_clears:<n>,process_restarts:<n>") {
      matcher = (v) => /^cache_clears:\d+,process_restarts:\d+$/.test(v);
    } else if (valueSpec.startsWith("<") && valueSpec.endsWith(">")) {
      enumValues = valueSpec.slice(1, -1).split("|");
      const allowedSet = new Set(enumValues);
      matcher = (v) => allowedSet.has(v);
    } else {
      enumValues = [valueSpec];
      matcher = (v) => v === valueSpec;
    }
    docSpecMap.set(key, { valueSpec, enumValues, matcher });
    observedValuesByKey.set(key, new Set());
  }

  const collectAndValidateTokens = (text) => {
    regressionLib.assertValidQaTokens(text);
    for (const rawLine of text.split("\n")) {
      const line = rawLine.trim();
      if (!line.startsWith("macos_memory_")) continue;
      const eqIdx = line.indexOf("=");
      assert.ok(eqIdx > 0, `malformed emitted token line: ${line}`);
      const key = line.slice(0, eqIdx);
      const value = line.slice(eqIdx + 1);
      const spec = docSpecMap.get(key);
      assert.ok(spec, `emitted token key ${key} missing from --list and docs`);
      assert.ok(
        spec.matcher(value),
        `emitted token ${key}=${value} does not satisfy documented spec ${key}=${spec.valueSpec}`
      );
      observedValuesByKey.get(key).add(value);
    }
  };

  const calibratedForTokens = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 2 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 4 })
  ]);

  // Exercise all emitted value branches across analyze/gate/observe/calibrate/synthetic_verify
  collectAndValidateTokens(formatQaTokens(analyzeMemoryTrace(generateSyntheticTrace("plateau"))));
  collectAndValidateTokens(
    formatQaTokens(
      analyzeMemoryTrace(generateSyntheticTrace("plateau"), {
        mode: "gate",
        thresholds: calibratedForTokens
      })
    )
  );
  collectAndValidateTokens(
    formatQaTokens(
      analyzeMemoryTrace(generateSyntheticTrace("threshold_breach"), {
        mode: "gate",
        thresholds: calibratedForTokens,
        cleanupOk: false
      })
    )
  );
  collectAndValidateTokens(
    formatQaTokens(analyzeMemoryTrace(generateSyntheticTrace("sustained_growth")))
  );
  collectAndValidateTokens(
    formatQaTokens(analyzeMemoryTrace(generateSyntheticTrace("missing_data_checkpoints")))
  );
  collectAndValidateTokens(
    formatQaTokens(analyzeMemoryTrace(generateSyntheticTrace("missing_data_partial")))
  );
  collectAndValidateTokens(runSyntheticVerificationSuite().tokens);

  const tempDir = mkdtempSync(join(tmpdir(), "koushi-mem-list-tokens-"));
  try {
    const cleanRunPaths = [0, 2, 4].map((offset, idx) => {
      const p = join(tempDir, `clean-run-${idx}.json`);
      writeFileSync(p, JSON.stringify(generateSyntheticTrace("plateau", { seedOffsetMiB: offset })), "utf8");
      return p;
    });
    const calibrateCleanOut = execFileSync(process.execPath, [cliPath, "--calibrate", ...cleanRunPaths], {
      encoding: "utf8"
    });
    collectAndValidateTokens(calibrateCleanOut);

    const noisyRunPaths = [0, 180, 400].map((offset, idx) => {
      const p = join(tempDir, `noisy-run-${idx}.json`);
      writeFileSync(p, JSON.stringify(generateSyntheticTrace("plateau", { seedOffsetMiB: offset })), "utf8");
      return p;
    });
    const calibrateNoisyOut = execFileSync(process.execPath, [cliPath, "--calibrate", ...noisyRunPaths], {
      encoding: "utf8"
    });
    collectAndValidateTokens(calibrateNoisyOut);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }

  for (const [key, spec] of docSpecMap.entries()) {
    const seen = observedValuesByKey.get(key);
    assert.ok(seen.size > 0, `documented token ${key} was never emitted by any code path`);
    if (spec.enumValues) {
      for (const expectedVal of spec.enumValues) {
        if (key === "macos_memory_synthetic_verify" && expectedVal === "fail") {
          // Built-in verification suite passes; verify fail value is accepted by validator separately.
          assert.doesNotThrow(() =>
            regressionLib.assertValidQaTokens("macos_memory_synthetic_verify=fail")
          );
          continue;
        }
        assert.ok(
          seen.has(expectedVal),
          `documented allowed value "${expectedVal}" for ${key}=${spec.valueSpec} was never emitted (saw: ${[...seen].join(", ")})`
        );
      }
    }
  }

  // Validator must reject drifted token values (e.g. 0|1 instead of ok|fail)
  assert.throws(
    () => regressionLib.assertValidQaTokens("macos_memory_cleanup=1"),
    /disallowed value/i
  );
  assert.throws(
    () => regressionLib.assertValidQaTokens("macos_memory_calibration_ready=fail"),
    /disallowed value/i
  );
  assert.throws(
    () => regressionLib.assertValidQaTokens("macos_memory_synthetic_verify=0"),
    /disallowed value/i
  );

  // docs/agents/qa-lanes.md must match the FULL token set including allowed values (not keys only)
  const qaLanesDoc = readFileSync(join(repoRoot, "docs/agents/qa-lanes.md"), "utf8");
  const lanesSectionMatch = qaLanesDoc.match(/## macOS desktop memory regression lane\n([\s\S]*)$/);
  assert.ok(lanesSectionMatch, "docs/agents/qa-lanes.md must contain macOS memory regression section");
  const lanesBulletMatch = lanesSectionMatch[1].match(
    /- \*\*Closed evidence tokens:\*\*([\s\S]*?)(?:\n- |\n## |$)/
  );
  assert.ok(lanesBulletMatch, "docs/agents/qa-lanes.md must contain Closed evidence tokens bullet");
  const lanesTokens = [...lanesBulletMatch[1].matchAll(/`(macos_memory_[^`]+)`/g)].map((m) => m[1]);
  assert.deepEqual(
    lanesTokens,
    listTokens,
    "docs/agents/qa-lanes.md Closed evidence tokens (including allowed values) must match --list and docs/qa/macos-memory-regression.md exactly"
  );
});

test("smoke workload procedure honestly describes pure-idle observation with no synthetic pulse", () => {
  const smoke = getWorkloadDefinition("smoke");
  assert.equal(
    smoke.deterministic_steps.some((step) => /pulse/i.test(step)),
    false,
    "smoke workload must not claim an unimplemented synthetic pulse step"
  );
  assert.ok(
    smoke.deterministic_steps.some((step) => /pure_idle/i.test(step)),
    "smoke workload must explicitly describe pure-idle observation"
  );
});

test("gate mode fails closed on missing ready_for_gating, mixed-workload calibration, and workload mismatch", () => {
  const plateauSmoke = analyzeMemoryTrace(generateSyntheticTrace("plateau", { workload: "smoke" }));
  const plateauIdle = analyzeMemoryTrace(generateSyntheticTrace("plateau", { workload: "idle" }));

  // (a) Missing or non-boolean-true ready_for_gating must be rejected in gate mode
  const calibratedSmoke = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 2 }),
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 4 })
  ]);

  const missingReady = { ...calibratedSmoke };
  delete missingReady.ready_for_gating;
  assert.throws(
    () => evaluateThresholds(plateauSmoke, missingReady, { mode: "gate" }),
    /ready_for_gating/i
  );

  const nullReady = { ...calibratedSmoke, ready_for_gating: null };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, nullReady, { mode: "gate" }),
    /ready_for_gating/i
  );

  const stringReady = { ...calibratedSmoke, ready_for_gating: "true" };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, stringReady, { mode: "gate" }),
    /ready_for_gating/i
  );

  // (b) Calibration must refuse mixed-workload trace sets
  assert.throws(
    () =>
      calibrateThresholdsFromRuns([
        generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 0 }),
        generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 2 }),
        generateSyntheticTrace("plateau", { workload: "idle", seedOffsetMiB: 4 })
      ]),
    /single workload|mixed/i
  );

  // (b) Gate mode must reject an analyzed workload not listed in profile.workloads
  assert.throws(
    () => evaluateThresholds(plateauIdle, calibratedSmoke, { mode: "gate" }),
    /workload/i
  );

  // Gate mode must also fail closed when profile.workloads is missing or empty
  const missingWorkloads = { ...calibratedSmoke };
  delete missingWorkloads.workloads;
  assert.throws(
    () => evaluateThresholds(plateauSmoke, missingWorkloads, { mode: "gate" }),
    /workload/i
  );

  const emptyWorkloads = { ...calibratedSmoke, workloads: [] };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, emptyWorkloads, { mode: "gate" }),
    /workload/i
  );
});

test("gate mode rejects profiles without finite ceilings and --allow-uncalibrated waives only calibrated:true", () => {
  const plateauSmoke = analyzeMemoryTrace(generateSyntheticTrace("plateau", { workload: "smoke" }));
  const plateauIdle = analyzeMemoryTrace(generateSyntheticTrace("plateau", { workload: "idle" }));

  // Real calibration output still gates cleanly
  const calibratedSmoke = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 2 }),
    generateSyntheticTrace("plateau", { workload: "smoke", seedOffsetMiB: 4 })
  ]);
  const realGateEval = evaluateThresholds(plateauSmoke, calibratedSmoke, { mode: "gate" });
  assert.equal(realGateEval.verdict, "pass");
  assert.equal(realGateEval.exit_code, 0);

  // Finding 1: Handwritten profile with calibrated:true, ready_for_gating:true, workloads:["smoke"]
  // but no thresholds object (or empty/non-finite thresholds) must fail closed.
  const noThresholds = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    calibrated: true,
    ready_for_gating: true,
    workloads: ["smoke"]
  };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, noThresholds, { mode: "gate" }),
    /threshold|ceiling/i
  );

  const emptyThresholds = { ...noThresholds, thresholds: {} };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, emptyThresholds, { mode: "gate" }),
    /threshold|ceiling/i
  );

  const nonFiniteThresholds = {
    ...noThresholds,
    thresholds: {
      overall_footprint_iosurface_once_mib: "800",
      native_footprint_mib: null,
      webcontent_footprint_mib: Number.NaN,
      gpu_and_networking_footprint_mib: 0
    }
  };
  assert.throws(
    () => evaluateThresholds(plateauSmoke, nonFiniteThresholds, { mode: "gate" }),
    /threshold|ceiling/i
  );

  // Finding 4: --allow-uncalibrated waives calibrated:true only; ready_for_gating, non-empty
  // workloads, workload membership, and finite ceilings are still enforced.
  const validSyntheticUncalibrated = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    calibrated: false,
    ready_for_gating: true,
    workloads: ["smoke"],
    thresholds: {
      overall_footprint_iosurface_once_mib: 800,
      sustained_growth_mib_per_hour: 5
    }
  };
  const allowedEval = evaluateThresholds(plateauSmoke, validSyntheticUncalibrated, {
    mode: "gate",
    allowUncalibrated: true
  });
  assert.equal(allowedEval.verdict, "pass");

  assert.throws(
    () =>
      evaluateThresholds(
        plateauSmoke,
        { ...validSyntheticUncalibrated, ready_for_gating: false },
        { mode: "gate", allowUncalibrated: true }
      ),
    /ready_for_gating/i
  );

  const uncalMissingReady = { ...validSyntheticUncalibrated };
  delete uncalMissingReady.ready_for_gating;
  assert.throws(
    () => evaluateThresholds(plateauSmoke, uncalMissingReady, { mode: "gate", allowUncalibrated: true }),
    /ready_for_gating/i
  );

  const uncalMissingWorkloads = { ...validSyntheticUncalibrated };
  delete uncalMissingWorkloads.workloads;
  assert.throws(
    () =>
      evaluateThresholds(plateauSmoke, uncalMissingWorkloads, {
        mode: "gate",
        allowUncalibrated: true
      }),
    /workload/i
  );

  assert.throws(
    () =>
      evaluateThresholds(
        plateauSmoke,
        { ...validSyntheticUncalibrated, workloads: [] },
        { mode: "gate", allowUncalibrated: true }
      ),
    /workload/i
  );

  assert.throws(
    () =>
      evaluateThresholds(plateauIdle, validSyntheticUncalibrated, {
        mode: "gate",
        allowUncalibrated: true
      }),
    /workload/i
  );

  const uncalNoThresholds = { ...validSyntheticUncalibrated };
  delete uncalNoThresholds.thresholds;
  assert.throws(
    () =>
      evaluateThresholds(plateauSmoke, uncalNoThresholds, {
        mode: "gate",
        allowUncalibrated: true
      }),
    /threshold|ceiling/i
  );
});
