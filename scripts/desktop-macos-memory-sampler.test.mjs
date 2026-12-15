import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  MIB,
  SAMPLER_SCHEMA_VERSION,
  aggregateSampleProcesses,
  assertPrivateDataFree,
  attributeAppProcesses,
  computeRunSummary,
  formatBaselineMarkdown,
  parseFootprintJson,
  parseHeapSummary,
  parseLaunchctlProcinfo,
  parseMacSizeToBytes,
  parsePsTable,
  parseVmmapIoSurfaceSharing,
  parseVmmapSummary
} from "./lib/macos-memory-parser.mjs";
import { parseCliArgs } from "./desktop-macos-memory-sampler.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const samplerScript = join(repoRoot, "scripts", "desktop-macos-memory-sampler.mjs");

test("parseMacSizeToBytes parses macOS vmmap/heap/footprint units and rejects invalid input", () => {
  assert.equal(parseMacSizeToBytes("0K"), 0);
  assert.equal(parseMacSizeToBytes("4096K"), 4 * MIB);
  assert.equal(parseMacSizeToBytes("719.0M"), 719 * MIB);
  assert.equal(parseMacSizeToBytes("3.0G"), 3 * 1024 * MIB);
  assert.equal(parseMacSizeToBytes("167.5 MiB"), Math.round(167.5 * MIB));
  assert.equal(parseMacSizeToBytes("175,112,192"), 175_112_192);
  assert.equal(parseMacSizeToBytes("128B"), 128);
  assert.equal(parseMacSizeToBytes("-"), null);
  assert.equal(parseMacSizeToBytes(""), null);
  assert.equal(parseMacSizeToBytes("unavailable"), null);
  assert.equal(parseMacSizeToBytes(-5), null);
});

test("parseVmmapSummary parses classic 6-column macOS layout including empty large/realloc and graphics", () => {
  const sample = `
Process:         koushi-desktop [4100]
Physical footprint:         719.0M
Physical footprint (peak):  3.0G

                                VIRTUAL RESIDENT    DIRTY  SWAPPED
REGION TYPE                      COUNT   VIRTUAL  RESIDENT     DIRTY   SWAPPED
===========                      =====   =======  ========     =====   =======
MALLOC_TINY                         12     12.0M      8.0M      8.0M      0K
MALLOC_LARGE                        14    128.0M     96.0M     96.0M      0K
MALLOC_LARGE (empty)                18    512.0M    120.0M    150.0M    200.0M
MALLOC_REALLOC                       6    100.0M     40.0M     49.0M     20.0M
IOSurface                           20    256.0M    128.0M    100.0M     28.0M
CoreAnimation                        8     64.0M     32.0M     30.0M      2.0M
IOAccelerator                        4     32.0M     16.0M     16.0M      0K
WebKit Malloc                       10    120.0M     90.0M     80.0M     10.0M
===========                      =====   =======  ========     =====   =======
TOTAL                               92   1224.0M    530.0M    529.0M    260.0M
`;

  const parsed = parseVmmapSummary(sample);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.physical_footprint_bytes, 719 * MIB);
  assert.equal(parsed.physical_footprint_peak_bytes, 3 * 1024 * MIB);
  assert.equal(parsed.dirty_bytes, 529 * MIB);
  assert.equal(parsed.swapped_bytes, 260 * MIB);
  assert.equal(parsed.dirty_plus_swapped_bytes, 789 * MIB);

  // 150 + 200 (MALLOC_LARGE (empty)) + 49 + 20 (MALLOC_REALLOC) = 419 MiB
  assert.equal(parsed.empty_large_realloc_dirty_bytes, 199 * MIB);
  assert.equal(parsed.empty_large_realloc_swapped_bytes, 220 * MIB);
  assert.equal(parsed.empty_large_realloc_dirty_plus_swapped_bytes, 419 * MIB);
  assert.equal(parsed.empty_large_realloc_region_present, true);

  // Graphics: IOSurface (100+28=128) + CoreAnimation (30+2=32) + IOAccelerator (16) = 176 MiB
  assert.equal(parsed.iosurface_bytes, 128 * MIB);
  assert.equal(parsed.other_graphics_bytes, 48 * MIB);
  assert.equal(parsed.graphics_total_bytes, 176 * MIB);
  assert.equal(parsed.non_graphics_footprint_bytes, (719 - 176) * MIB);
  assert.equal(parsed.webkit_malloc_bytes, 90 * MIB);
});

test("parseVmmapSummary parses modern macOS 14/15 layout with blank sparse cells on non-malloc rows", () => {
  const sample = `
Physical footprint:         1506.0M
Physical footprint (peak):  1820.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED ALLOCATION      BYTES DIRTY+SWAP          REGION
REGION TYPE                        SIZE     SIZE     SIZE     SIZE      COUNT  ALLOCATED  FRAG SIZE  % FRAG   COUNT
===========                     ======= ========    =====  ======= ==========  =========  =========  ======  ======
IOSurface                       1200.0M  1000.0M  1000.0M     0K                                                  48
CoreAnimation                    200.0M   185.0M   180.0M     5.0M                                                12
CG backing stores                100.0M   100.0M   100.0M     0K                                                   4
Image IO                          16.0M    10.0M     8.0M     2.0M                                                 2
WebKit Malloc                    240.0M   180.0M   160.0M    20.0M     120000     150.0M      30.0M     16%       22
MALLOC_LARGE (empty)              32.0M    16.0M    12.0M     4.0M                                                 2
===========                     ======= ========    =====  ======= ==========  =========  =========  ======  ======
TOTAL                           1788.0M  1491.0M  1460.0M    31.0M     120000     150.0M      30.0M     16%       90
TOTAL, minus reserved VM space  1716.0M  1491.0M  1460.0M    31.0M     120000     150.0M      30.0M     16%       90
`;

  const parsed = parseVmmapSummary(sample);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.physical_footprint_bytes, 1506 * MIB);
  assert.equal(parsed.physical_footprint_peak_bytes, 1820 * MIB);
  // Graphics = IOSurface (1000) + CoreAnimation (185) + CG backing stores (100) + Image IO (10) = 1295 MiB
  assert.equal(parsed.iosurface_bytes, 1000 * MIB);
  assert.equal(parsed.other_graphics_bytes, 295 * MIB);
  assert.equal(parsed.graphics_total_bytes, 1295 * MIB);
  // Non-graphics WebContent = 1506 - 1295 = 211 MiB
  assert.equal(parsed.non_graphics_footprint_bytes, 211 * MIB);
  assert.equal(parsed.webkit_malloc_bytes, 180 * MIB);
  assert.equal(parsed.empty_large_realloc_dirty_plus_swapped_bytes, 16 * MIB);
});

test("parseVmmapIoSurfaceSharing splits shared SM=SHM from private SM=PRV IOSurface bytes", () => {
  const fullVmmap = `
==== Writable regions for process 5100
REGION TYPE                    START - END         [ VSIZE  RSDNT  DIRTY  SWAP] PRT/MAX SHRMOD PURGE    REGION DETAIL
IOSurface                    140000000-144000000   [  64.0M  64.0M  60.0M   4.0M] rw-/rw- SM=SHM
IOSurface                    144000000-146000000   [  32.0M  32.0M  32.0M    0K] rw-/rw- SM=S/A
IOSurface                    146000000-147000000   [  16.0M  16.0M  12.0M   0K] rw-/rw- SM=PRV
MALLOC_LARGE                 150000000-151000000   [  16.0M  16.0M  16.0M   0K] rw-/rw- SM=PRV
`;

  const parsed = parseVmmapIoSurfaceSharing(fullVmmap);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.shared_bytes, (60 + 4 + 32) * MIB);
  assert.equal(parsed.private_bytes, 12 * MIB);
  assert.equal(parsed.shared_region_count, 2);
  assert.equal(parsed.private_region_count, 1);
});

test("parseHeapSummary extracts live heap bytes from TOTAL or header line and fails cleanly when unavailable", () => {
  const totalFormat = `
Process 4100: 512345 nodes malloced for 171008 KB
    COUNT      BYTES       AVG   CLASS_NAME
   ======  =========  ========   ==========
   TOTAL      512345 175112192     341.8  100.0%
`;
  const parsedTotal = parseHeapSummary(totalFormat);
  assert.equal(parsedTotal.status, "available");
  assert.equal(parsedTotal.live_heap_bytes, 175_112_192);
  assert.equal(parsedTotal.live_allocation_count, 512_345);

  const headerOnly = `Process 4100: 1000 nodes malloced for 167.0 MB`;
  const parsedHeader = parseHeapSummary(headerOnly);
  assert.equal(parsedHeader.status, "available");
  assert.equal(parsedHeader.live_heap_bytes, 167 * MIB);

  const denied = `heap[999]: [fatal] cannot examine process 4100 (hardened runtime)`;
  const parsedDenied = parseHeapSummary(denied);
  assert.equal(parsedDenied.status, "failed");
  assert.equal(parsedDenied.live_heap_bytes, null);
});

test("parseFootprintJson extracts multi-PID deduplicated footprint and per-PID peak/categories", () => {
  const jsonText = JSON.stringify({
    footprint: 900 * MIB,
    processes: [
      {
        pid: 4100,
        footprint: 250 * MIB,
        footprint_peak: 310 * MIB,
        categories: {
          MALLOC_LARGE: { dirty: 100 * MIB, swapped: 20 * MIB },
          IOSurface: { dirty: 10 * MIB, swapped: 0 }
        }
      },
      {
        pid: 4101,
        footprint: 600 * MIB,
        footprint_peak: 700 * MIB,
        categories: {
          IOSurface: { dirty: 400 * MIB, swapped: 0 },
          CoreAnimation: { dirty: 50 * MIB, swapped: 0 }
        }
      },
      {
        pid: 9999,
        footprint: 999 * MIB
      }
    ]
  });

  const parsed = parseFootprintJson(jsonText, [4100, 4101]);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.aggregate_footprint_bytes, 900 * MIB);
  assert.equal(parsed.processes_by_pid.size, 2);
  assert.equal(parsed.processes_by_pid.has(9999), false);
  assert.equal(parsed.processes_by_pid.get(4101).iosurface_bytes, 400 * MIB);
  assert.equal(parsed.processes_by_pid.get(4101).other_graphics_bytes, 50 * MIB);
});

test("attributeAppProcesses links launchd-parented WebKit helpers via procinfo and skips unattributed Safari helpers", () => {
  const psOutput = `
  4100     1 /Applications/Koushi.app/Contents/MacOS/koushi-desktop
  4201     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent
  4202     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU
  4203     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking
  9001     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent
`;
  const psRows = parsePsTable(psOutput);
  const procinfoByPid = new Map([
    [
      4201,
      parseLaunchctlProcinfo(`
        domain = pid/4100
        responsible pid = 4100
        responsible path = /Applications/Koushi.app/Contents/MacOS/koushi-desktop
      `)
    ],
    [
      4202,
      parseLaunchctlProcinfo(`
        responsible pid = 4100
      `)
    ],
    [
      4203,
      parseLaunchctlProcinfo(`
        domain = pid/4100
      `)
    ],
    [
      9001,
      parseLaunchctlProcinfo(`
        responsible pid = 8888
      `)
    ]
  ]);

  const result = attributeAppProcesses({ psRows, procinfoByPid });
  assert.equal(result.ok, true);
  assert.equal(result.native_pid, 4100);
  assert.deepEqual(
    result.processes.map((p) => [p.role, p.pid, p.attribution]),
    [
      ["native", 4100, "auto_single_match"],
      ["webcontent", 4201, "launchctl_procinfo"],
      ["gpu", 4202, "launchctl_procinfo"],
      ["networking", 4203, "launchctl_procinfo"]
    ]
  );
  // Safari helper 9001 was explicitly skipped, not guessed.
  assert.equal(result.processes.some((p) => p.pid === 9001), false);
  assert.ok(result.warnings.some((w) => w.includes("Skipped 1 unattributed WebKit helper")));
});

test("aggregateSampleProcesses avoids double-counting shared IOSurface across WebContent and GPU", () => {
  // Synthetic scenario:
  // - Native: 200 MiB (0 IOSurface)
  // - WebContent: 500 MiB total, including 300 MiB IOSurface + 50 MiB CoreAnimation -> 150 MiB non-graphics
  // - GPU: 340 MiB total, including the SAME 300 MiB shared IOSurface -> 40 MiB non-IOSurface
  // - Networking: 30 MiB (0 IOSurface)
  // Raw sum = 200 + 500 + 340 + 30 = 1070 MiB (double-counts 300 MiB IOSurface!)
  // Single-charge overall MUST be 770 MiB (300 MiB overlap deducted).
  const baseProcs = [
    {
      role: "native",
      pid: 100,
      attribution: "cli_override",
      footprint_bytes: 200 * MIB,
      footprint_peak_bytes: 260 * MIB,
      dirty_bytes: 180 * MIB,
      swapped_bytes: 20 * MIB,
      dirty_plus_swapped_bytes: 200 * MIB,
      live_heap_bytes: 90 * MIB,
      live_allocation_count: 10000,
      empty_large_realloc_dirty_bytes: 10 * MIB,
      empty_large_realloc_swapped_bytes: 5 * MIB,
      empty_large_realloc_dirty_plus_swapped_bytes: 15 * MIB,
      all_empty_malloc_dirty_plus_swapped_bytes: 20 * MIB,
      iosurface_bytes: 0,
      other_graphics_bytes: 0,
      graphics_total_bytes: 0,
      non_graphics_footprint_bytes: 200 * MIB,
      webkit_malloc_bytes: 0,
      iosurface_sharing: { status: "unavailable" }
    },
    {
      role: "webcontent",
      pid: 101,
      attribution: "launchctl_procinfo",
      footprint_bytes: 500 * MIB,
      footprint_peak_bytes: 540 * MIB,
      dirty_bytes: 490 * MIB,
      swapped_bytes: 10 * MIB,
      dirty_plus_swapped_bytes: 500 * MIB,
      iosurface_bytes: 300 * MIB,
      other_graphics_bytes: 50 * MIB,
      graphics_total_bytes: 350 * MIB,
      non_graphics_footprint_bytes: 150 * MIB,
      webkit_malloc_bytes: 120 * MIB,
      iosurface_sharing: { status: "unavailable" }
    },
    {
      role: "gpu",
      pid: 102,
      attribution: "launchctl_procinfo",
      footprint_bytes: 340 * MIB,
      footprint_peak_bytes: 350 * MIB,
      dirty_bytes: 340 * MIB,
      swapped_bytes: 0,
      dirty_plus_swapped_bytes: 340 * MIB,
      iosurface_bytes: 300 * MIB,
      other_graphics_bytes: 10 * MIB,
      graphics_total_bytes: 310 * MIB,
      non_graphics_footprint_bytes: 30 * MIB,
      webkit_malloc_bytes: 0,
      iosurface_sharing: { status: "unavailable" }
    },
    {
      role: "networking",
      pid: 103,
      attribution: "launchctl_procinfo",
      footprint_bytes: 30 * MIB,
      footprint_peak_bytes: 35 * MIB,
      dirty_bytes: 30 * MIB,
      swapped_bytes: 0,
      dirty_plus_swapped_bytes: 30 * MIB,
      iosurface_bytes: 0,
      other_graphics_bytes: 0,
      graphics_total_bytes: 0,
      non_graphics_footprint_bytes: 30 * MIB,
      webkit_malloc_bytes: 0,
      iosurface_sharing: { status: "unavailable" }
    }
  ];

  // 1. vmmap --summary single-charge bound
  const summaryAgg = aggregateSampleProcesses(baseProcs, null);
  assert.equal(summaryAgg.webcontent.footprint_bytes, 500 * MIB);
  assert.equal(summaryAgg.webcontent.graphics_total_bytes, 350 * MIB);
  assert.equal(summaryAgg.webcontent.non_graphics_footprint_bytes, 150 * MIB);
  assert.equal(summaryAgg.gpu_and_networking.footprint_bytes, 370 * MIB);
  assert.equal(summaryAgg.gpu_and_networking.non_iosurface_footprint_bytes, 70 * MIB);
  assert.equal(summaryAgg.overall.raw_sum_footprint_bytes, 1070 * MIB);
  assert.equal(summaryAgg.overall.iosurface_overlap_deducted_bytes, 300 * MIB);
  assert.equal(summaryAgg.overall.iosurface_charged_once_bytes, 300 * MIB);
  assert.equal(summaryAgg.overall.footprint_bytes, 770 * MIB);
  assert.equal(summaryAgg.overall.iosurface_dedup_method, "vmmap_summary_single_charge_bound");

  // 2. vmmap sharing-mode (private IOSurface preserved per process, shared charged once)
  const shmProcs = baseProcs.map((p) => {
    if (p.role === "webcontent") {
      return {
        ...p,
        iosurface_sharing: { status: "available", shared_bytes: 280 * MIB, private_bytes: 20 * MIB }
      };
    }
    if (p.role === "gpu") {
      return {
        ...p,
        iosurface_sharing: { status: "available", shared_bytes: 280 * MIB, private_bytes: 20 * MIB }
      };
    }
    return {
      ...p,
      iosurface_sharing: { status: "available", shared_bytes: 0, private_bytes: 0 }
    };
  });
  const shmAgg = aggregateSampleProcesses(shmProcs, null);
  assert.equal(shmAgg.overall.iosurface_dedup_method, "vmmap_shm_single_charge");
  assert.equal(shmAgg.overall.iosurface_overlap_deducted_bytes, 280 * MIB);
  // 280 shared once + 20 webcontent private + 20 gpu private = 320 MiB total IOSurface
  assert.equal(shmAgg.overall.iosurface_charged_once_bytes, 320 * MIB);
  assert.equal(shmAgg.overall.footprint_bytes, (1070 - 280) * MIB);

  // 3. footprint multi-PID kernel VM-object dedup overrides estimate when all PIDs are covered
  const fpAgg = aggregateSampleProcesses(baseProcs, {
    status: "available",
    aggregate_footprint_bytes: 790 * MIB,
    processes_by_pid: new Map([
      [100, { pid: 100 }],
      [101, { pid: 101 }],
      [102, { pid: 102 }],
      [103, { pid: 103 }]
    ])
  });
  assert.equal(fpAgg.overall.iosurface_dedup_method, "footprint_vm_object_dedup");
  assert.equal(fpAgg.overall.footprint_bytes, 790 * MIB);
  assert.equal(fpAgg.overall.iosurface_overlap_deducted_bytes, 280 * MIB);

  // 4. Partial footprint coverage (e.g. only native PID inspected) must NOT override
  //    all-process overall; fall back to vmmap single-charge bound instead.
  const partialFpAgg = aggregateSampleProcesses(baseProcs, {
    status: "available",
    aggregate_footprint_bytes: 200 * MIB,
    processes_by_pid: new Map([[100, { pid: 100 }]])
  });
  assert.equal(partialFpAgg.overall.iosurface_dedup_method, "vmmap_summary_single_charge_bound");
  assert.equal(partialFpAgg.overall.footprint_bytes, 770 * MIB);
  assert.equal(partialFpAgg.overall.iosurface_overlap_deducted_bytes, 300 * MIB);
});

test("computeRunSummary excludes warm-up from steady-state/OLS slope and derives MiB/hour accurately", () => {
  // Warm-up spike at t=0..240s (up to 400 MiB), followed by 1800s (0.5h) idle
  // growing linearly at exactly +10 MiB/hour (200 MiB -> 205 MiB over 0.5 h).
  const makeSample = (elapsed_s, phase, nativeMiB, webContentPid = 200) => ({
    timestamp_utc: "2026-12-15T00:00:00.000Z",
    elapsed_s,
    phase,
    warnings: [],
    aggregate: {
      native: {
        status: "available",
        pids: [100],
        footprint_bytes: Math.round(nativeMiB * MIB),
        footprint_peak_bytes: 450 * MIB,
        live_heap_bytes: Math.round((nativeMiB * 0.5) * MIB),
        dirty_plus_swapped_bytes: Math.round(nativeMiB * MIB),
        empty_large_realloc_dirty_plus_swapped_bytes: 12 * MIB
      },
      webcontent: {
        status: "available",
        pids: [webContentPid],
        footprint_bytes: 250 * MIB,
        footprint_peak_bytes: 260 * MIB,
        graphics_total_bytes: 100 * MIB,
        iosurface_bytes: 80 * MIB,
        non_graphics_footprint_bytes: 150 * MIB
      },
      gpu: { status: "available", pids: [300] },
      networking: { status: "available", pids: [400] },
      gpu_and_networking: {
        status: "available",
        footprint_bytes: 120 * MIB,
        non_iosurface_footprint_bytes: 40 * MIB
      },
      overall: {
        footprint_bytes: Math.round((nativeMiB + 290) * MIB),
        raw_sum_footprint_bytes: Math.round((nativeMiB + 370) * MIB),
        iosurface_overlap_deducted_bytes: 80 * MIB,
        iosurface_dedup_method: "vmmap_summary_single_charge_bound"
      }
    }
  });

  const samples = [
    makeSample(0, "warmup", 400),
    makeSample(120, "warmup", 350),
    makeSample(300, "idle", 200),
    makeSample(600, "idle", 200 + 10 / 12),
    makeSample(900, "idle", 200 + 20 / 12),
    makeSample(1200, "idle", 200 + 30 / 12, 201), // simulated WebContent helper restart
    makeSample(1500, "idle", 200 + 40 / 12, 201),
    makeSample(1800, "idle", 200 + 50 / 12, 201),
    makeSample(2100, "idle", 205, 201)
  ];

  const summary = computeRunSummary(samples, {
    warmup_seconds: 300,
    idle_seconds: 1800,
    interval_seconds: 300
  });

  assert.equal(summary.counts.total_samples, 9);
  assert.equal(summary.counts.warmup_samples, 2);
  assert.equal(summary.counts.idle_samples, 7);
  assert.equal(summary.counts.observed_idle_duration_seconds, 1800);
  assert.equal(summary.pid_changes_by_role.webcontent, 1);
  assert.equal(summary.pid_changes_by_role.native, 0);

  const native = summary.metrics.native_footprint;
  // Warm-up 400 MiB is reflected in run_observed_peak_bytes, NOT in idle_max_bytes
  assert.equal(native.run_observed_peak_bytes, 400 * MIB);
  assert.equal(native.os_reported_peak_bytes, 450 * MIB);
  assert.equal(native.idle_start_bytes, 200 * MIB);
  assert.equal(native.idle_end_bytes, 205 * MIB);
  assert.equal(native.idle_max_bytes, 205 * MIB);
  assert.ok(Math.abs(native.growth_ols_mib_per_hour - 10) < 0.01);
  assert.equal(native.growth_ols_r_squared, 1);
  assert.ok(Math.abs(native.growth_endpoint_mib_per_hour - 10) < 0.01);

  // Constant WebContent series must have 0 slope and null R^2 (no NaN)
  const wc = summary.metrics.webcontent_footprint;
  assert.equal(wc.growth_ols_mib_per_hour, 0);
  assert.equal(wc.growth_ols_r_squared, null);
});

test("assertPrivateDataFree rejects paths, Matrix IDs, tokens, and external URLs", () => {
  assert.doesNotThrow(() =>
    assertPrivateDataFree({
      fixture: "synthetic-idle-room",
      server: "tuwunel",
      url: "http://127.0.0.1:8008",
      status: "completed"
    })
  );

  const syntheticToken = ["syt", "syntheticTokenValue123456"].join("_");
  for (const bad of [
    { path: "/Users/synthetic-user/koushi" },
    { path: "/home/synthetic-user/work" },
    { user: "@member1:example.invalid" },
    { room: "!synthetic123456:example.invalid" },
    { event: "$SyntheticEventId0123456789" },
    { token: syntheticToken },
    { url: "https://homeserver.example.test/_matrix/client/v3/sync" }
  ]) {
    assert.throws(() => assertPrivateDataFree(bad), /Private-data guard rejected/);
  }
});

test("parseCliArgs rejects external server names and accepts synthetic local servers", () => {
  const ok = parseCliArgs([
    "--server=tuwunel",
    "--fixture=synthetic-3000-rows",
    "--warmup-seconds=60",
    "--idle-seconds=300",
    "--interval-seconds=30",
    "--pid=1234",
    "--webcontent-pid=2001,2002"
  ]);
  assert.equal(ok.server, "tuwunel");
  assert.equal(ok.fixture, "synthetic-3000-rows");
  assert.equal(ok.pid, 1234);
  assert.deepEqual(ok.webcontentPids, [2001, 2002]);

  assert.throws(
    () => parseCliArgs(["--server=homeserver.example.invalid"]),
    /disposable local\/dummy servers only/
  );
  assert.throws(() => parseCliArgs(["--fixture=@member1:example.invalid"]), /synthetic token/);
});

test("CLI --help, --list, --render-md, and honest non-macOS refusal", () => {
  const listOut = execFileSync(process.execPath, [samplerScript, "--list"], {
    encoding: "utf8",
    timeout: 15_000
  });
  assert.match(listOut, /native\.footprint_bytes/);
  assert.match(listOut, /overall\.footprint_bytes \(IOSurface charged once only\)/);

  // Round-trip --render-md with a synthetic aggregate fixture (zero real data)
  const dir = mkdtempSync(join(tmpdir(), "koushi-mem-sampler-test-"));
  try {
    const fixtureJsonPath = join(dir, "synthetic-record.json");
    const outMdPath = join(dir, "synthetic-record.md");
    const syntheticRecord = {
      schema_version: SAMPLER_SCHEMA_VERSION,
      metadata: {
        status: "synthetic_unit_test",
        git_sha: "000000000000",
        app_version: "0.0.0-test",
        os: "darwin",
        arch: "arm64",
        os_version: "15.0",
        fixture: "synthetic-unit-fixture",
        server: "dummy",
        webkit_memory_cache_clear_15m: "enabled",
        window_size: "1280x820",
        display_scale: 2
      },
      summary: computeRunSummary([], {
        warmup_seconds: 300,
        idle_seconds: 1800,
        interval_seconds: 60
      }),
      samples: []
    };
    writeFileSync(fixtureJsonPath, JSON.stringify(syntheticRecord, null, 2), "utf8");
    execFileSync(
      process.execPath,
      [samplerScript, "--render-md", fixtureJsonPath, "--out-md", outMdPath],
      { encoding: "utf8", timeout: 15_000 }
    );
    const md = readFileSync(outMdPath, "utf8");
    assert.match(md, /# macOS Desktop Memory Baseline Record/);
    assert.match(md, /WebKit 15-minute memory cache clear \(#2479\):.*`enabled`/);
    assert.match(md, /Window size \/ display scale:.*`1280x820` \/ `2`/);
    assert.match(md, /Overall \(IOSurface charged once\)/);
    assert.match(md, /unavailable/);
    assert.equal(formatBaselineMarkdown(syntheticRecord), md);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }

  // On non-macOS hosts, --check-tools and --one-shot must refuse honestly without fabricating numbers
  if (process.platform !== "darwin") {
    let checkExit = 0;
    let checkStdout = "";
    try {
      checkStdout = execFileSync(process.execPath, [samplerScript, "--check-tools", "--json"], {
        encoding: "utf8",
        timeout: 15_000
      });
    } catch (err) {
      checkExit = err.status;
      checkStdout = String(err.stdout ?? "");
    }
    assert.equal(checkExit, 2);
    const parsedCheck = JSON.parse(checkStdout);
    assert.equal(parsedCheck.ok, false);
    assert.equal(parsedCheck.macos_required, true);
    assert.match(parsedCheck.note, /No numbers collected/);

    let oneShotExit = 0;
    let oneShotStdout = "";
    try {
      oneShotStdout = execFileSync(process.execPath, [samplerScript, "--one-shot", "--json"], {
        encoding: "utf8",
        timeout: 15_000
      });
    } catch (err) {
      oneShotExit = err.status;
      oneShotStdout = String(err.stdout ?? "");
    }
    assert.equal(oneShotExit, 2);
    const parsedOneShot = JSON.parse(oneShotStdout);
    assert.equal(parsedOneShot.status, "not_macos_no_measurements");
  }
});
