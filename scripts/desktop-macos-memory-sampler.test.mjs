import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  GENERATED_MD_MARKER,
  MIB,
  SAMPLER_SCHEMA_VERSION,
  aggregateSampleProcesses,
  assertPrivateDataFree,
  attributeAppProcesses,
  classifyProcessRole,
  computeRunSummary,
  evaluateRunOutcome,
  formatBaselineMarkdown,
  mergeProcessProbeMetrics,
  parseFootprintJson,
  parseHeapSummary,
  parseLaunchctlProcinfo,
  parseMacSizeToBytes,
  parsePsArgsTable,
  parsePsCommTable,
  parsePsTable,
  parseVmmapIoSurfaceSharing,
  parseVmmapSummary
} from "./lib/macos-memory-parser.mjs";
import {
  assertSafeMarkdownTarget,
  discoverProcessesOnMac,
  parseCliArgs,
  readRepoMetadata,
  runSamplingLoop,
  writeRunMarkdownArtifact
} from "./desktop-macos-memory-sampler.mjs";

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
  // Real macOS `footprint -j` semantics: `swapped` is already counted inside `dirty`
  // (`swapped <= dirty`, including `dirty === swapped` when fully compressed).
  const jsonText = JSON.stringify({
    footprint: 900 * MIB,
    processes: [
      {
        pid: 4100,
        footprint: 250 * MIB,
        footprint_peak: 310 * MIB,
        categories: {
          MALLOC_LARGE: { dirty: 100 * MIB, swapped: 20 * MIB },
          IOSurface: { dirty: 10 * MIB, swapped: 4 * MIB }
        }
      },
      {
        pid: 4101,
        footprint: 600 * MIB,
        footprint_peak: 700 * MIB,
        categories: {
          IOSurface: { dirty: 400 * MIB, swapped: 100 * MIB },
          CoreAnimation: { dirty: 50 * MIB, swapped: 50 * MIB }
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

  const p4100 = parsed.processes_by_pid.get(4100);
  assert.equal(p4100.dirty_plus_swapped_bytes, 110 * MIB);
  assert.equal(p4100.swapped_bytes, 24 * MIB);
  assert.equal(p4100.dirty_bytes, 86 * MIB); // non-compressed dirty = dirty - swapped
  assert.equal(p4100.iosurface_bytes, 10 * MIB);

  const p4101 = parsed.processes_by_pid.get(4101);
  assert.equal(p4101.iosurface_bytes, 400 * MIB); // NOT 400 + 100
  assert.equal(p4101.other_graphics_bytes, 50 * MIB); // NOT 50 + 50 (dirty === swapped)
  assert.equal(p4101.graphics_total_bytes, 450 * MIB);
  assert.equal(p4101.dirty_plus_swapped_bytes, 450 * MIB);
  assert.equal(p4101.swapped_bytes, 150 * MIB);
  assert.equal(p4101.dirty_bytes, 300 * MIB);
});

test("parseVmmapSummary counts macOS 26 owned-but-unmapped WebContent graphics as graphics (#2504)", () => {
  // Shape of `vmmap --summary` for com.apple.WebKit.WebContent on macOS 26.7
  // (VOLATILE / NONVOL / EMPTY columns; layer backing stores are owned by
  // WebContent but mapped only by the GPU process).
  const sample = `
Physical footprint:         52.9M
Physical footprint (peak):  70.6M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION 
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced) 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
JS JIT generated code            512.0M     208K     208K       0K       0K       0K       0K        3 
MALLOC_SMALL                      9840K    2384K    1264K       0K       0K       0K       0K      235         see MALLOC ZONE table below
WebKit Malloc                     96.0M    6032K    4480K       0K       0K       0K       0K        3 
owned unmapped (graphics)         59.4M    59.4M    43.0M       0K       0K       0K       0K       22 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
TOTAL                             70.8G   829.2M    52.9M       0K       0K     128K       0K     3923 
`;
  const parsed = parseVmmapSummary(sample);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.iosurface_bytes, 0);
  assert.equal(parsed.other_graphics_bytes, 43 * MIB);
  assert.equal(parsed.graphics_total_bytes, 43 * MIB);
  assert.equal(parsed.non_graphics_footprint_bytes, Math.round(52.9 * MIB) - 43 * MIB);
});

test("parseVmmapSummary counts macOS 26 SWAPPED-only owned-unmapped graphics as graphics (#2504)", () => {
  // Real macOS 26 capture shape where WebContent's owned unmapped (graphics)
  // row has DIRTY 0K and the entire charge in SWAPPED (compressed).
  const sample = `
Physical footprint:         42.6M
Physical footprint (peak):  70.6M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION 
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced) 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
JS JIT generated code            512.0M     208K     208K       0K       0K       0K       0K        3 
MALLOC_SMALL                      9840K    2384K    1264K       0K       0K       0K       0K      235         see MALLOC ZONE table below
WebKit Malloc                     96.0M    6032K    4480K       0K       0K       0K       0K        3 
owned unmapped (graphics)         59.4M       0K       0K    29.6M       0K       0K       0K       22 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
TOTAL                             70.8G   770.0M    13.0M    29.6M       0K     128K       0K     3923 
`;
  const parsed = parseVmmapSummary(sample);
  const expectedGraphics = Math.round(29.6 * MIB);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.iosurface_bytes, 0);
  assert.equal(parsed.other_graphics_bytes, expectedGraphics);
  assert.equal(parsed.graphics_total_bytes, expectedGraphics);
  assert.equal(parsed.non_graphics_footprint_bytes, Math.round(42.6 * MIB) - expectedGraphics);
});

test("parseFootprintJson counts the owned unmapped graphics category as graphics (#2504)", () => {
  const jsonText = JSON.stringify({
    processes: [
      {
        pid: 4201,
        footprint: 55 * MIB,
        categories: {
          "Owned physical footprint (unmapped) (graphics)": {
            dirty: 43 * MIB,
            swapped: 0,
            clean: 0,
            reclaimable: 16 * MIB,
            regions: 22
          },
          "WebKit malloc": { dirty: 5 * MIB, swapped: 0 }
        }
      }
    ]
  });
  const p = parseFootprintJson(jsonText, [4201]).processes_by_pid.get(4201);
  assert.equal(p.iosurface_bytes, 0);
  assert.equal(p.other_graphics_bytes, 43 * MIB);
  assert.equal(p.graphics_total_bytes, 43 * MIB);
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
      [100, { pid: 100, footprint_bytes: 200 * MIB }],
      [101, { pid: 101, footprint_bytes: 500 * MIB }],
      [102, { pid: 102, footprint_bytes: 340 * MIB }],
      [103, { pid: 103, footprint_bytes: 30 * MIB }]
    ])
  });
  assert.equal(fpAgg.overall.iosurface_dedup_method, "footprint_vm_object_dedup");
  assert.equal(fpAgg.overall.footprint_bytes, 790 * MIB);
  assert.equal(fpAgg.overall.raw_sum_footprint_bytes, 1070 * MIB);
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

test("B1: aggregateSampleProcesses fails closed on partial or all-failed ticks", () => {
  const mkProc = (role, pid, footprintMiB) => ({
    role,
    pid,
    attribution: "launchctl_procinfo",
    footprint_bytes: footprintMiB === null ? null : footprintMiB * MIB,
    footprint_peak_bytes: footprintMiB === null ? null : (footprintMiB + 10) * MIB,
    dirty_bytes: footprintMiB === null ? null : footprintMiB * MIB,
    swapped_bytes: footprintMiB === null ? null : 0,
    dirty_plus_swapped_bytes: footprintMiB === null ? null : footprintMiB * MIB,
    iosurface_bytes: footprintMiB === null ? null : 10 * MIB,
    other_graphics_bytes: footprintMiB === null ? null : 5 * MIB,
    graphics_total_bytes: footprintMiB === null ? null : 15 * MIB,
    non_graphics_footprint_bytes: footprintMiB === null ? null : Math.max(0, footprintMiB - 15) * MIB,
    webkit_malloc_bytes: footprintMiB === null ? null : 20 * MIB,
    iosurface_sharing: { status: "unavailable" }
  });

  // 2 of 3 WebContent helpers measured, 1 exited/blocked -> partial 2/3, never "available"
  const partialAgg = aggregateSampleProcesses([
    mkProc("native", 100, 180),
    mkProc("webcontent", 201, 200),
    mkProc("webcontent", 202, 150),
    mkProc("webcontent", 203, null),
    mkProc("gpu", 301, 100)
  ]);

  assert.equal(partialAgg.native.status, "available");
  assert.equal(partialAgg.webcontent.status, "partial");
  assert.equal(partialAgg.webcontent.status_detail, "partial 2/3");
  assert.equal(partialAgg.webcontent.measured_process_count, 2);
  assert.equal(partialAgg.webcontent.process_count, 3);
  assert.equal(partialAgg.webcontent.footprint_bytes, null);
  assert.equal(partialAgg.webcontent.iosurface_bytes, null);
  assert.equal(partialAgg.overall.status, "partial");
  assert.equal(partialAgg.overall.status_detail, "partial 4/5");
  assert.equal(partialAgg.overall.footprint_bytes, null);
  assert.equal(partialAgg.overall.raw_sum_footprint_bytes, null);
  assert.equal(partialAgg.overall.iosurface_dedup_method, "unavailable");
  assert.deepEqual(partialAgg.incomplete_roles, ["webcontent: partial 2/3"]);

  // Partial gpu_and_networking (GPU measured, Networking failed) must not drop Networking
  const partialGpuNet = aggregateSampleProcesses([
    mkProc("native", 100, 180),
    mkProc("gpu", 301, 100),
    mkProc("networking", 401, null)
  ]);
  assert.equal(partialGpuNet.gpu_and_networking.status, "partial");
  assert.equal(partialGpuNet.gpu_and_networking.status_detail, "partial 1/2");
  assert.equal(partialGpuNet.gpu_and_networking.footprint_bytes, null);
  assert.equal(partialGpuNet.overall.status, "partial");
  assert.equal(partialGpuNet.overall.footprint_bytes, null);

  // Every probe failed -> failed 0/2
  const allFailedAgg = aggregateSampleProcesses([
    mkProc("native", 100, null),
    mkProc("webcontent", 201, null)
  ]);
  assert.equal(allFailedAgg.status, "failed");
  assert.equal(allFailedAgg.overall.status, "failed");
  assert.equal(allFailedAgg.overall.status_detail, "failed 0/2");
  assert.equal(allFailedAgg.overall.footprint_bytes, null);
});

test("B2: early stop, short idle window, and partial-only runs mark stopped_partial and exit non-zero", async () => {
  const mkCompleteSample = (elapsed_s, phase) => ({
    timestamp_utc: "2026-12-15T00:00:00.000Z",
    elapsed_s,
    phase,
    status: "available",
    status_detail: "available",
    warnings: [],
    aggregate: {
      status: "available",
      status_detail: "available",
      incomplete_roles: [],
      native: { status: "available", pids: [100], footprint_bytes: 200 * MIB },
      webcontent: { status: "available", pids: [200], footprint_bytes: 300 * MIB },
      gpu: { status: "available", pids: [300], footprint_bytes: 100 * MIB },
      networking: { status: "available", pids: [400], footprint_bytes: 20 * MIB },
      gpu_and_networking: { status: "available", footprint_bytes: 120 * MIB },
      overall: {
        status: "available",
        footprint_bytes: 540 * MIB,
        raw_sum_footprint_bytes: 620 * MIB,
        iosurface_overlap_deducted_bytes: 80 * MIB,
        iosurface_dedup_method: "vmmap_summary_single_charge_bound"
      }
    }
  });

  // 1. Discovery fails after the first sample -> stopped_partial + reason + non-zero exit
  let nowMs = 0;
  let calls = 0;
  const opts = parseCliArgs([
    "--warmup-seconds=60",
    "--idle-seconds=120",
    "--interval-seconds=60"
  ]);
  const stoppedRun = await runSamplingLoop({
    opts,
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase) => {
      calls += 1;
      if (calls === 1) return { ok: true, sample: mkCompleteSample(elapsedS, phase) };
      return {
        ok: false,
        reason: "native_pid_not_running",
        warnings: ["Requested native PID 100 is not present in ps output."]
      };
    }
  });
  assert.equal(stoppedRun.stopReason, "native_pid_not_running");
  assert.equal(stoppedRun.samples.length, 1);
  const stoppedProtocol = { warmup_seconds: 60, idle_seconds: 120, interval_seconds: 60 };
  const stoppedSummary = computeRunSummary(stoppedRun.samples, stoppedProtocol);
  const stoppedOutcome = evaluateRunOutcome({
    samples: stoppedRun.samples,
    summary: stoppedSummary,
    protocol: stoppedProtocol,
    stopReason: stoppedRun.stopReason
  });
  assert.equal(stoppedOutcome.status, "stopped_partial");
  assert.equal(stoppedOutcome.stop_reason, "native_pid_not_running");
  assert.equal(stoppedOutcome.exit_code, 1);

  const stoppedMd = formatBaselineMarkdown({
    schema_version: SAMPLER_SCHEMA_VERSION,
    metadata: { status: stoppedOutcome.status, stop_reason: stoppedOutcome.stop_reason },
    summary: stoppedSummary,
    samples: stoppedRun.samples
  });
  assert.match(stoppedMd, /stopped_partial \(reason: `native_pid_not_running`\)/);

  // 2. Idle window shorter than requested (observed 60s < requested 1800s) -> stopped_partial, exit 1
  const shortIdleSamples = [
    mkCompleteSample(0, "warmup"),
    mkCompleteSample(300, "idle"),
    mkCompleteSample(360, "idle")
  ];
  const fullProtocol = { warmup_seconds: 300, idle_seconds: 1800, interval_seconds: 60 };
  const shortSummary = computeRunSummary(shortIdleSamples, fullProtocol);
  const shortOutcome = evaluateRunOutcome({
    samples: shortIdleSamples,
    summary: shortSummary,
    protocol: fullProtocol
  });
  assert.equal(shortOutcome.status, "stopped_partial");
  assert.match(shortOutcome.stop_reason, /idle_window_shorter_than_requested/);
  assert.equal(shortOutcome.exit_code, 1);

  // 3. Partial-only idle samples -> terminates cleanly, zero complete idle samples -> exit 1
  nowMs = 0;
  const partialOnlyRun = await runSamplingLoop({
    opts,
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase) => ({
      ok: true,
      sample: {
        timestamp_utc: "2026-12-15T00:00:00.000Z",
        elapsed_s: elapsedS,
        phase,
        status: "partial",
        status_detail: "partial 1/2",
        warnings: [],
        aggregate: {
          status: "partial",
          status_detail: "partial 1/2",
          incomplete_roles: ["webcontent: partial 0/1"],
          overall: { status: "partial", footprint_bytes: null, iosurface_dedup_method: "unavailable" }
        }
      }
    })
  });
  const partialSummary = computeRunSummary(partialOnlyRun.samples, stoppedProtocol);
  assert.equal(partialSummary.counts.complete_idle_samples, 0);
  const partialOutcome = evaluateRunOutcome({
    samples: partialOnlyRun.samples,
    summary: partialSummary,
    protocol: stoppedProtocol
  });
  assert.equal(partialOutcome.status, "stopped_partial");
  assert.equal(partialOutcome.stop_reason, "no_complete_idle_samples");
  assert.equal(partialOutcome.exit_code, 1);

  // 4. Full protocol run with complete ticks -> completed, exit 0
  nowMs = 0;
  const fullRun = await runSamplingLoop({
    opts,
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase) => ({
      ok: true,
      sample: mkCompleteSample(elapsedS, phase)
    })
  });
  const okSummary = computeRunSummary(fullRun.samples, stoppedProtocol);
  const okOutcome = evaluateRunOutcome({
    samples: fullRun.samples,
    summary: okSummary,
    protocol: stoppedProtocol
  });
  assert.equal(okOutcome.status, "completed");
  assert.equal(okOutcome.stop_reason, null);
  assert.equal(okOutcome.exit_code, 0);
  assert.equal(okSummary.counts.complete_idle_samples, 3);
  assert.equal(okSummary.counts.observed_idle_duration_seconds, 120);
});

test("B3: unparseable numeric cells and missing size columns fail closed instead of becoming 0", () => {
  // 1. Unknown unit "40.0X" in vmmap DIRTY column must fail summary, never make IOSurface 0
  const badUnitClassic = `
Physical footprint:         719.0M
Physical footprint (peak):  1.0G

                                VIRTUAL RESIDENT    DIRTY  SWAPPED
REGION TYPE                      COUNT   VIRTUAL  RESIDENT     DIRTY   SWAPPED
===========                      =====   =======  ========     =====   =======
IOSurface                           20    256.0M    128.0M     40.0X     28.0M
===========                      =====   =======  ========     =====   =======
TOTAL                               20    256.0M    128.0M     40.0X     28.0M
`;
  const parsedBadUnit = parseVmmapSummary(badUnitClassic);
  assert.equal(parsedBadUnit.status, "failed");
  assert.equal(parsedBadUnit.iosurface_bytes, null);
  assert.equal(parsedBadUnit.physical_footprint_bytes, null);

  // 2. Unparseable unit in modern sparse layout
  const badUnitModern = `
Physical footprint:         1506.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED ALLOCATION      BYTES DIRTY+SWAP          REGION
REGION TYPE                        SIZE     SIZE     SIZE     SIZE      COUNT  ALLOCATED  FRAG SIZE  % FRAG   COUNT
===========                     ======= ========    =====  ======= ==========  =========  =========  ======  ======
IOSurface                       1200.0M  1000.0M    40.0X     0K                                                  48
===========                     ======= ========    =====  ======= ==========  =========  =========  ======  ======
TOTAL                           1200.0M  1000.0M    40.0X     0K                                                  48
`;
  const parsedBadModern = parseVmmapSummary(badUnitModern);
  assert.equal(parsedBadModern.status, "failed");
  assert.equal(parsedBadModern.iosurface_bytes, null);

  // 3. Missing SWAPPED column in table header must leave swapped/iosurface null (never 0)
  const missingSwappedCol = `
Physical footprint:         300.0M

REGION TYPE                      COUNT   VIRTUAL  RESIDENT     DIRTY
===========                      =====   =======  ========     =====
IOSurface                           10    100.0M     80.0M     80.0M
===========                      =====   =======  ========     =====
TOTAL                               10    100.0M     80.0M     80.0M
`;
  const parsedMissingCol = parseVmmapSummary(missingSwappedCol);
  assert.equal(parsedMissingCol.status, "available");
  assert.equal(parsedMissingCol.dirty_bytes, 80 * MIB);
  assert.equal(parsedMissingCol.swapped_bytes, null);
  assert.equal(parsedMissingCol.dirty_plus_swapped_bytes, null);
  assert.equal(parsedMissingCol.iosurface_bytes, null);

  // 4. Missing DIRTY cell on a row when DIRTY column exists -> fail closed
  const missingCellRow = `
Physical footprint:         300.0M

REGION TYPE                      COUNT   VIRTUAL  RESIDENT     DIRTY   SWAPPED
===========                      =====   =======  ========     =====   =======
IOSurface                           10    100.0M     80.0M                  0K
===========                      =====   =======  ========     =====   =======
TOTAL                               10    100.0M     80.0M     80.0M        0K
`;
  const parsedMissingCell = parseVmmapSummary(missingCellRow);
  assert.equal(parsedMissingCell.status, "failed");
  assert.equal(parsedMissingCell.iosurface_bytes, null);

  // 5. Unparseable cell in full vmmap IOSurface sharing mode -> fail closed
  const badSharing = `
==== Writable regions for process 5100
IOSurface                    140000000-144000000   [  64.0M  64.0M  40.0X   4.0M] rw-/rw- SM=SHM
`;
  const parsedBadSharing = parseVmmapIoSurfaceSharing(badSharing);
  assert.equal(parsedBadSharing.status, "failed");
  assert.equal(parsedBadSharing.shared_bytes, null);

  // 6. Unparseable category value in footprint JSON -> fail closed; missing swapped -> null
  const badFootprintCat = parseFootprintJson(
    JSON.stringify({
      footprint: 200 * MIB,
      processes: [
        {
          pid: 4100,
          footprint: 200 * MIB,
          categories: { IOSurface: { dirty: "40.0X", swapped: 0 } }
        }
      ]
    }),
    [4100]
  );
  assert.equal(badFootprintCat.status, "failed");
  assert.equal(badFootprintCat.aggregate_footprint_bytes, null);

  // Missing `swapped` on a footprint category: `dirty` already includes swapped, so
  // `dirty_plus_swapped_bytes` and `iosurface_bytes` remain available while
  // non-compressed `dirty_bytes` (`dirty - swapped`) and `swapped_bytes` stay null.
  const missingSwappedCat = parseFootprintJson(
    JSON.stringify({
      footprint: 200 * MIB,
      processes: [
        {
          pid: 4100,
          footprint: 200 * MIB,
          categories: { IOSurface: { dirty: 50 * MIB } }
        }
      ]
    }),
    [4100]
  );
  assert.equal(missingSwappedCat.status, "available");
  assert.equal(missingSwappedCat.processes_by_pid.get(4100).dirty_plus_swapped_bytes, 50 * MIB);
  assert.equal(missingSwappedCat.processes_by_pid.get(4100).dirty_bytes, null);
  assert.equal(missingSwappedCat.processes_by_pid.get(4100).swapped_bytes, null);
  assert.equal(missingSwappedCat.processes_by_pid.get(4100).iosurface_bytes, 50 * MIB);

  // Missing `dirty` on a footprint category must leave contribution and dirty null (never 0).
  const missingDirtyCat = parseFootprintJson(
    JSON.stringify({
      footprint: 200 * MIB,
      processes: [
        {
          pid: 4100,
          footprint: 200 * MIB,
          categories: { IOSurface: { swapped: 10 * MIB } }
        }
      ]
    }),
    [4100]
  );
  assert.equal(missingDirtyCat.status, "available");
  assert.equal(missingDirtyCat.processes_by_pid.get(4100).dirty_plus_swapped_bytes, null);
  assert.equal(missingDirtyCat.processes_by_pid.get(4100).dirty_bytes, null);
  assert.equal(missingDirtyCat.processes_by_pid.get(4100).iosurface_bytes, null);
});

test("non-blocking guards: empty footprint JSON, --webkit-cache-clear default, and non-generated Markdown overwrite refusal", () => {
  // 1. {"total_footprint":0} with no processes must NOT return "available" with 0
  const emptyFp = parseFootprintJson(JSON.stringify({ total_footprint: 0 }));
  assert.equal(emptyFp.status, "failed");
  assert.equal(emptyFp.aggregate_footprint_bytes, null);

  // 2. --webkit-cache-clear defaults to "unknown"
  const defaults = parseCliArgs([]);
  assert.equal(defaults.webkitCacheClear, "unknown");

  // 3. Refuse to overwrite a curated non-generated Markdown file; allow overwriting generated ones
  const dir = mkdtempSync(join(tmpdir(), "koushi-mem-overwrite-test-"));
  try {
    const curatedPath = join(dir, "macos-memory-baseline-main.md");
    const curatedContent = "# Curated Baseline Record\n\nHistorical #2503 context.\n";
    writeFileSync(curatedPath, curatedContent, "utf8");
    assert.throws(
      () => assertSafeMarkdownTarget(curatedPath),
      /Refusing to overwrite non-generated Markdown file/
    );

    const fixtureJsonPath = join(dir, "record.json");
    writeFileSync(
      fixtureJsonPath,
      JSON.stringify({
        schema_version: SAMPLER_SCHEMA_VERSION,
        metadata: { status: "completed" },
        summary: computeRunSummary([], { warmup_seconds: 300, idle_seconds: 1800, interval_seconds: 60 }),
        samples: []
      }),
      "utf8"
    );

    let exitCode = 0;
    try {
      execFileSync(
        process.execPath,
        [samplerScript, "--render-md", fixtureJsonPath, "--out-md", curatedPath],
        { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 15_000 }
      );
    } catch (err) {
      exitCode = err.status;
    }
    assert.equal(exitCode, 1);
    assert.equal(readFileSync(curatedPath, "utf8"), curatedContent);

    // Overwriting a previously generated file with the marker succeeds
    const generatedPath = join(dir, "capture.md");
    writeFileSync(generatedPath, `${GENERATED_MD_MARKER}\n# Old capture\n`, "utf8");
    assert.doesNotThrow(() => assertSafeMarkdownTarget(generatedPath));
    execFileSync(
      process.execPath,
      [samplerScript, "--render-md", fixtureJsonPath, "--out-md", generatedPath],
      { encoding: "utf8", timeout: 15_000 }
    );
    const updated = readFileSync(generatedPath, "utf8");
    assert.ok(updated.startsWith(GENERATED_MD_MARKER));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("real macOS tool formats: vmmap trailing notes, heap All zones, and footprint total footprint", () => {
  const realStyleVmmap = `
Physical footprint:         12.3M
Physical footprint (peak):  15.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION 
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced) 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
MALLOC_SMALL                      36.0M    3472K    3472K       0K       0K       0K       0K        9         see MALLOC ZONE table below
MALLOC_SMALL (empty)              4096K      16K      16K       0K       0K       0K       0K        1         see MALLOC ZONE table below
Memory Tag 255 (reserved)           64K       0K       0K       0K       0K       0K       0K        1         reserved VM address space (unallocated)
__CTF                               824      824       0K       0K       0K       0K       0K        1 
IOSurface                         64.0M    32.0M    32.0M       0K       0K       0K       0K        4 
===========                     ======= ========    =====  ======= ========   ======    =====  ======= 
TOTAL                            104.0M    35.4M    35.4M       0K       0K       0K       0K       16 
TOTAL, minus reserved VM space   104.0M    35.4M    35.4M       0K       0K       0K       0K       16 
`;
  const parsedVm = parseVmmapSummary(realStyleVmmap);
  assert.equal(parsedVm.status, "available");
  assert.equal(parsedVm.physical_footprint_bytes, Math.round(12.3 * MIB));
  assert.equal(parsedVm.physical_footprint_peak_bytes, 15 * MIB);
  assert.equal(parsedVm.iosurface_bytes, 32 * MIB);
  assert.equal(parsedVm.all_empty_malloc_dirty_plus_swapped_bytes, 16 * 1024);
  assert.equal(parsedVm.region_type_count, 5);

  // Bad unit in VOLATILE SIZE column on a row with trailing notes must still fail closed.
  const badVolatile = realStyleVmmap.replace(
    "MALLOC_SMALL                      36.0M    3472K    3472K       0K       0K",
    "MALLOC_SMALL                      36.0M    3472K    3472K       0K    40.0X"
  );
  const parsedBadVolatile = parseVmmapSummary(badVolatile);
  assert.equal(parsedBadVolatile.status, "failed");
  assert.equal(parsedBadVolatile.iosurface_bytes, null);

  // Modern macOS `heap -s` uses `All zones: N nodes (M bytes)` without a TOTAL row.
  const modernHeap = `
Process 87207: 1 zone
-----------------------------------------------------------------------
All zones: 10982 nodes (1853456 bytes)

   COUNT      BYTES       AVG   CLASS_NAME
   =====      =====       ===   ==========
    9129    1708944     187.2   non-object
`;
  const parsedHeap = parseHeapSummary(modernHeap);
  assert.equal(parsedHeap.status, "available");
  assert.equal(parsedHeap.live_heap_bytes, 1_853_456);
  assert.equal(parsedHeap.live_allocation_count, 10_982);

  // Unparseable size in `All zones` must fail closed.
  const badHeap = `All zones: 10982 nodes (40.0X)`;
  assert.equal(parseHeapSummary(badHeap).status, "failed");

  // Real macOS `footprint -j` uses `"total footprint"` (space) and `auxiliary.phys_footprint_peak`.
  // Includes the real Safari WebContent shape where `swapped <= dirty` and `"WebKit malloc"` has
  // `dirty === swapped` (swapped already counted inside dirty).
  const realStyleFp = JSON.stringify({
    unit: "byte",
    "total footprint": 358_551_440,
    processes: [
      {
        name: "koushi-desktop",
        pid: 4100,
        footprint: 12_486_336,
        auxiliary: {
          phys_footprint: 12_486_336,
          phys_footprint_peak: 15_124_472
        },
        categories: {
          MALLOC_SMALL: { dirty: 3_358_720, swapped: 1_048_576 },
          IOSurface: { dirty: 1_048_576, swapped: 0 }
        }
      },
      {
        name: "com.apple.WebKit.WebContent",
        pid: 4101,
        footprint: 346_065_104,
        auxiliary: {
          phys_footprint: 346_065_104,
          phys_footprint_peak: 400_000_000
        },
        categories: {
          "WebKit malloc": { dirty: 305_627_136, swapped: 305_627_136 },
          IOSurface: { dirty: 24_000_000, swapped: 23_500_000 },
          CoreAnimation: { dirty: 10_000_000, swapped: 9_500_000 },
          MALLOC_SMALL: { dirty: 6_388_816, swapped: 5_748_160 }
        }
      }
    ]
  });
  const parsedFp = parseFootprintJson(realStyleFp, [4100, 4101]);
  assert.equal(parsedFp.status, "available");
  assert.equal(parsedFp.aggregate_footprint_bytes, 358_551_440);
  assert.equal(parsedFp.processes_by_pid.get(4100).footprint_peak_bytes, 15_124_472);
  assert.equal(parsedFp.processes_by_pid.get(4100).iosurface_bytes, 1_048_576);
  assert.equal(parsedFp.processes_by_pid.get(4100).dirty_plus_swapped_bytes, 4_407_296);
  assert.equal(parsedFp.processes_by_pid.get(4100).dirty_bytes, 3_358_720);

  const wcFp = parsedFp.processes_by_pid.get(4101);
  assert.equal(wcFp.dirty_plus_swapped_bytes, 346_015_952);
  assert.equal(wcFp.swapped_bytes, 344_375_296);
  assert.equal(wcFp.dirty_bytes, 1_640_656); // non-compressed dirty = dirty - swapped
  assert.equal(wcFp.iosurface_bytes, 24_000_000); // NOT 24M + 23.5M
  assert.equal(wcFp.other_graphics_bytes, 10_000_000); // NOT 10M + 9.5M
  assert.equal(wcFp.graphics_total_bytes, 34_000_000);
});

test("BLOCKING 1: real macOS ps comm truncation vs split ps -axwwo comm and args join", () => {
  // 1. Real macOS `ps -axo pid=,ppid=,comm=,args=` output truncates `comm` to 16 chars
  //    when it is not the last column (e.g. "/Applications/Ko", "/System/Library/").
  const truncatedCombined = `
  77200     1 /Applications/Ko /Applications/Koushi.app/Contents/MacOS/koushi-desktop
   2187  1787 /Applications/Ko /Applications/Koushi.app/Contents/MacOS/koushi-mcp --client-name pi
  48106 48101 /Users/synthetic /Users/synthetic/.local/bin/tool --note koushi-desktop
  77201     1 /System/Library/ /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent
  77202     1 /System/Volumes/ /System/Volumes/Preboot/Cryptexes/App/System/Library/StagedFrameworks/Safari/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU
  77203     1 /System/Library/
`;
  const truncatedRows = parsePsTable(truncatedCombined);
  const byTruncPid = new Map(truncatedRows.map((r) => [r.pid, r]));
  assert.equal(classifyProcessRole(byTruncPid.get(77200)), "native");
  assert.equal(classifyProcessRole(byTruncPid.get(2187)), null); // koushi-mcp is NOT native
  assert.equal(classifyProcessRole(byTruncPid.get(48106)), null); // mention in args is NOT native
  assert.equal(classifyProcessRole(byTruncPid.get(77201)), "webcontent");
  assert.equal(classifyProcessRole(byTruncPid.get(77202)), "gpu");
  // Empty args + truncated comm cannot be recovered -> must NOT guess!
  assert.equal(classifyProcessRole(byTruncPid.get(77203)), null);

  // 2. Real macOS split `ps -axwwo pid=,ppid=,comm=` (comm last -> full path, spaces preserved)
  //    joined with `ps -axwwo pid=,args=` by PID handles empty helper argv and Cryptexes paths.
  const psCommOut = `
  77200     1 /Applications/My Koushi.app/Contents/MacOS/koushi-desktop
   2187  1787 /Applications/Koushi.app/Contents/MacOS/koushi-mcp
  77201     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.EnhancedSecurity.xpc/Contents/MacOS/com.apple.WebKit.WebContent.EnhancedSecurity
  77202     1 /System/Volumes/Preboot/Cryptexes/App/System/Library/StagedFrameworks/Safari/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU
  77203     1 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking
`;
  const psArgsOut = `
  77200 /Applications/My Koushi.app/Contents/MacOS/koushi-desktop --flag
   2187 /Applications/Koushi.app/Contents/MacOS/koushi-mcp --client-name pi
  77201
  77202
  77203 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking -ClientIdentifier chat.koushi.desktop
`;
  assert.equal(parsePsCommTable(psCommOut).length, 5);
  assert.equal(parsePsArgsTable(psArgsOut).get(77201), "");

  const splitRows = parsePsTable(psCommOut, psArgsOut);
  const bySplitPid = new Map(splitRows.map((r) => [r.pid, r]));
  assert.equal(
    bySplitPid.get(77200).comm,
    "/Applications/My Koushi.app/Contents/MacOS/koushi-desktop"
  );
  assert.equal(classifyProcessRole(bySplitPid.get(77200)), "native");
  assert.equal(classifyProcessRole(bySplitPid.get(2187)), null);
  assert.equal(classifyProcessRole(bySplitPid.get(77201)), "webcontent");
  assert.equal(classifyProcessRole(bySplitPid.get(77202)), "gpu");
  assert.equal(classifyProcessRole(bySplitPid.get(77203)), "networking");
  assert.equal(bySplitPid.get(77201).args, "");
  assert.match(bySplitPid.get(77203).args, /-ClientIdentifier chat\.koushi\.desktop/);

  // 3. discoverProcessesOnMac executes split ps commands and warns cleanly when
  //    `launchctl procinfo` fails with root-privilege requirement on macOS 26.
  const calls = [];
  const discovery = discoverProcessesOnMac(
    { pid: null, webcontentPids: [], gpuPids: [], networkingPids: [] },
    (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "ps" && args.includes("pid=,ppid=,comm=")) {
        return { ok: true, stdout: psCommOut, stderr: "" };
      }
      if (cmd === "ps" && args.includes("pid=,args=")) {
        return { ok: true, stdout: psArgsOut, stderr: "" };
      }
      if (cmd === "launchctl" && args[0] === "procinfo") {
        return {
          ok: false,
          stdout: "",
          stderr: "This subcommand requires root privileges: procinfo\n",
          code: 1
        };
      }
      return { ok: false, stdout: "", stderr: "", code: 1 };
    }
  );
  assert.equal(discovery.ok, true);
  assert.equal(discovery.native_pid, 77200);
  // Both split `ps` calls were made; `launchctl procinfo` stopped on first root error.
  assert.deepEqual(calls[0], ["ps", ["-axwwo", "pid=,ppid=,comm="]]);
  assert.deepEqual(calls[1], ["ps", ["-axwwo", "pid=,args="]]);
  assert.equal(
    calls.filter(([cmd]) => cmd === "launchctl").length,
    1
  );
  assert.ok(
    discovery.warnings.some((w) => w.includes("launchctl procinfo requires root privileges"))
  );
  assert.doesNotThrow(() => assertPrivateDataFree(discovery.warnings));
  // 77203 matched via -ClientIdentifier in joined args; 77201 & 77202 skipped without procinfo.
  assert.deepEqual(
    discovery.processes.map((p) => [p.role, p.pid, p.attribution]),
    [
      ["native", 77200, "auto_single_match"],
      ["networking", 77203, "client_identifier_argv"]
    ]
  );
});

test("BLOCKING 2: non-one-shot run with zero attributed WebContent fails closed as stopped_partial exit 1", async () => {
  const nativeOnlyProc = {
    role: "native",
    pid: 77200,
    attribution: "cli_override",
    footprint_bytes: 180 * MIB,
    footprint_peak_bytes: 210 * MIB,
    dirty_bytes: 150 * MIB,
    swapped_bytes: 30 * MIB,
    dirty_plus_swapped_bytes: 180 * MIB,
    live_heap_bytes: 80 * MIB,
    live_allocation_count: 10000,
    empty_large_realloc_dirty_bytes: 0,
    empty_large_realloc_swapped_bytes: 0,
    empty_large_realloc_dirty_plus_swapped_bytes: 0,
    all_empty_malloc_dirty_plus_swapped_bytes: 0,
    iosurface_bytes: 0,
    other_graphics_bytes: 0,
    graphics_total_bytes: 0,
    non_graphics_footprint_bytes: 180 * MIB,
    webkit_malloc_bytes: 0,
    iosurface_sharing: { status: "unavailable" }
  };

  // Non-one-shot tick (requireWebcontent: true default) -> partial + "webcontent: not attributed"
  const nonOneShotAgg = aggregateSampleProcesses([nativeOnlyProc], null, {
    requireWebcontent: true
  });
  assert.equal(nonOneShotAgg.status, "partial");
  assert.equal(nonOneShotAgg.overall.status, "partial");
  assert.equal(nonOneShotAgg.overall.footprint_bytes, null);
  assert.equal(nonOneShotAgg.webcontent.status, "unavailable");
  assert.equal(nonOneShotAgg.webcontent.process_count, 0);
  assert.deepEqual(nonOneShotAgg.incomplete_roles, ["webcontent: not attributed"]);

  // One-shot tick (requireWebcontent: false) still allows diagnostic native-only output
  const oneShotAgg = aggregateSampleProcesses([nativeOnlyProc], null, {
    requireWebcontent: false
  });
  assert.equal(oneShotAgg.status, "available");
  assert.equal(oneShotAgg.overall.status, "available");
  assert.equal(oneShotAgg.overall.footprint_bytes, 180 * MIB);
  assert.deepEqual(oneShotAgg.incomplete_roles, []);

  // Full non-one-shot sampling loop with zero attributed WebContent -> stopped_partial, exit 1
  let nowMs = 0;
  const opts = parseCliArgs([
    "--warmup-seconds=60",
    "--idle-seconds=120",
    "--interval-seconds=60"
  ]);
  const run = await runSamplingLoop({
    opts,
    nowFn: () => nowMs,
    sleepFn: async (ms) => {
      nowMs += ms;
    },
    collectTick: (elapsedS, phase) => ({
      ok: true,
      sample: {
        timestamp_utc: "2026-12-15T00:00:00.000Z",
        elapsed_s: elapsedS,
        phase,
        status: nonOneShotAgg.status,
        status_detail: nonOneShotAgg.status_detail,
        warnings: [],
        aggregate: nonOneShotAgg
      }
    })
  });

  const protocol = { warmup_seconds: 60, idle_seconds: 120, interval_seconds: 60 };
  const summary = computeRunSummary(run.samples, protocol);
  assert.equal(summary.counts.complete_samples, 0);
  assert.equal(summary.counts.complete_idle_samples, 0);
  assert.equal(summary.counts.partial_samples, run.samples.length);
  assert.deepEqual(summary.incomplete_role_details, ["webcontent: not attributed"]);

  const outcome = evaluateRunOutcome({
    samples: run.samples,
    summary,
    protocol,
    oneShot: false
  });
  assert.equal(outcome.status, "stopped_partial");
  assert.equal(outcome.stop_reason, "webcontent_not_attributed");
  assert.equal(outcome.exit_code, 1);

  // Even a replayed non-one-shot JSON whose tick falsely claimed overall "available"
  // with webcontent process_count 0 fails closed in computeRunSummary/evaluateRunOutcome.
  const legacySamples = [
    {
      timestamp_utc: "2026-12-15T00:00:00.000Z",
      elapsed_s: 60,
      phase: "idle",
      status: "available",
      aggregate: {
        status: "available",
        incomplete_roles: [],
        native: { status: "available", process_count: 1, pids: [77200], footprint_bytes: 180 * MIB },
        webcontent: { status: "unavailable", process_count: 0, pids: [], footprint_bytes: null },
        overall: { status: "available", footprint_bytes: 180 * MIB }
      }
    },
    {
      timestamp_utc: "2026-12-15T00:02:00.000Z",
      elapsed_s: 180,
      phase: "idle",
      status: "available",
      aggregate: {
        status: "available",
        incomplete_roles: [],
        native: { status: "available", process_count: 1, pids: [77200], footprint_bytes: 180 * MIB },
        webcontent: { status: "unavailable", process_count: 0, pids: [], footprint_bytes: null },
        overall: { status: "available", footprint_bytes: 180 * MIB }
      }
    }
  ];
  const legacySummary = computeRunSummary(legacySamples, protocol);
  assert.equal(legacySummary.counts.complete_idle_samples, 0);
  assert.equal(legacySummary.counts.partial_samples, 2);
  const legacyOutcome = evaluateRunOutcome({
    samples: legacySamples,
    summary: legacySummary,
    protocol,
    oneShot: false
  });
  assert.equal(legacyOutcome.status, "stopped_partial");
  assert.equal(legacyOutcome.stop_reason, "webcontent_not_attributed");
  assert.equal(legacyOutcome.exit_code, 1);
});

test("BLOCKING 3: vmmap-failed fallback to footprint -j does not double-count swapped inside dirty", () => {
  const realSafariFp = parseFootprintJson(
    JSON.stringify({
      unit: "byte",
      "total footprint": 546_065_104,
      processes: [
        {
          name: "koushi-desktop",
          pid: 77200,
          footprint: 200_000_000,
          categories: {
            MALLOC_LARGE: { dirty: 180_000_000, swapped: 80_000_000 },
            MALLOC_SMALL: { dirty: 20_000_000, swapped: 20_000_000 }
          }
        },
        {
          name: "com.apple.WebKit.WebContent",
          pid: 77201,
          footprint: 346_065_104,
          categories: {
            "WebKit malloc": { dirty: 305_627_136, swapped: 305_627_136 },
            IOSurface: { dirty: 24_000_000, swapped: 23_500_000 },
            CoreAnimation: { dirty: 10_000_000, swapped: 9_500_000 },
            MALLOC_SMALL: { dirty: 6_388_816, swapped: 5_748_160 }
          }
        }
      ]
    }),
    [77200, 77201]
  );

  const failedVm = { ...parseVmmapSummary(""), status: "failed" };
  const unavailableHeap = {
    source: "heap_s",
    status: "unavailable",
    live_heap_bytes: null,
    live_allocation_count: null
  };
  const unavailableSharing = { status: "unavailable" };

  const nativeMerged = mergeProcessProbeMetrics({
    proc: { role: "native", pid: 77200, attribution: "auto_single_match" },
    vm: failedVm,
    fp: realSafariFp.processes_by_pid.get(77200),
    heap: unavailableHeap,
    iosurfaceSharing: unavailableSharing,
    footprintResultStatus: realSafariFp.status
  });
  const wcMerged = mergeProcessProbeMetrics({
    proc: { role: "webcontent", pid: 77201, attribution: "launchctl_procinfo" },
    vm: failedVm,
    fp: realSafariFp.processes_by_pid.get(77201),
    heap: unavailableHeap,
    iosurfaceSharing: unavailableSharing,
    footprintResultStatus: realSafariFp.status
  });

  // dirty_plus_swapped = dirty (346,015,952), NOT dirty + swapped (690,391,248)
  assert.equal(wcMerged.dirty_plus_swapped_bytes, 346_015_952);
  assert.equal(wcMerged.swapped_bytes, 344_375_296);
  assert.equal(wcMerged.dirty_bytes, 1_640_656); // non-compressed dirty = dirty - swapped
  assert.equal(wcMerged.iosurface_bytes, 24_000_000);
  assert.equal(wcMerged.other_graphics_bytes, 10_000_000);
  assert.equal(wcMerged.graphics_total_bytes, 34_000_000);
  assert.equal(wcMerged.non_graphics_footprint_bytes, 346_065_104 - 34_000_000);

  // Aggregation across role buckets must also preserve dirty_plus_swapped without re-inflating
  const agg = aggregateSampleProcesses([nativeMerged, wcMerged], realSafariFp);
  assert.equal(agg.status, "available");
  assert.equal(agg.native.dirty_plus_swapped_bytes, 200_000_000);
  assert.equal(agg.native.dirty_bytes, 100_000_000);
  assert.equal(agg.native.swapped_bytes, 100_000_000);
  assert.equal(agg.webcontent.dirty_plus_swapped_bytes, 346_015_952);
  assert.equal(agg.webcontent.dirty_bytes, 1_640_656);
  assert.equal(agg.webcontent.iosurface_bytes, 24_000_000);
  assert.equal(agg.webcontent.other_graphics_bytes, 10_000_000);
  assert.equal(agg.webcontent.graphics_total_bytes, 34_000_000);
});

test("NON-BLOCKING 1 & 2: footprint raw_sum uses footprint -j snapshot and non-zero exit preserves --out-md", () => {
  // 1. Timing drift between `footprint -j` (taken first) and `vmmap` (taken later) must NOT
  //    produce bogus `iosurface_overlap_deducted_bytes`: raw_sum comes from `footprint -j` per-PID footprints.
  const driftedProcs = [
    {
      role: "native",
      pid: 77200,
      attribution: "cli_override",
      footprint_bytes: 210_722_206, // vmmap drifted +10,722,206 bytes after footprint -j
      iosurface_bytes: 0,
      other_graphics_bytes: 0,
      graphics_total_bytes: 0,
      non_graphics_footprint_bytes: 210_722_206,
      iosurface_sharing: { status: "unavailable" }
    },
    {
      role: "webcontent",
      pid: 77201,
      attribution: "launchctl_procinfo",
      footprint_bytes: 350_000_000, // vmmap drifted +4,000,000 bytes
      iosurface_bytes: 20_000_000,
      other_graphics_bytes: 5_000_000,
      graphics_total_bytes: 25_000_000,
      non_graphics_footprint_bytes: 325_000_000,
      iosurface_sharing: { status: "unavailable" }
    }
  ];
  const fpSnapshot = {
    status: "available",
    aggregate_footprint_bytes: 546_000_000,
    processes_by_pid: new Map([
      [77200, { pid: 77200, footprint_bytes: 200_000_000 }],
      [77201, { pid: 77201, footprint_bytes: 346_000_000 }]
    ])
  };
  const agg = aggregateSampleProcesses(driftedProcs, fpSnapshot);
  assert.equal(agg.overall.iosurface_dedup_method, "footprint_vm_object_dedup");
  assert.equal(agg.overall.footprint_bytes, 546_000_000);
  // Raw sum is 200M + 346M = 546M (from footprint -j), NOT 210.7M + 350M (from vmmap)
  assert.equal(agg.overall.raw_sum_footprint_bytes, 546_000_000);
  assert.equal(agg.overall.iosurface_overlap_deducted_bytes, 0);

  // 2. Non-zero exit preserves an earlier good capture at `--out-md` and writes `.partial` instead.
  const dir = mkdtempSync(join(tmpdir(), "koushi-mem-partial-md-test-"));
  try {
    const outMd = join(dir, "baseline-capture.md");
    const goodCapture = `${GENERATED_MD_MARKER}\n# Earlier completed capture\n`;
    const partialCapture = `${GENERATED_MD_MARKER}\n# Stopped partial run\n`;
    const newGoodCapture = `${GENERATED_MD_MARKER}\n# New completed capture\n`;
    writeFileSync(outMd, goodCapture, "utf8");

    const writtenPartial = writeRunMarkdownArtifact(outMd, partialCapture, 1);
    assert.equal(writtenPartial, `${outMd}.partial`);
    assert.equal(readFileSync(outMd, "utf8"), goodCapture);
    assert.equal(readFileSync(`${outMd}.partial`, "utf8"), partialCapture);

    const writtenComplete = writeRunMarkdownArtifact(outMd, newGoodCapture, 0);
    assert.equal(writtenComplete, outMd);
    assert.equal(readFileSync(outMd, "utf8"), newGoodCapture);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("readRepoMetadata passes safe.directory to git and falls back to env SHA or unknown", () => {
  // 1. Passes -c safe.directory=<dir> so root/sudo inside runner-owned checkout resolves git_sha
  let seenArgs = null;
  const fromGit = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: {},
    execGit: (args) => {
      seenArgs = args;
      return "abcdef123456\n";
    }
  });
  assert.ok(Array.isArray(seenArgs), "readRepoMetadata must call execGit");
  assert.equal(seenArgs[0], "-c");
  assert.match(seenArgs[1], /^safe\.directory=/);
  assert.equal(fromGit.gitSha, "abcdef123456");

  // 2. When git fails (e.g. dubious ownership / missing git), falls back to GITHUB_SHA / KOUSHI_GIT_SHA
  const fromGithubEnv = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: { GITHUB_SHA: "0123456789abcdef0123456789abcdef01234567" },
    execGit: () => {
      throw new Error("fatal: detected dubious ownership");
    }
  });
  assert.equal(fromGithubEnv.gitSha, "0123456789ab");

  const fromKoushiEnv = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: { KOUSHI_GIT_SHA: "fedcba9876543210" },
    execGit: () => {
      throw new Error("git unavailable");
    }
  });
  assert.equal(fromKoushiEnv.gitSha, "fedcba987654");

  // Empty or whitespace-only KOUSHI_GIT_SHA must fall through to a valid GITHUB_SHA
  const fromGithubWhenKoushiEmpty = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: { KOUSHI_GIT_SHA: "", GITHUB_SHA: "0123456789abcdef0123456789abcdef01234567" },
    execGit: () => {
      throw new Error("fatal: detected dubious ownership");
    }
  });
  assert.equal(fromGithubWhenKoushiEmpty.gitSha, "0123456789ab");

  const fromGithubWhenKoushiWhitespace = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: { KOUSHI_GIT_SHA: "   ", GITHUB_SHA: "0123456789abcdef0123456789abcdef01234567" },
    execGit: () => {
      throw new Error("fatal: detected dubious ownership");
    }
  });
  assert.equal(fromGithubWhenKoushiWhitespace.gitSha, "0123456789ab");

  // 3. When git fails and env has no valid hex sha, falls back cleanly to "unknown"
  const fallbackUnknown = readRepoMetadata({
    repoRoot: "/tmp/synthetic-checkout",
    env: { GITHUB_SHA: "not-a-sha" },
    execGit: () => {
      throw new Error("git unavailable");
    }
  });
  assert.equal(fallbackUnknown.gitSha, "unknown");
});
