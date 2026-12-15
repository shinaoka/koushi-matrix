import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { generateDeterministicSyntheticMp4 } from "./desktop-macos-native-heap-workload.mjs";
import {
  ATTRIBUTION_SCHEMA_VERSION,
  INSTRUMENTATION_LIMITS,
  REQUIRED_PHASES,
  buildCheckpointMetrics,
  computePhaseAndPostIdleDeltas,
  generateSyntheticMessage,
  parseHeapDiffSummary,
  parseHeapZones,
  parseMallocHistoryCallTree,
  parseVmmapRegionBreakdown,
  sanitizeCallTreeFrame,
  validateAttributionReport
} from "./lib/macos-native-heap-attribution.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const SAMPLE_VMMAP_SUMMARY = `
Physical footprint:         142.5M
Physical footprint (peak):  288.0M
Logical footprint:          150.0M

                                VIRTUAL RESIDENT    DIRTY  SWAPPED VOLATILE   NONVOL    EMPTY   REGION
REGION TYPE                        SIZE     SIZE     SIZE     SIZE     SIZE     SIZE     SIZE    COUNT (non-coalesced)
===========                     ======= ========    =====  ======= ========   ======    =====  =======
MALLOC_TINY                       16.0M    12.0M    10.0M     2.0M       0K       0K       0K       16
MALLOC_SMALL                      64.0M    24.0M    20.0M     4.0M       0K       0K       0K       12
MALLOC_MEDIUM                    128.0M    36.0M    30.0M     6.0M       0K       0K       0K        8
MALLOC_LARGE                      32.0M    18.0M    16.0M     2.0M       0K       0K       0K        4
MALLOC_LARGE (empty)              48.0M    10.0M     8.0M    12.0M       0K       0K       0K        6
MALLOC_LARGE_REUSABLE             16.0M     4.0M     4.0M     1.0M       0K       0K       0K        2
MALLOC_REALLOC                    12.0M     6.0M     5.0M     3.0M       0K       0K       0K        3
SQLite page cache                 16.0M     8.0M     8.0M       0K       0K       0K       0K        4
MallocStackLogging                64.0M    22.0M    20.0M     2.0M       0K       0K       0K        2
Performance tool data            256.0M   193.7M   193.7M       0K       0K       0K       0K        1
mapped file                      120.0M    40.0M     1.0M       0K       0K       0K       0K       80
===========                     ======= ========    =====  ======= ========   ======    =====  =======
TOTAL                            516.0M   180.0M   122.0M    32.0M       0K       0K       0K      137
`;

const SAMPLE_HEAP_S = `
Process 12345: 42000 nodes malloced for 34000 KB
All zones: 42000 nodes (34816000 bytes)
`;

const SAMPLE_HEAP_Z = `
Zone DefaultMallocZone_0x104000000: 38000 nodes (31000000 bytes)
Zone MallocHelperZone_0x104004000: 4000 nodes (3816000 bytes)
All zones: 42000 nodes (34816000 bytes)
`;

const SAMPLE_HEAP_DIFF = `
Process 12345: 1200 nodes malloced for 5120 KB
All zones: 1200 nodes (5242880 bytes)
   COUNT      BYTES       AVG   CLASS_NAME                                       TYPE
   =====      =====       ===   ==========                                       ====
     800    4194304    5242.9   non-object                                       C
     400    1048576    2621.4   CFData (store)                                   CoreFoundation
`;

const SAMPLE_MALLOC_HISTORY = `
malloc_history Report Version:  2.0
Call graph:
    120 (32.0M) << TOTAL >>
      24 (24.0M) koushi_desktop::media_download::protocol_response (in koushi-desktop) + 312  [0x104567890]
        24 (24.0M) std::fs::read (in koushi-desktop) + 88  [0x104567100]
      96 (8.0M) matrix_sdk_search::encrypted::encrypted_dir::read_slice (in koushi-desktop) + 144  [0x104599000]
        96 (8.0M) tantivy::directory::Directory::open_read (in koushi-desktop) + 44  [0x104599200]
Total number in stack (recursive counted multiple, when >=5):
`;

test("fixture JSON defines all required workload phases deterministically", () => {
  const fixturePath = join(repoRoot, "scripts", "fixtures", "macos-native-heap-workload.json");
  const fixture = JSON.parse(readFileSync(fixturePath, "utf8"));
  assert.equal(fixture.schema_version, 1);
  assert.equal(fixture.server, "tuwunel");
  const ids = fixture.phases.map((p) => p.id);
  for (const required of REQUIRED_PHASES) {
    assert.ok(ids.includes(required), `fixture missing phase ${required}`);
  }
  // Message generation must be 100% deterministic for fixed seed and index
  const a = generateSyntheticMessage(24, { phase: "sync", markerEvery: 25, seed: fixture.prng_seed });
  const b = generateSyntheticMessage(24, { phase: "sync", markerEvery: 25, seed: fixture.prng_seed });
  assert.equal(a, b);
  assert.ok(a.includes("marker-0025"));
  // Golden output pinning the seed-25052026 PRNG sequence across processes/versions.
  assert.equal(
    a,
    "synthetic-sync seq=0025 timeline encrypted merges メモリ計測 footprint メモリ計測 native allocator footprint メモリ計測 segment segment encrypted footprint hex=15efef5605ba2068 marker-0025"
  );
  // Golden MP4 prefix hash (16 MiB workload uses seed 25052026 + 300).
  const mp4Prefix = generateDeterministicSyntheticMp4(4096, fixture.prng_seed + 300);
  assert.equal(
    createHash("sha256").update(mp4Prefix).digest("hex"),
    "a5bdeaa7ab42bf9be2f9d8765ed026a2fb41c84349a692c916ebbfda7c7e84fc"
  );
});

test("parseVmmapRegionBreakdown extracts MALLOC regions, empty large+realloc, SQLite, and stack-logging VM", () => {
  const parsed = parseVmmapRegionBreakdown(SAMPLE_VMMAP_SUMMARY);
  assert.equal(parsed.status, "available");
  assert.equal(parsed.summary.physical_footprint_bytes, Math.round(142.5 * 1024 * 1024));
  assert.equal(parsed.summary.physical_footprint_peak_bytes, Math.round(288.0 * 1024 * 1024));
  // MALLOC_LARGE (empty): 8+12=20M, MALLOC_LARGE_REUSABLE: 4+1=5M, MALLOC_REALLOC: 5+3=8M -> 33M
  assert.equal(
    parsed.summary.empty_large_realloc_dirty_plus_swapped_bytes,
    33 * 1024 * 1024
  );
  assert.equal(parsed.sqlite_page_cache_bytes, 8 * 1024 * 1024);
  // macOS 26 labels stack-logging VM as "Performance tool data", counted with MallocStackLogging.
  assert.equal(
    parsed.stack_logging_bytes,
    Math.round(22 * 1024 * 1024) + Math.round(193.7 * 1024 * 1024)
  );
  assert.ok(parsed.regions.some((r) => r.region_type === "Performance tool data"));
  assert.ok(parsed.malloc_regions["MALLOC_LARGE (empty)"]);
  assert.ok(parsed.malloc_regions["MALLOC_REALLOC"]);
});

test("parseHeapZones and parseHeapDiffSummary sanitize zone addresses and extract deltas", () => {
  const zones = parseHeapZones(SAMPLE_HEAP_Z);
  assert.equal(zones.status, "available");
  assert.equal(zones.zones.length, 2);
  assert.equal(zones.zones[0].zone, "DefaultMallocZone");
  assert.equal(zones.total_bytes, 34816000);

  const diff = parseHeapDiffSummary(SAMPLE_HEAP_DIFF);
  assert.equal(diff.status, "available");
  assert.equal(diff.delta_bytes, 5242880);
  assert.equal(diff.delta_allocations, 1200);
  assert.equal(diff.top_buckets.length, 2);
  assert.equal(diff.top_buckets[0].bytes, 4194304);
});

test("parseMallocHistoryCallTree extracts top sites and strips raw hex addresses and paths", () => {
  const tree = parseMallocHistoryCallTree(SAMPLE_MALLOC_HISTORY);
  assert.equal(tree.status, "available");
  assert.equal(tree.total_calls, 120);
  assert.equal(tree.total_bytes, 32 * 1024 * 1024);
  assert.equal(tree.sites.length, 2);
  assert.equal(tree.sites[0].bytes, 24 * 1024 * 1024);
  assert.ok(tree.sites[0].symbol.includes("koushi_desktop::media_download::protocol_response"));
  assert.ok(!tree.sites[0].symbol.includes("0x104567890"));
  assert.equal(
    sanitizeCallTreeFrame("fn (/Users/alice/src/lib.rs:42) [0x100abc]"),
    "fn (<path>)"
  );
});

test("buildCheckpointMetrics, phase/post-idle deltas, and validateAttributionReport enforce contract", () => {
  const checkpoints = REQUIRED_PHASES.map((phase, idx) =>
    buildCheckpointMetrics({
      phase,
      label: `0${idx + 1}_${phase}`,
      elapsed_seconds: idx * 30,
      vmmapSummaryText: SAMPLE_VMMAP_SUMMARY,
      heapSummaryText: SAMPLE_HEAP_S,
      heapZonesText: SAMPLE_HEAP_Z,
      heapDiffText: idx > 0 ? SAMPLE_HEAP_DIFF : "",
      callTreeText: SAMPLE_MALLOC_HISTORY,
      highWaterCallTreeText: SAMPLE_MALLOC_HISTORY
    })
  );
  const { phase_deltas, post_idle_deltas } = computePhaseAndPostIdleDeltas(checkpoints);
  assert.equal(phase_deltas.length, REQUIRED_PHASES.length - 1);
  assert.equal(post_idle_deltas.length, REQUIRED_PHASES.length - 1);

  const report = {
    schema_version: ATTRIBUTION_SCHEMA_VERSION,
    run_label: "unit-test",
    fixture_id: "synthetic-native-heap-2505-v1",
    git_sha: "7703080ef",
    sdk_sha: "62752c89a",
    platform: { os: "darwin", arch: "arm64", macos_version: "26" },
    stack_logging_mode: "full",
    instrumentation: INSTRUMENTATION_LIMITS,
    phase_metadata: {},
    checkpoints,
    phase_deltas,
    post_idle_deltas
  };

  const validated = validateAttributionReport(report);
  assert.equal(validated.ok, true);

  // Missing a required phase must fail closed
  assert.throws(
    () => validateAttributionReport({ ...report, checkpoints: checkpoints.slice(0, 3) }),
    /missing required phases/
  );
});
