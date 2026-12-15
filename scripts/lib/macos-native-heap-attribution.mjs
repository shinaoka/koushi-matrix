// Pure parsing, generation-diff, call-tree attribution, VM region breakdown,
// phase-delta calculation, and private-data-free validation for macOS native
// heap attribution (#2505, Refs #2503).
//
// Reuses core parsers and privacy checks from scripts/lib/macos-memory-parser.mjs.
// Zero external dependencies; runs identically across macOS, Linux, and Windows.

import {
  MIB,
  assertPrivateDataFree,
  parseFootprintJson,
  parseHeapSummary,
  parseMacSizeToBytes,
  parseVmmapSummary
} from "./macos-memory-parser.mjs";

export const ATTRIBUTION_SCHEMA_VERSION = 1;
export const REQUIRED_PHASES = Object.freeze([
  "baseline",
  "sync",
  "index_replay",
  "edits",
  "merges",
  "media",
  "idle"
]);

export const INSTRUMENTATION_LIMITS = Object.freeze({
  instruments_templates_available: false,
  launchctl_procinfo_available: false,
  webkit_helper_roles_scope: "unattributed_out_of_scope_for_2505",
  cli_substitution: Object.freeze({
    allocations_sites_and_lifetimes: "MallocStackLoggingNoCompact=1 + malloc_history -callTree -invert / -highWaterMark / -allBySize",
    generations_and_phase_diffs: "leaks --outputGraph=<memgraph> --fullStackHistory per phase + heap -s --diffFrom=<prev.memgraph>",
    vm_tracker_regions: "vmmap --summary + full vmmap <pid> + vmmap -stacks",
    live_heap: "heap -s + heap -z",
    footprint_and_peak: "footprint -j + vmmap --summary Physical footprint / Physical footprint (peak)"
  }),
  limits: Object.freeze([
    "Instruments Allocations and VM Tracker templates (xctrace) are unavailable on CommandLineTools-only macOS hosts without Xcode.app.",
    "launchctl procinfo requires root privileges on macOS, so PPID=1 WebKit helper processes (WebContent, GPU, Networking) remain unattributed and fail closed as partial/unavailable here; WebKit graphics attribution belongs to #2504.",
    "MallocStackLogging records malloc/calloc/realloc/free call stacks and VM allocations inside libmalloc/VM hooks, but cannot attribute kernel-managed compressed/swapped page residency inside already-freed MALLOC_LARGE (empty) / MALLOC_LARGE_REUSABLE / MALLOC_REALLOC regions back to the specific historical allocation site after free.",
    "MallocStackLoggingNoCompact adds stack-log bookkeeping overhead in a separate MallocStackLogging VM region; quantitative footprint/peak comparisons must account for or separate the MallocStackLogging VM region and/or pair with non-logged control runs.",
    "heap -s --diffFrom compares live allocations surviving between two memgraph snapshots (analogous to Instruments Generations), but transient allocations freed between snapshots only appear in malloc_history -highWaterMark or -allEvents rather than the surviving diff."
  ])
});

/**
 * Deterministic PRNG (Mulberry32) so synthetic message and binary fixtures are
 * bit-for-bit identical across runs.
 */
export function createDeterministicPrng(seed) {
  let state = (Number(seed) >>> 0) || 1;
  return function nextUint32() {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0);
  };
}

/**
 * Generate a deterministic synthetic message body with mixed English, Japanese
 * CJK, hex tokens, and optional marker tokens for search/edit/merge workloads.
 */
export function generateSyntheticMessage(index, { phase = "sync", markerEvery = 25, seed = 25052026 } = {}) {
  const rng = createDeterministicPrng((seed ^ ((index + 1) * 2654435761)) >>> 0);
  const words = [
    "synthetic", "timeline", "encrypted", "segment", "posting", "merges",
    "replay", "allocator", "footprint", "buffer", "cache", "native",
    "日本語検索テスト", "日本語マージ", "履歴再インデックス", "メモリ計測"
  ];
  const parts = [];
  for (let i = 0; i < 14; i += 1) {
    parts.push(words[rng() % words.length]);
  }
  const hex = `${rng().toString(16).padStart(8, "0")}${rng().toString(16).padStart(8, "0")}`;
  const marker =
    markerEvery > 0 && (index + 1) % markerEvery === 0
      ? ` marker-${String(index + 1).padStart(4, "0")}`
      : "";
  return `synthetic-${phase} seq=${String(index + 1).padStart(4, "0")} ${parts.join(" ")} hex=${hex}${marker}`;
}

/**
 * Parse every VM region row from `vmmap --summary <pid>` output.
 * Reuses `parseVmmapSummary` for top-level footprint/peak/empty-large metrics,
 * and adds the full per-region breakdown (MALLOC zones, SQLite, mapped file,
 * MallocStackLogging, etc.) needed to separate allocator retention from live
 * structures and stack-logging overhead.
 */
export function parseVmmapRegionBreakdown(vmmapSummaryText) {
  const summary = parseVmmapSummary(vmmapSummaryText);
  if (summary.status !== "available") {
    return {
      status: summary.status,
      summary,
      regions: [],
      malloc_regions: {},
      stack_logging_bytes: null,
      sqlite_page_cache_bytes: null,
      mapped_file_bytes: null
    };
  }

  const lines = String(vmmapSummaryText).split(/\r?\n/);
  let dividerIdx = -1;
  for (let i = 1; i < lines.length; i += 1) {
    if (/^\s*===+\s+===+/.test(lines[i]) && lines[i - 1].toUpperCase().includes("REGION TYPE")) {
      dividerIdx = i;
      break;
    }
  }

  const regions = [];
  if (dividerIdx >= 1) {
    const divider = lines[dividerIdx];
    const header1 = lines[dividerIdx - 1] ?? "";
    const header0 =
      dividerIdx >= 2 && /VIRTUAL|RESIDENT|DIRTY|SWAPPED/i.test(lines[dividerIdx - 2])
        ? lines[dividerIdx - 2]
        : "";
    const spans = [...divider.matchAll(/=+/g)].map((m) => ({
      start: m.index,
      end: m.index + m[0].length
    }));
    const columns = spans.map((span, idx) => {
      const left = idx === 0 ? 0 : spans[idx - 1].end;
      const right =
        idx === spans.length - 1
          ? Math.max(span.end, header1.length, header0.length)
          : span.end;
      const label = `${header0.slice(left, right).trim()} ${header1.slice(left, right).trim()}`
        .trim()
        .toUpperCase();
      let kind = "other";
      if (idx === 0 || label.includes("REGION TYPE")) kind = "region_type";
      else if (label.includes("VIRTUAL")) kind = "virtual";
      else if (label.includes("RESIDENT")) kind = "resident";
      else if (label.includes("DIRTY")) kind = "dirty";
      else if (label.includes("SWAPPED")) kind = "swapped";
      else if (label.includes("COUNT") && !label.includes("ALLOCATION")) kind = "count";
      return { index: idx, start: span.start, end: span.end, kind };
    });

    const dataCols = columns.slice(1);
    const lastCol = dataCols[dataCols.length - 1];

    for (let i = dividerIdx + 1; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line.trim()) {
        if (regions.length > 0) break;
        continue;
      }
      if (/^\s*===+/.test(line)) continue;
      const tokens = [...line.matchAll(/\S+/g)].map((m) => ({
        text: m[0],
        start: m.index,
        end: m.index + m[0].length
      }));
      if (tokens.length < 2) continue;

      const assigned = new Map();
      const labelTokens = [];
      let maxColIdx = Infinity;
      for (let t = tokens.length - 1; t >= 0; t -= 1) {
        const tok = tokens[t];
        if (assigned.size === 0 && tok.start > lastCol.end + 2) continue;
        if (tok.end <= dataCols[0].start) {
          labelTokens.push(tok);
          continue;
        }
        let best = null;
        let bestDist = Infinity;
        for (const col of dataCols) {
          if (col.index >= maxColIdx || assigned.has(col.index)) continue;
          if (tok.end > col.start && tok.end <= col.end + 2) {
            const dist = Math.abs(tok.end - col.end);
            if (dist < bestDist) {
              bestDist = dist;
              best = col;
            }
          }
        }
        if (best) {
          assigned.set(best.index, tok.text);
          maxColIdx = best.index;
        } else if (maxColIdx <= dataCols[0].index) {
          labelTokens.push(tok);
        }
      }
      labelTokens.reverse();
      const regionType = labelTokens.map((t) => t.text).join(" ").trim();
      if (!regionType || /^TOTAL/i.test(regionType)) continue;

      const byKind = {};
      for (const col of dataCols) {
        const raw = assigned.get(col.index);
        if (raw !== undefined) byKind[col.kind] = raw;
      }
      const dirtyBytes = byKind.dirty !== undefined ? parseMacSizeToBytes(byKind.dirty) : null;
      const swappedBytes = byKind.swapped !== undefined ? parseMacSizeToBytes(byKind.swapped) : null;
      const residentBytes =
        byKind.resident !== undefined ? parseMacSizeToBytes(byKind.resident) : null;
      const virtualBytes =
        byKind.virtual !== undefined ? parseMacSizeToBytes(byKind.virtual) : null;
      const count = byKind.count !== undefined && /^\d+$/.test(byKind.count)
        ? Number(byKind.count)
        : null;

      regions.push({
        region_type: regionType,
        count,
        virtual_bytes: virtualBytes,
        resident_bytes: residentBytes,
        dirty_bytes: dirtyBytes,
        swapped_bytes: swappedBytes,
        dirty_plus_swapped_bytes:
          dirtyBytes !== null && swappedBytes !== null ? dirtyBytes + swappedBytes : null
      });
    }
  }

  const mallocRegions = {};
  let stackLoggingBytes = 0;
  let sqlitePageCacheBytes = 0;
  let mappedFileBytes = 0;

  for (const r of regions) {
    const key = r.region_type;
    const lower = key.toLowerCase();
    const ds = r.dirty_plus_swapped_bytes ?? 0;
    if (lower.startsWith("malloc_") || lower.startsWith("malloc ")) {
      mallocRegions[key] = {
        dirty_bytes: r.dirty_bytes,
        swapped_bytes: r.swapped_bytes,
        dirty_plus_swapped_bytes: r.dirty_plus_swapped_bytes,
        resident_bytes: r.resident_bytes,
        virtual_bytes: r.virtual_bytes,
        count: r.count
      };
    } else if (
      lower.includes("mallocstacklogging") ||
      lower.includes("malloc stack logging") ||
      lower === "stack logging" ||
      lower === "performance tool data"
    ) {
      stackLoggingBytes += ds;
    } else if (lower === "sqlite page cache") {
      sqlitePageCacheBytes += ds;
    } else if (lower === "mapped file") {
      mappedFileBytes += ds;
    }
  }

  return {
    status: "available",
    summary,
    regions,
    malloc_regions: mallocRegions,
    stack_logging_bytes: stackLoggingBytes,
    sqlite_page_cache_bytes: sqlitePageCacheBytes,
    mapped_file_bytes: mappedFileBytes
  };
}

/**
 * Parse `heap -z <pid>` output into per-zone live allocation statistics.
 * Never retains raw addresses or private payloads.
 */
export function parseHeapZones(heapZText) {
  if (typeof heapZText !== "string" || !heapZText.trim()) {
    return { status: "unavailable", zones: [], total_bytes: null, total_nodes: null };
  }
  const zones = [];
  const zoneRe = /^Zone\s+([^:\n]+):\s+(\d+)\s+nodes\s+\((\d+)\s+bytes\)/gim;
  for (const match of heapZText.matchAll(zoneRe)) {
    const rawName = match[1].trim().replace(/_0x[0-9a-f]+/gi, "");
    const nodes = Number(match[2]);
    const bytes = Number(match[3]);
    if (Number.isFinite(nodes) && Number.isFinite(bytes)) {
      zones.push({
        zone: sanitizeSymbolToken(rawName),
        nodes,
        bytes
      });
    }
  }
  const allMatch = /^All zones:\s+(\d+)\s+nodes\s+\((\d+)\s+bytes\)/im.exec(heapZText);
  const totalNodes = allMatch ? Number(allMatch[1]) : zones.reduce((a, z) => a + z.nodes, 0);
  const totalBytes = allMatch ? Number(allMatch[2]) : zones.reduce((a, z) => a + z.bytes, 0);

  if (zones.length === 0 && !allMatch) {
    return { status: "failed", zones: [], total_bytes: null, total_nodes: null };
  }
  return {
    status: "available",
    zones: zones.sort((a, b) => b.bytes - a.bytes),
    total_bytes: totalBytes,
    total_nodes: totalNodes
  };
}

/**
 * Parse `heap -s --diffFrom=<prev.memgraph> <curr.memgraph>` generation diff.
 */
export function parseHeapDiffSummary(heapDiffText) {
  if (typeof heapDiffText !== "string" || !heapDiffText.trim()) {
    return {
      status: "unavailable",
      delta_bytes: null,
      delta_allocations: null,
      top_buckets: []
    };
  }
  const parsedSummary = parseHeapSummary(heapDiffText);
  const topBuckets = [];
  const lines = heapDiffText.split(/\r?\n/);
  let inTable = false;
  for (const line of lines) {
    if (/^\s*COUNT\s+BYTES\s+AVG/i.test(line)) {
      inTable = true;
      continue;
    }
    if (!inTable) continue;
    if (/^\s*===+/.test(line)) continue;
    if (!line.trim()) {
      if (topBuckets.length > 0) break;
      continue;
    }
    const rowMatch = /^\s*(\d+)\s+(\d+)\s+[\d.]+\s+(.+?)\s*$/.exec(line);
    if (!rowMatch) continue;
    const count = Number(rowMatch[1]);
    const bytes = Number(rowMatch[2]);
    const label = sanitizeSymbolToken(rowMatch[3]);
    if (!Number.isFinite(count) || !Number.isFinite(bytes)) continue;
    if (topBuckets.length < 15) {
      topBuckets.push({ label, count, bytes });
    }
  }

  return {
    status: parsedSummary.status,
    delta_bytes: parsedSummary.live_heap_bytes,
    delta_allocations: parsedSummary.live_allocation_count,
    top_buckets: topBuckets
  };
}

/**
 * Parse `malloc_history <memgraph> -callTree -invert` (or `-highWaterMark`)
 * into sanitized top allocation sites. Strips all memory addresses, file paths,
 * and private identifiers.
 */
export function parseMallocHistoryCallTree(text, { maxSites = 20 } = {}) {
  if (typeof text !== "string" || !text.trim()) {
    return { status: "unavailable", total_bytes: null, total_calls: null, sites: [] };
  }
  if (/Call graph:/i.test(text) === false && !/\d+\s+\([\d.]+\s*[KMGT]?B\)/.test(text)) {
    return { status: "failed", total_bytes: null, total_calls: null, sites: [] };
  }

  const lines = text.split(/\r?\n/);
  let inGraph = false;
  let totalCalls = null;
  let totalBytes = null;
  const rawEntries = [];

  // Example line in inverted callTree:
  //   123 (45.2M) << TOTAL >>
  //     42 (18.4M) koushi_desktop::media_download::protocol_response (in koushi-desktop) + 312
  const entryRe = /^([\s|+!:]*)(\d+)\s+\(([^)]+)\)\s+(.+)$/;

  for (const line of lines) {
    if (/^Call graph:/i.test(line.trim())) {
      inGraph = true;
      continue;
    }
    if (!inGraph) continue;
    if (/^Total number in stack/i.test(line.trim()) || /^Sort by top of stack/i.test(line.trim())) {
      break;
    }
    const match = entryRe.exec(line);
    if (!match) continue;
    const prefix = match[1];
    const calls = Number(match[2]);
    const sizeToken = match[3].trim();
    const bytes = parseMacSizeToBytes(sizeToken);
    const symbolRaw = match[4].trim();
    if (!Number.isFinite(calls) || bytes === null) continue;

    if (symbolRaw.includes("<< TOTAL >>")) {
      totalCalls = calls;
      totalBytes = bytes;
      continue;
    }

    const depth = prefix.length;
    const symbol = sanitizeCallTreeFrame(symbolRaw);
    rawEntries.push({ depth, calls, bytes, symbol });
  }

  // Collapse top-level inverted leaves with their immediate informative caller chain
  const sites = [];
  let minDepth = Infinity;
  for (const e of rawEntries) {
    if (e.depth < minDepth) minDepth = e.depth;
  }

  for (let i = 0; i < rawEntries.length && sites.length < maxSites; i += 1) {
    const e = rawEntries[i];
    if (e.depth !== minDepth) continue;
    const callers = [];
    for (let j = i + 1; j < rawEntries.length && callers.length < 4; j += 1) {
      if (rawEntries[j].depth <= minDepth) break;
      const sym = rawEntries[j].symbol;
      if (sym && !callers.includes(sym)) {
        callers.push(sym);
      }
    }
    sites.push({
      symbol: e.symbol,
      bytes: e.bytes,
      calls: e.calls,
      callers
    });
  }

  sites.sort((a, b) => b.bytes - a.bytes);

  return {
    status: totalBytes !== null || sites.length > 0 ? "available" : "failed",
    total_bytes: totalBytes,
    total_calls: totalCalls,
    sites: sites.slice(0, maxSites)
  };
}

/**
 * Strip addresses, source filesystem paths, and dynamic hex offsets from a
 * malloc_history stack frame while preserving crate/module/function names.
 */
export function sanitizeCallTreeFrame(raw) {
  let s = String(raw ?? "").trim();
  // Remove trailing `[0x...]` or `+ 123  [0x...]` and file paths like `(lib.rs:123)`
  s = s.replace(/\s*\[0x[0-9a-f]+\]/gi, "");
  s = s.replace(/\s*\+\s*\d+\s*$/g, "");
  s = s.replace(/\b0x[0-9a-f]+\b/gi, "<addr>");
  s = s.replace(/\/(?:Users|home|private|var|tmp|Volumes)\/[^\s)]+/g, "<path>");
  s = s.replace(/\s+\(in\s+([^)]+)\)/g, " [$1]");
  s = s.replace(/\s+/g, " ").trim();
  if (s.length > 180) s = `${s.slice(0, 177)}...`;
  return s;
}

function sanitizeSymbolToken(raw) {
  let s = String(raw ?? "").trim();
  s = s.replace(/\b0x[0-9a-f]+\b/gi, "<addr>");
  s = s.replace(/\/(?:Users|home|private|var|tmp|Volumes)\/[^\s)]+/g, "<path>");
  s = s.replace(/\s+/g, " ").trim();
  if (s.length > 140) s = `${s.slice(0, 137)}...`;
  return s;
}

/**
 * Extract normalized native metrics from one checkpoint's raw probe outputs.
 */
export function buildCheckpointMetrics({
  phase,
  label,
  elapsed_seconds,
  vmmapSummaryText = "",
  heapSummaryText = "",
  heapZonesText = "",
  footprintJsonText = "",
  pid = null,
  heapDiffText = "",
  callTreeText = "",
  highWaterCallTreeText = "",
  inProcessAudit = null
}) {
  const vmBreakdown = parseVmmapRegionBreakdown(vmmapSummaryText);
  const vm = vmBreakdown.summary;
  const heap = parseHeapSummary(heapSummaryText);
  const zones = parseHeapZones(heapZonesText);
  const fp = parseFootprintJson(footprintJsonText, pid ? [pid] : null);
  const fpProc = pid && fp.processes_by_pid.has(pid) ? fp.processes_by_pid.get(pid) : null;
  const diff = parseHeapDiffSummary(heapDiffText);
  const callTree = parseMallocHistoryCallTree(callTreeText, { maxSites: 12 });
  const highWater = parseMallocHistoryCallTree(highWaterCallTreeText, { maxSites: 12 });

  const footprintBytes = vm.physical_footprint_bytes ?? fpProc?.footprint_bytes ?? null;
  const peakBytes = vm.physical_footprint_peak_bytes ?? fpProc?.footprint_peak_bytes ?? null;

  return {
    phase,
    label,
    elapsed_seconds,
    native_scope: "koushi_desktop_native_only",
    helper_roles_status: {
      webcontent: "unattributed",
      gpu: "unattributed",
      networking: "unattributed"
    },
    metrics: {
      footprint_bytes: footprintBytes,
      footprint_peak_bytes: peakBytes,
      footprint_json_bytes: fpProc?.footprint_bytes ?? null,
      resident_bytes: vm.resident_bytes,
      dirty_bytes: vm.dirty_bytes,
      swapped_bytes: vm.swapped_bytes,
      dirty_plus_swapped_bytes: vm.dirty_plus_swapped_bytes,
      live_heap_bytes: heap.live_heap_bytes,
      live_allocation_count: heap.live_allocation_count,
      empty_large_realloc_dirty_bytes: vm.empty_large_realloc_dirty_bytes,
      empty_large_realloc_swapped_bytes: vm.empty_large_realloc_swapped_bytes,
      empty_large_realloc_dirty_plus_swapped_bytes:
        vm.empty_large_realloc_dirty_plus_swapped_bytes,
      all_empty_malloc_dirty_plus_swapped_bytes:
        vm.all_empty_malloc_dirty_plus_swapped_bytes,
      stack_logging_vm_bytes: vmBreakdown.stack_logging_bytes,
      sqlite_page_cache_bytes: vmBreakdown.sqlite_page_cache_bytes,
      mapped_file_bytes: vmBreakdown.mapped_file_bytes,
      allocator_in_use_bytes: inProcessAudit?.allocator_in_use_bytes ?? null,
      allocator_allocated_bytes: inProcessAudit?.allocator_allocated_bytes ?? null,
      search_decrypted_bytes_total: inProcessAudit?.search_decrypted_bytes_total ?? null,
      search_live_decrypted_len_bytes: inProcessAudit?.search_live_decrypted_len_bytes ?? null,
      search_live_decrypted_capacity_bytes:
        inProcessAudit?.search_live_decrypted_capacity_bytes ?? null,
      event_cache_events: inProcessAudit?.event_cache_events ?? null,
      resident_event_items: inProcessAudit?.resident_event_items ?? null,
      thumbnail_retained_bytes: inProcessAudit?.thumbnail_retained_bytes ?? null
    },
    probe_status: {
      vmmap: vm.status,
      heap: heap.status,
      heap_zones: zones.status,
      footprint: fp.status,
      heap_diff: diff.status,
      malloc_history_live: callTree.status,
      malloc_history_hwm: highWater.status
    },
    malloc_regions: vmBreakdown.malloc_regions,
    heap_zones: zones.zones.slice(0, 10),
    generation_diff: diff,
    top_live_sites: callTree.sites,
    top_high_water_sites: highWater.sites
  };
}

/**
 * Compute per-phase deltas (each phase relative to the previous phase) and
 * post-idle deltas (final idle checkpoint relative to baseline and relative to
 * each active phase's end).
 */
export function computePhaseAndPostIdleDeltas(checkpoints) {
  if (!Array.isArray(checkpoints) || checkpoints.length === 0) {
    return { phase_deltas: [], post_idle_deltas: [] };
  }

  const metricKeys = [
    "footprint_bytes",
    "footprint_peak_bytes",
    "live_heap_bytes",
    "live_allocation_count",
    "dirty_plus_swapped_bytes",
    "empty_large_realloc_dirty_plus_swapped_bytes",
    "all_empty_malloc_dirty_plus_swapped_bytes",
    "allocator_in_use_bytes",
    "allocator_allocated_bytes",
    "stack_logging_vm_bytes"
  ];

  const diffMetrics = (curr, prev) => {
    const out = {};
    for (const key of metricKeys) {
      const a = curr?.metrics?.[key];
      const b = prev?.metrics?.[key];
      out[key] =
        typeof a === "number" && Number.isFinite(a) && typeof b === "number" && Number.isFinite(b)
          ? a - b
          : null;
    }
    return out;
  };

  const phaseDeltas = [];
  for (let i = 1; i < checkpoints.length; i += 1) {
    phaseDeltas.push({
      from_label: checkpoints[i - 1].label,
      to_label: checkpoints[i].label,
      phase: checkpoints[i].phase,
      deltas: diffMetrics(checkpoints[i], checkpoints[i - 1])
    });
  }

  const finalIdle = [...checkpoints].reverse().find((c) => c.phase === "idle") ?? null;
  const baseline = checkpoints.find((c) => c.phase === "baseline") ?? checkpoints[0];

  const postIdleDeltas = [];
  if (finalIdle) {
    for (const cp of checkpoints) {
      if (cp.label === finalIdle.label) continue;
      postIdleDeltas.push({
        reference_label: cp.label,
        reference_phase: cp.phase,
        idle_label: finalIdle.label,
        idle_minus_reference: diffMetrics(finalIdle, cp),
        reference_minus_baseline: diffMetrics(cp, baseline)
      });
    }
  }

  return { phase_deltas: phaseDeltas, post_idle_deltas: postIdleDeltas };
}

/**
 * Validate a complete attribution report before writing it out.
 * Enforces:
 * - all required phases present
 * - unattributed helper roles explicitly marked unattributed (never fabricated)
 * - private-data-free scan passes
 */
export function validateAttributionReport(report) {
  if (!report || typeof report !== "object") {
    throw new Error("Attribution report must be an object");
  }
  if (report.schema_version !== ATTRIBUTION_SCHEMA_VERSION) {
    throw new Error(`Unexpected attribution schema_version: ${report.schema_version}`);
  }
  if (!Array.isArray(report.checkpoints) || report.checkpoints.length === 0) {
    throw new Error("Attribution report must include checkpoints");
  }
  const seenPhases = new Set(report.checkpoints.map((c) => c.phase));
  const missingPhases = REQUIRED_PHASES.filter((p) => !seenPhases.has(p));
  if (missingPhases.length > 0) {
    throw new Error(`Attribution report missing required phases: ${missingPhases.join(", ")}`);
  }
  for (const cp of report.checkpoints) {
    if (cp.native_scope !== "koushi_desktop_native_only") {
      throw new Error(`Checkpoint ${cp.label} has invalid native_scope: ${cp.native_scope}`);
    }
    for (const role of ["webcontent", "gpu", "networking"]) {
      if (cp.helper_roles_status?.[role] !== "unattributed") {
        throw new Error(
          `Checkpoint ${cp.label} must mark helper role ${role} as unattributed`
        );
      }
    }
  }
  assertPrivateDataFree(report);
  return { ok: true, phases: [...seenPhases] };
}

export function formatMiB(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return "unavailable";
  return `${(bytes / MIB).toFixed(2)} MiB`;
}

export function formatSignedMiB(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return "unavailable";
  const sign = bytes > 0 ? "+" : "";
  return `${sign}${(bytes / MIB).toFixed(2)} MiB`;
}
