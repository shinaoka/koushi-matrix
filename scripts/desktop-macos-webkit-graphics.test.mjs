import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  ATTRIBUTION_SCHEMA_VERSION,
  LIMITS_OF_ATTRIBUTION,
  REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS,
  analyzeComparisonReport,
  buildAttributionSample,
  classifyGraphicsRetention,
  formatAttributionMarkdown,
  parseCaLayerTree,
  parseFootprintGraphicsBreakdown,
  parseDisplayLinkCadence,
  parsePsWithStartTime,
  parseScrollingTree,
  parseVmmapGraphicsSummary,
  parseVmmapLaunchTime,
  segmentSamplesByProcessIdentity,
  summarizeCompositingReasons,
  summarizeCycles,
  validateAttributionReport,
  validateAttributionSample
} from "./lib/macos-webkit-graphics.mjs";
import { parseCliArgs, parseRunnerCheckpoints } from "./desktop-macos-webkit-graphics.mjs";
import { MIB, assertPrivateDataFree } from "./lib/macos-memory-parser.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const cliPath = join(repoRoot, "scripts/desktop-macos-webkit-graphics.mjs");

// Realistic macOS 26 `footprint -j --swapped` payload where WebContent (53587),
// Host (53548), and GPU (53585) share 13 dirty IOSurfaces (32 MiB) and
// WebContent + GPU share 6 reclaimable IOSurfaces (16 MiB).
function makeSharedFootprintFixture({
  webPid = 53587,
  hostPid = 53548,
  gpuPid = 53585,
  netPid = 53586,
  sharedDirtyBytes = 32 * MIB,
  sharedDirtyRegions = 13,
  sharedReclaimableBytes = 16 * MIB,
  sharedReclaimableRegions = 6,
  webPrivateDirtyBytes = 10 * MIB,
  webPrivateReclaimableBytes = 3 * MIB,
  gpuOwnedUnmappedGraphicsDirty = 2 * MIB,
  gpuOwnedUnmappedGraphicsReclaimable = 64 * MIB
} = {}) {
  return JSON.stringify({
    unit: "byte",
    "bytes per unit": 1,
    "page size": 16384,
    "total footprint": webPrivateDirtyBytes + sharedDirtyBytes + 20 * MIB,
    processes: [
      {
        name: "com.apple.WebKit.WebContent",
        pid: webPid,
        footprint: webPrivateDirtyBytes + sharedDirtyBytes,
        auxiliary: {
          phys_footprint: webPrivateDirtyBytes + sharedDirtyBytes,
          phys_footprint_peak: webPrivateDirtyBytes + sharedDirtyBytes + 8 * MIB
        },
        categories: {
          "WebKit malloc": {
            dirty: webPrivateDirtyBytes,
            swapped: 0,
            clean: 0,
            reclaimable: webPrivateReclaimableBytes,
            wired: 0,
            regions: 5
          }
        }
      },
      {
        name: "koushi-desktop",
        pid: hostPid,
        footprint: 12 * MIB,
        auxiliary: { phys_footprint: 12 * MIB, phys_footprint_peak: 15 * MIB },
        categories: {
          MALLOC_SMALL: { dirty: 12 * MIB, swapped: 0, clean: 0, reclaimable: 0, wired: 0, regions: 10 },
          IOSurface: { dirty: 128 * 1024, swapped: 0, clean: 0, reclaimable: 0, wired: 0, regions: 1 }
        }
      },
      {
        name: "com.apple.WebKit.GPU",
        pid: gpuPid,
        footprint: 8 * MIB,
        auxiliary: { phys_footprint: 8 * MIB, phys_footprint_peak: 90 * MIB },
        categories: {
          "Owned physical footprint (unmapped) (graphics)": {
            dirty: gpuOwnedUnmappedGraphicsDirty,
            swapped: 0,
            clean: 0,
            reclaimable: gpuOwnedUnmappedGraphicsReclaimable,
            wired: 65536,
            regions: 41
          },
          "IOAccelerator (graphics)": {
            dirty: 1 * MIB,
            swapped: 0,
            clean: 0,
            reclaimable: 4 * MIB,
            wired: 0,
            regions: 20
          },
          CoreAnimation: { dirty: 64 * 1024, swapped: 0, clean: 0, reclaimable: 0, wired: 0, regions: 2 }
        }
      },
      {
        name: "com.apple.WebKit.Networking",
        pid: netPid,
        footprint: 4 * MIB,
        auxiliary: { phys_footprint: 4 * MIB, phys_footprint_peak: 5 * MIB },
        categories: {
          MALLOC_SMALL: { dirty: 4 * MIB, swapped: 0, clean: 0, reclaimable: 0, wired: 0, regions: 8 }
        }
      }
    ],
    shared: [
      {
        pids: [webPid, hostPid, gpuPid],
        specific_to_pid: webPid,
        categories: {
          IOSurface: {
            dirty: sharedDirtyBytes,
            swapped: 0,
            clean: 0,
            reclaimable: 0,
            wired: 0,
            regions: sharedDirtyRegions
          }
        }
      },
      {
        pids: [webPid, hostPid, gpuPid],
        specific_to_pid: hostPid,
        categories: {
          IOSurface: {
            dirty: 0,
            swapped: 0,
            clean: sharedDirtyBytes,
            reclaimable: 0,
            wired: 0,
            regions: sharedDirtyRegions
          }
        }
      },
      {
        pids: [webPid, hostPid, gpuPid],
        specific_to_pid: gpuPid,
        categories: {
          IOSurface: {
            dirty: 0,
            swapped: 0,
            clean: sharedDirtyBytes,
            reclaimable: 0,
            wired: 0,
            regions: sharedDirtyRegions
          }
        }
      },
      {
        pids: [webPid, gpuPid],
        specific_to_pid: webPid,
        categories: {
          IOSurface: {
            dirty: 0,
            swapped: 0,
            clean: 0,
            reclaimable: sharedReclaimableBytes,
            wired: 0,
            regions: sharedReclaimableRegions
          }
        }
      },
      {
        pids: [webPid, gpuPid],
        specific_to_pid: gpuPid,
        categories: {
          IOSurface: {
            dirty: 0,
            swapped: 0,
            clean: 0,
            reclaimable: 0,
            wired: 0,
            regions: sharedReclaimableRegions
          }
        }
      }
    ],
    summary: {
      IOSurface: {
        dirty: sharedDirtyBytes + 128 * 1024,
        swapped: 0,
        clean: 0,
        reclaimable: sharedReclaimableBytes,
        wired: 0,
        // Notice: footprint summary sums per-PID shared region counts (3*13 + 2*6 + 1 = 52)
        regions: sharedDirtyRegions * 3 + sharedReclaimableRegions * 2 + 1
      }
    }
  });
}

const SAMPLE_VMMAP_WEB = `
Process:         com.apple.WebKit.WebContent [53587]
Date/Time:       2026-12-15 16:42:49.340 +0900
Launch Time:     2026-12-15 16:42:47.651 +0900
OS Version:      macOS 26.7.2 (25G332)

Physical footprint:         42.0M
Physical footprint (peak):  50.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced)
===========                     ======= ========    =====  ======= ========   ======    =====  =======
WebKit Malloc                     32.0M    12.0M    10.0M       0K       0K       0K       0K        5
owned unmapped (graphics)         48.0M    48.0M    32.0M       0K    16.0M       0K       0K       19
CoreAnimation                      256K     256K     256K       0K       0K       0K       0K        2
===========                     ======= ========    =====  ======= ========   ======    =====  =======
TOTAL                             80.3M    60.3M    42.3M       0K    16.0M       0K       0K       26
`;

const SAMPLE_CA_LAYER_TREE = `
(CALayer tree root
  (layer bounds [x: 0 y: 0 width: 1280 height: 820])
  (layer anchorPoint [x: 0 y: 0])
  (sublayers
    (
      (layer bounds [x: 0 y: 0 width: 0 height: 0])
      (sublayers
        (
          (layer bounds [x: 0 y: 0 width: 512 height: 512])
          (layer anchorPoint [x: 0 y: 0]))
        (
          (layer bounds [x: 0 y: 0 width: 512 height: 512])
          (layer position [x: 512 y: 0])
          (layer anchorPoint [x: 0 y: 0]))
        (
          (layer bounds [x: 0 y: 0 width: 256 height: 512])
          (layer position [x: 1024 y: 0])
          (layer anchorPoint [x: 0 y: 0]))))
    (
      (layer bounds [x: 0 y: 0 width: 1280 height: 48])
      (layer position [x: 640 y: 24]))
    (
      (layer bounds [x: 0 y: 0 width: 6 height: 807])
      (layer opacity 0))))
`;

const SAMPLE_SCROLLING_TREE = `
(scrolling tree
  (frame scrolling node
    (scrollable area size width=1280 height=820)
    (overflow scrolling node
      (scrollable area size width=960 height=760)
      (total content size width=960 height=144000))
    (sticky node
      (sticky-box-rect (0,0) width=960 height=48))
    (overflow scroll proxy node)))
`;

function makeCompleteSample(overrides = {}) {
  const fp = parseFootprintGraphicsBreakdown(
    makeSharedFootprintFixture({
      webPid: overrides.pid ?? 53587,
      sharedDirtyBytes: overrides.sharedDirtyBytes ?? 32 * MIB,
      sharedReclaimableBytes: overrides.sharedReclaimableBytes ?? 16 * MIB
    }),
    {
      webcontentPids: [overrides.pid ?? 53587],
      gpuPids: [53585],
      nativePid: 53548,
      networkingPids: [53586]
    }
  );
  const vm = parseVmmapGraphicsSummary(SAMPLE_VMMAP_WEB);
  const layers = parseCaLayerTree(SAMPLE_CA_LAYER_TREE, { displayScale: 2 });
  const scrolling = parseScrollingTree(SAMPLE_SCROLLING_TREE);
  const reasons = summarizeCompositingReasons({
    scrollingTree: scrolling,
    domReasons: {
      overflow_scroll: 2,
      position_sticky: 1,
      backdrop_filter: 1,
      contain_layout_style: 42
    },
    backingTileLayerCount: layers.backing_tile_layer_count,
    domNodeCount: 950,
    mountedTimelineRows: 42
  });

  const sample = buildAttributionSample({
    timestampUtc: overrides.timestampUtc ?? "2026-12-15T16:42:50.000Z",
    elapsedS: overrides.elapsedS ?? 10,
    checkpoint: overrides.checkpoint ?? "before",
    scenario: overrides.scenario ?? "timeline_3000_rows",
    displayScale: 2,
    processIdentity: {
      pid: overrides.pid ?? 53587,
      start_time: overrides.startTime ?? parseVmmapLaunchTime(SAMPLE_VMMAP_WEB)
    },
    footprintBreakdown: fp,
    vmmapSummary: vm,
    layers,
    compositingReasons: reasons,
    staticBaselineGraphicsBytes: overrides.staticBaselineGraphicsBytes ?? 8 * MIB
  });
  return overrides.patch ? { ...sample, ...overrides.patch } : sample;
}

test("required sample fields contract: fails closed if any required attribution field disappears", () => {
  assert.equal(ATTRIBUTION_SCHEMA_VERSION, 1);
  assert.ok(Array.isArray(REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS));
  assert.ok(REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS.length >= 8);

  const sample = makeCompleteSample();
  assert.doesNotThrow(() => validateAttributionSample(sample));

  // Deleting any top-level required field or nested required field must fail validation.
  const requiredPaths = [
    ["process_identity", "pid"],
    ["process_identity", "start_time"],
    ["process_identity", "identity_key"],
    ["memory", "physical_footprint_bytes"],
    ["memory", "dirty_bytes"],
    ["memory", "purgeable_bytes"],
    ["memory", "graphics_charge_bytes"],
    ["iosurface", "count"],
    ["iosurface", "bytes"],
    ["iosurface", "active_dirty_bytes"],
    ["iosurface", "reusable_purgeable_bytes"],
    ["iosurface", "dedup_method"],
    ["layers", "live_layer_count"],
    ["layers", "active_layer_count"],
    ["layers", "summed_layer_area_px2"],
    ["compositing_reasons", "by_reason"],
    ["retention_breakdown", "active_layers_bytes"],
    ["retention_breakdown", "reusable_buffers_bytes"],
    ["retention_breakdown", "unexplained_retention_bytes"]
  ];

  for (const [section, key] of requiredPaths) {
    const mutated = structuredClone(sample);
    delete mutated[section][key];
    assert.throws(
      () => validateAttributionSample(mutated),
      new RegExp(`${section}\\.${key}|missing required`, "i"),
      `deleting ${section}.${key} must fail validation`
    );
  }

  for (const topKey of ["process_identity", "memory", "iosurface", "layers", "compositing_reasons", "retention_breakdown"]) {
    const mutated = structuredClone(sample);
    delete mutated[topKey];
    assert.throws(
      () => validateAttributionSample(mutated),
      new RegExp(`${topKey}|missing required`, "i"),
      `deleting top-level ${topKey} must fail validation`
    );
  }

  // Legacy saved reports from before #2531 omitted display_link_callback_cadence; they stay readable.
  const legacy = structuredClone(sample);
  delete legacy.display_link_callback_cadence;
  assert.doesNotThrow(() => validateAttributionSample(legacy));
});

test("process replacement guard: detects changed PID or reused PID with new start_time and refuses merged series", () => {
  const s1 = makeCompleteSample({
    elapsedS: 0,
    checkpoint: "before",
    pid: 53587,
    startTime: "2026-12-15 16:42:47.651 +0900"
  });
  const s2 = makeCompleteSample({
    elapsedS: 30,
    checkpoint: "after_scroll",
    pid: 53587,
    startTime: "2026-12-15 16:42:47.651 +0900"
  });
  // Case A: new PID after WebContent crash/restart
  const s3 = makeCompleteSample({
    elapsedS: 60,
    checkpoint: "after_room_change",
    pid: 54012,
    startTime: "2026-12-15 16:43:45.102 +0900"
  });
  // Case B: OS reused the exact same PID (54012) with a later start_time
  const s4 = makeCompleteSample({
    elapsedS: 120,
    checkpoint: "after_idle_60s",
    pid: 54012,
    startTime: "2026-12-15 16:44:40.004 +0900"
  });

  const segmented = segmentSamplesByProcessIdentity([s1, s2, s3, s4]);
  assert.equal(segmented.generations.length, 3);
  assert.equal(segmented.process_replacements.length, 2);
  assert.equal(segmented.process_replacements[0].reason, "pid_changed");
  assert.equal(segmented.process_replacements[1].reason, "start_time_changed_same_pid");
  assert.equal(segmented.generations[0].sample_count, 2);
  assert.equal(segmented.generations[1].sample_count, 1);
  assert.equal(segmented.generations[2].sample_count, 1);

  // Regression guard: if a report silently merges samples from two identities
  // into one generation (or omits replacement records), validation MUST fail.
  const corruptedReport = analyzeComparisonReport({
    metadata: {
      fixture: "synthetic-3000-row-timeline",
      server: "local-http-disposable",
      window_size: "1280x820",
      display_scale: 2
    },
    staticControlSamples: [makeCompleteSample({ scenario: "static_control", elapsedS: 0, checkpoint: "before" })],
    timelineSamples: [s1, s2, s3]
  });
  assert.doesNotThrow(() => validateAttributionReport(corruptedReport));

  const mergedMisattributed = structuredClone(corruptedReport);
  mergedMisattributed.timeline.generations = [
    {
      generation_index: 0,
      identity_key: s1.process_identity.identity_key,
      pid: s1.process_identity.pid,
      start_time: s1.process_identity.start_time,
      sample_count: 3,
      checkpoints: ["before", "after_scroll", "after_room_change"]
    }
  ];
  mergedMisattributed.timeline.process_replacements = [];
  assert.throws(
    () => validateAttributionReport(mergedMisattributed),
    /replacement|mis-?attributed|identity/i
  );
});

test("shared IOSurface deduplication: prevents double counting of shared bytes and shared region counts", () => {
  const fp = parseFootprintGraphicsBreakdown(
    makeSharedFootprintFixture({
      sharedDirtyBytes: 32 * MIB,
      sharedDirtyRegions: 13,
      sharedReclaimableBytes: 16 * MIB,
      sharedReclaimableRegions: 6
    }),
    {
      webcontentPids: [53587],
      gpuPids: [53585],
      nativePid: 53548,
      networkingPids: [53586]
    }
  );

  assert.equal(fp.status, "available");
  assert.equal(fp.iosurface.dedup_method, "footprint_shared_dedup");
  // Shared 13 dirty regions (32 MiB) appear 3 times across {web, host, gpu}
  // and 6 reclaimable regions (16 MiB) appear 2 times across {web, gpu}.
  // Deduplicated WebContent-attributed counts/bytes MUST be 13 + 6 = 19 regions
  // and 32 + 16 = 48 MiB, NOT 3*13 + 2*6 = 51 regions or 3*32 + 2*16 = 128 MiB!
  assert.equal(fp.iosurface.active_dirty_count, 13);
  assert.equal(fp.iosurface.active_dirty_bytes, 32 * MIB);
  assert.equal(fp.iosurface.reusable_purgeable_count, 6);
  assert.equal(fp.iosurface.reusable_purgeable_bytes, 16 * MIB);
  assert.equal(fp.iosurface.count, 19);
  assert.equal(fp.iosurface.bytes, 48 * MIB);
  assert.ok(fp.iosurface.shared_overlap_deducted_count >= 2 * 13 + 6);
  assert.ok(fp.iosurface.shared_overlap_deducted_bytes >= 2 * 32 * MIB);

  // Regression guard: a sample whose iosurface.bytes or count was double-counted
  // (e.g. equal to raw_sum when overlap > 0, or active + reusable != bytes) MUST fail validation.
  const sample = makeCompleteSample();
  const doubleCountedBytes = structuredClone(sample);
  doubleCountedBytes.iosurface.bytes = doubleCountedBytes.iosurface.raw_sum_bytes;
  doubleCountedBytes.iosurface.active_dirty_bytes =
    doubleCountedBytes.iosurface.raw_sum_bytes - doubleCountedBytes.iosurface.reusable_purgeable_bytes;
  doubleCountedBytes.iosurface.shared_overlap_deducted_bytes = 0;
  assert.throws(() => validateAttributionSample(doubleCountedBytes), /double.?count|overlap|shared/i);

  const doubleCountedCount = structuredClone(sample);
  doubleCountedCount.iosurface.count = doubleCountedCount.iosurface.raw_sum_count;
  doubleCountedCount.iosurface.shared_overlap_deducted_count = 0;
  assert.throws(() => validateAttributionSample(doubleCountedCount), /double.?count|overlap|shared/i);
});

test("CALayer tree, scrolling tree, ps start time, and retention classification produce aggregates only", () => {
  const layers = parseCaLayerTree(SAMPLE_CA_LAYER_TREE, { displayScale: 2 });
  assert.equal(layers.status, "available");
  assert.equal(layers.live_layer_count, 7);
  // 1 root (1280x820) + 3 tiles (512x512, 512x512, 256x512) + 1 sticky (1280x48) = 5 active
  // (excludes 0x0 container and opacity=0 scrollbar layer)
  assert.equal(layers.active_layer_count, 5);
  assert.equal(layers.backing_tile_layer_count, 3);
  assert.ok(layers.summed_layer_area_px2 > 0);
  assert.equal(layers.summed_backing_tile_area_px2, 512 * 512 + 512 * 512 + 256 * 512);
  assert.equal(layers.estimated_backing_bytes_at_scale, layers.summed_backing_tile_area_px2 * 4 * 4);

  const scrolling = parseScrollingTree(SAMPLE_SCROLLING_TREE);
  assert.equal(scrolling.frame_scrolling_nodes, 1);
  assert.equal(scrolling.overflow_scrolling_nodes, 1);
  assert.equal(scrolling.sticky_nodes, 1);
  assert.equal(scrolling.scroll_proxy_nodes, 1);

  const psRows = parsePsWithStartTime(
    "53587 1 Tue Dec 15 16:42:47 2026 /System/Library/Frameworks/WebKit.framework/com.apple.WebKit.WebContent\n"
  );
  assert.equal(psRows.length, 1);
  assert.equal(psRows[0].pid, 53587);
  assert.equal(psRows[0].start_time, "Tue Dec 15 16:42:47 2026");

  const retention = classifyGraphicsRetention({
    graphicsChargeBytes: 40 * MIB,
    graphicsPurgeableBytes: 16 * MIB,
    estimatedActiveBackingBytes: 12 * MIB,
    staticBaselineGraphicsBytes: 8 * MIB
  });
  assert.equal(retention.status, "available");
  assert.equal(retention.active_layers_bytes, 12 * MIB);
  assert.equal(retention.reusable_buffers_bytes, 16 * MIB);
  // 40 MiB dirty graphics - max(12 MiB active layers, 8 MiB baseline) = 28 MiB unexplained retention
  assert.equal(retention.unexplained_retention_bytes, 28 * MIB);
});

test("comparison report includes limits of attribution, renders private-data-free Markdown, and CLI exposes --list", () => {
  assert.ok(Array.isArray(LIMITS_OF_ATTRIBUTION.cannot_separate));
  assert.ok(LIMITS_OF_ATTRIBUTION.cannot_separate.length >= 3);
  assert.ok(Array.isArray(LIMITS_OF_ATTRIBUTION.shared_iosurface_dedup_rules));
  assert.ok(LIMITS_OF_ATTRIBUTION.shared_iosurface_dedup_rules.length >= 2);

  const report = analyzeComparisonReport({
    metadata: {
      fixture: "synthetic-3000-row-timeline",
      server: "local-http-disposable",
      window_size: "1280x820",
      display_scale: 2
    },
    staticControlSamples: [
      makeCompleteSample({ scenario: "static_control", elapsedS: 0, checkpoint: "before", sharedDirtyBytes: 8 * MIB, sharedReclaimableBytes: 4 * MIB }),
      makeCompleteSample({ scenario: "static_control", elapsedS: 60, checkpoint: "after_idle_60s", sharedDirtyBytes: 8 * MIB, sharedReclaimableBytes: 4 * MIB })
    ],
    timelineSamples: [
      makeCompleteSample({ scenario: "timeline_3000_rows", elapsedS: 0, checkpoint: "before", sharedDirtyBytes: 16 * MIB, sharedReclaimableBytes: 8 * MIB }),
      makeCompleteSample({ scenario: "timeline_3000_rows", elapsedS: 20, checkpoint: "after_scroll", sharedDirtyBytes: 44 * MIB, sharedReclaimableBytes: 24 * MIB }),
      makeCompleteSample({ scenario: "timeline_3000_rows", elapsedS: 40, checkpoint: "after_leave_room_immediate", sharedDirtyBytes: 36 * MIB, sharedReclaimableBytes: 20 * MIB }),
      makeCompleteSample({ scenario: "timeline_3000_rows", elapsedS: 100, checkpoint: "after_idle_60s", sharedDirtyBytes: 28 * MIB, sharedReclaimableBytes: 18 * MIB })
    ]
  });

  assert.doesNotThrow(() => validateAttributionReport(report));
  assert.doesNotThrow(() => assertPrivateDataFree(report));

  const md = formatAttributionMarkdown(report);
  assert.doesNotThrow(() => assertPrivateDataFree(md));
  assert.match(md, /Limits of attribution/i);
  assert.match(md, /shared IOSurface/i);
  assert.match(md, /Unexplained retention/i);

  const listOut = execFileSync(process.execPath, [cliPath, "--list"], { encoding: "utf8" });
  assert.match(listOut, /graphics_charge_bytes/);
  assert.match(listOut, /process_identity/);
});

test("uninstrumented external app sampling reports unavailable layer counters honestly and rejects private data", () => {
  const fp = parseFootprintGraphicsBreakdown(makeSharedFootprintFixture(), {
    webcontentPids: [53587],
    gpuPids: [53585],
    nativePid: 53548,
    networkingPids: [53586]
  });
  const vm = parseVmmapGraphicsSummary(SAMPLE_VMMAP_WEB);
  const externalSample = buildAttributionSample({
    timestampUtc: "2026-12-15T16:45:00.000Z",
    elapsedS: 0,
    checkpoint: "live_sample_1",
    scenario: "live_app",
    displayScale: 2,
    processIdentity: { pid: 53587, start_time: vm.launch_time },
    footprintBreakdown: fp,
    vmmapSummary: vm,
    layers: null,
    compositingReasons: null
  });

  assert.doesNotThrow(() => validateAttributionSample(externalSample));
  assert.equal(externalSample.layers.status, "unavailable");
  assert.equal(externalSample.layers.live_layer_count, null);
  assert.equal(externalSample.layers.active_layer_count, null);
  assert.equal(externalSample.layers.summed_layer_area_px2, null);
  assert.equal(externalSample.compositing_reasons.status, "unavailable");
  assert.equal(externalSample.memory.graphics_charge_bytes, 32 * MIB);
  assert.equal(externalSample.iosurface.count, 19);

  // Private data guard must reject home directory paths or Matrix room IDs
  const leakedPath = structuredClone(externalSample);
  leakedPath.checkpoint = "/Users/example/private-room";
  assert.throws(() => validateAttributionSample(leakedPath), /Private-data guard/i);

  const leakedRoom = structuredClone(externalSample);
  leakedRoom.scenario = "!secretroom:matrix.org";
  assert.throws(() => validateAttributionSample(leakedRoom), /Private-data guard/i);
});

test("vmmap-only fallback reports purgeable/volatile graphics bytes without fabricating footprint dedup", () => {
  const vm = parseVmmapGraphicsSummary(SAMPLE_VMMAP_WEB);
  assert.equal(vm.status, "available");
  assert.equal(vm.launch_time, "2026-12-15 16:42:47.651 +0900");
  assert.equal(vm.purgeable_bytes, 16 * MIB);
  assert.equal(vm.graphics_volatile_bytes, 16 * MIB);
  assert.equal(vm.owned_unmapped_graphics_region_count, 19);

  const fallbackSample = buildAttributionSample({
    timestampUtc: "2026-12-15T16:46:00.000Z",
    elapsedS: 0,
    checkpoint: "before",
    scenario: "static_control",
    displayScale: 2,
    processIdentity: { pid: 53587, start_time: vm.launch_time },
    footprintBreakdown: null,
    vmmapSummary: vm,
    layers: parseCaLayerTree(SAMPLE_CA_LAYER_TREE, { displayScale: 2 }),
    compositingReasons: summarizeCompositingReasons({
      scrollingTree: parseScrollingTree(SAMPLE_SCROLLING_TREE),
      backingTileLayerCount: 3
    })
  });

  assert.doesNotThrow(() => validateAttributionSample(fallbackSample));
  assert.equal(fallbackSample.iosurface.dedup_method, "vmmap_summary_single_charge_bound");
  assert.equal(fallbackSample.iosurface.count, 19);
  assert.equal(fallbackSample.memory.purgeable_bytes, 16 * MIB);
});


test("--cycles defaults to 3, accepts N >= 3 in both forms, and rejects N < 3", () => {
  assert.equal(parseCliArgs([]).cycles, 3);
  assert.equal(parseCliArgs(["--cycles=5"]).cycles, 5);
  assert.equal(parseCliArgs(["--cycles", "4"]).cycles, 4);
  assert.throws(() => parseCliArgs(["--cycles=2"]), />= 3/);
  assert.throws(() => parseCliArgs(["--cycles", "0"]), />= 3/);
  assert.throws(() => parseCliArgs(["--cycles=abc"]), /integer/);
});

test("--compare rejects cycles that exceed Node's timer limit", () => {
  assert.equal(parseCliArgs(["--compare", "--cycles=71574"]).cycles, 71574);
  assert.throws(
    () => execFileSync(process.execPath, [cliPath, "--compare", "--cycles=71575", "--help"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"]
    }),
    { status: 1, stderr: /--cycles.*maximum is 71574.*2147483647 ms/ }
  );
  assert.equal(parseCliArgs(["--compare", "--cycles=71575", "--idle-seconds=0"]).cycles, 71575);
  assert.throws(
    () => parseCliArgs(["--compare", "--cycles=71574", "--idle-seconds=90,0"]),
    /--cycles.*maximum is 71573/
  );
});

test("display-link callback cadence parser aggregates synthetic intervals and reports unavailable without input", () => {
  const available = parseDisplayLinkCadence(
    JSON.stringify({
      status: "available",
      source: "cadisplaylink",
      duration_ms: 82,
      callback_count: 5,
      intervals_ms: [16, 16, 17, 33]
    })
  );
  assert.equal(available.status, "available");
  assert.equal(available.source, "cadisplaylink");
  assert.equal(available.interval_count, 4);
  assert.equal(available.callback_count, 5);
  assert.equal(available.mean_ms, 20.5);
  assert.equal(available.p50_ms, 16.5);
  assert.equal(available.max_ms, 33);
  assert.equal(available.long_interval_count, 1);
  assert.equal(available.long_interval_threshold_ms, 24.75);
  assert.equal(available.estimated_callbacks_per_second, 48.78);

  for (const missing of [null, undefined, "", "not-json", { status: "unavailable" }, { status: "available", intervals_ms: [] }]) {
    const u = parseDisplayLinkCadence(missing);
    assert.equal(u.status, "unavailable");
    assert.equal(u.p50_ms, null);
    assert.equal(u.long_interval_count, null);
  }
});

test("N-cycle aggregation and Markdown table render synthetic cycle samples deterministically", () => {
  const displayLinkCadence = (intervals) =>
    parseDisplayLinkCadence({
      status: "available",
      source: "cadisplaylink",
      intervals_ms: intervals
    });
  const timelineSamples = [
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "before",
      elapsedS: 0,
      sharedDirtyBytes: 16 * MIB,
      sharedReclaimableBytes: 8 * MIB
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_1_width",
      elapsedS: 10,
      sharedDirtyBytes: 20 * MIB,
      sharedReclaimableBytes: 10 * MIB,
      patch: { display_link_callback_cadence: displayLinkCadence([16, 17, 18, 32]) }
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_1_room",
      elapsedS: 12,
      sharedDirtyBytes: 24 * MIB,
      sharedReclaimableBytes: 12 * MIB
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_2_width",
      elapsedS: 20,
      sharedDirtyBytes: 28 * MIB,
      sharedReclaimableBytes: 14 * MIB,
      patch: { display_link_callback_cadence: displayLinkCadence([16, 16, 16, 16]) }
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_2_room",
      elapsedS: 22,
      sharedDirtyBytes: 30 * MIB,
      sharedReclaimableBytes: 16 * MIB
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_3_width",
      elapsedS: 30,
      sharedDirtyBytes: 32 * MIB,
      sharedReclaimableBytes: 18 * MIB,
      patch: { display_link_callback_cadence: displayLinkCadence([16, 48, 16, 16]) }
    }),
    makeCompleteSample({
      scenario: "timeline_3000_rows",
      checkpoint: "cycle_3_room",
      elapsedS: 32,
      sharedDirtyBytes: 34 * MIB,
      sharedReclaimableBytes: 20 * MIB
    })
  ];

  const cycles = summarizeCycles(timelineSamples);
  assert.equal(cycles.cycle_count, 3);
  assert.equal(cycles.steps.length, 6);
  assert.deepEqual(
    cycles.steps.map((r) => `${r.cycle}:${r.step}`),
    ["1:width", "1:room", "2:width", "2:room", "3:width", "3:room"]
  );
  assert.equal(cycles.steps[0].iosurface_resident_bytes, 30 * MIB);
  assert.equal(cycles.steps[0].iosurface_reusable_bytes, 10 * MIB);
  assert.equal(cycles.steps[0].webcontent_graphics_bytes, 20 * MIB);
  assert.equal(cycles.steps[0].display_link_callback_cadence.status, "available");
  assert.equal(cycles.steps[0].display_link_callback_cadence.long_interval_count, 1);
  assert.equal(cycles.steps[1].display_link_callback_cadence.status, "unavailable");
  assert.equal(cycles.steps[5].iosurface_resident_bytes, 54 * MIB);
  assert.equal(cycles.steps[5].iosurface_reusable_bytes, 20 * MIB);
  assert.equal(cycles.steps[5].webcontent_graphics_bytes, 34 * MIB);

  const report = analyzeComparisonReport({
    metadata: {
      fixture: "synthetic-3000-row-timeline",
      server: "local-http-disposable",
      window_size: "1280x820",
      display_scale: 2,
      git_sha: "abc1234",
      cycles: 3,
      width_sequence: [1440, 960, 1120, 1280],
      room_sequence: ["Room A", "Room B", "Room A"]
    },
    staticControlSamples: [
      makeCompleteSample({ scenario: "static_control", elapsedS: 0, checkpoint: "before" })
    ],
    timelineSamples
  });
  assert.equal(report.cycles.cycle_count, 3);
  assert.deepEqual(report.webkit_frame_pacing, { status: "unavailable" });
  assert.doesNotThrow(() => validateAttributionReport(report));

  const md = formatAttributionMarkdown(report);
  assert.doesNotThrow(() => assertPrivateDataFree(md));
  assert.match(md, /WebKit frame pacing:\*\* unavailable/);
  assert.match(md, /\*\*Cycles \(N\):\*\* 3/);
  assert.match(md, /Width sequence per cycle:\*\* `1440 -> 960 -> 1120 -> 1280`/);
  assert.match(md, /Room sequence per cycle:\*\* `Room A -> Room B -> Room A`/);
  assert.match(md, /Revision:\*\* `abc1234`/);
  assert.match(
    md,
    /\| Cycle \| Step \| IOSurface resident \| IOSurface reusable \| WebContent graphics \| Display-link callback cadence/
  );
  assert.match(md, /\| 1 \| `width` \| 30\.0 MiB \| 10\.0 MiB \| 20\.0 MiB \| .*long 1\) \|/);
  assert.match(md, /\| 1 \| `room` \| 36\.0 MiB \| 12\.0 MiB \| 24\.0 MiB \| unavailable \|/);
  assert.match(md, /\| 3 \| `room` \| 54\.0 MiB \| 20\.0 MiB \| 34\.0 MiB \| unavailable \|/);

  const dir = mkdtempSync(join(tmpdir(), "koushi-wk-legacy-"));
  try {
    const path = join(dir, "legacy.json");
    const legacy = JSON.stringify(report).replaceAll('"display_link_callback_cadence"', '"frame_pacing"');
    writeFileSync(path, legacy);
    for (const flag of ["--analyze", "--render-md"]) {
      const json = execFileSync(process.execPath, [cliPath, `${flag}=${path}`, "--json"], { encoding: "utf8" });
      assert.deepEqual(JSON.parse(json).webkit_frame_pacing, { status: "unavailable" });
      assert.doesNotMatch(json, /"frame_pacing"/);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("runner checkpoint parser couples Swift display_link_callback_cadence_json and cycle checkpoints into cycle rows", () => {
  const dir = mkdtempSync(join(tmpdir(), "koushi-wk-checkpoints-"));
  try {
    const writeCheckpoint = (idx, checkpoint, displayLinkCadence) => {
      const raw = {
        index: idx,
        checkpoint,
        scenario: "timeline_3000_rows",
        timestamp_utc: "2026-12-20T00:00:00.000Z",
        elapsed_s: idx * 10,
        display_scale: 2,
        host_pid: 53548,
        web_pid: 53587,
        gpu_pid: 53585,
        net_pid: 53586,
        ps_lstart: "Tue Dec 15 16:42:47 2026",
        footprint_json: makeSharedFootprintFixture(),
        vmmap_web_summary: SAMPLE_VMMAP_WEB,
        ca_layer_tree: SAMPLE_CA_LAYER_TREE,
        scrolling_tree: SAMPLE_SCROLLING_TREE,
        dom_probe_json: JSON.stringify({
          dom_node_count: 10,
          mounted_timeline_rows: 2,
          dom_reasons: { overflow_scroll: 1 }
        }),
        ...(displayLinkCadence === undefined
          ? { frame_pacing_json: JSON.stringify({ status: "available", source: "cadisplaylink", intervals_ms: [16, 16] }) }
          : { display_link_callback_cadence_json: JSON.stringify(displayLinkCadence) })
      };
      const file = `checkpoint-${String(idx).padStart(2, "0")}-${checkpoint}.json`;
      writeFileSync(join(dir, file), JSON.stringify(raw), "utf8");
    };
    writeCheckpoint(1, "cycle_1_width", {
      status: "available",
      source: "cadisplaylink",
      duration_ms: 50,
      callback_count: 4,
      intervals_ms: [16, 16, 17]
    });
    writeCheckpoint(2, "cycle_1_room");

    const samples = parseRunnerCheckpoints(dir, 0);
    assert.equal(samples.length, 2);
    assert.equal(samples[0].display_link_callback_cadence.status, "available");
    assert.equal(samples[0].display_link_callback_cadence.p50_ms, 16);
    assert.equal(samples[1].display_link_callback_cadence.status, "unavailable");

    const cycles = summarizeCycles(samples);
    assert.equal(cycles.cycle_count, 1);
    assert.equal(cycles.steps.length, 2);
    assert.equal(cycles.steps[0].step, "width");
    assert.equal(cycles.steps[0].display_link_callback_cadence.status, "available");
    assert.equal(cycles.steps[1].step, "room");
    assert.equal(cycles.steps[1].display_link_callback_cadence.status, "unavailable");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});


test("runner checkpoint parser orders checkpoints by numeric index past 99", () => {
  const dir = mkdtempSync(join(tmpdir(), "koushi-wk-checkpoints-"));
  try {
    const writeCheckpoint = (idx) => {
      const raw = {
        index: idx,
        checkpoint: `cycle_${idx}_width`,
        scenario: "timeline_3000_rows",
        timestamp_utc: "2026-12-20T00:00:00.000Z",
        elapsed_s: idx * 10,
        display_scale: 2,
        host_pid: 53548,
        web_pid: 53587,
        gpu_pid: 53585,
        net_pid: 53586,
        ps_lstart: "Tue Dec 15 16:42:47 2026",
        footprint_json: makeSharedFootprintFixture(),
        vmmap_web_summary: SAMPLE_VMMAP_WEB,
        ca_layer_tree: SAMPLE_CA_LAYER_TREE,
        scrolling_tree: SAMPLE_SCROLLING_TREE,
        dom_probe_json: JSON.stringify({
          dom_node_count: 10,
          mounted_timeline_rows: 2,
          dom_reasons: { overflow_scroll: 1 }
        })
      };
      // Mirrors Swift's "%02d": index 100 keeps three digits and sorts before "11" as text.
      const file = `checkpoint-${String(idx).padStart(2, "0")}-${raw.checkpoint}.json`;
      writeFileSync(join(dir, file), JSON.stringify(raw), "utf8");
    };
    for (const idx of [9, 10, 11, 100]) writeCheckpoint(idx);

    const samples = parseRunnerCheckpoints(dir, 0);
    assert.deepEqual(
      samples.map((s) => s.checkpoint),
      ["cycle_9_width", "cycle_10_width", "cycle_11_width", "cycle_100_width"]
    );
    assert.deepEqual(
      samples.map((s) => s.elapsed_s),
      [90, 100, 110, 1000]
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
