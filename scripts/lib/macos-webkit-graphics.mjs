// WebKit graphics memory attribution, CALayer/scrolling-tree aggregation,
// process-identity (PID + start time) segmentation, shared IOSurface
// single-charge deduplication, retention breakdown, and private-data-free
// reporting for macOS WKWebView sessions (Refs #2503, #2504).
//
// Builds on scripts/lib/macos-memory-parser.mjs and
// scripts/lib/macos-memory-regression.mjs. Zero external dependencies; runs
// identically on macOS, Linux, and Windows.

import {
  assertPrivateDataFree,
  formatBytesMiB,
  parseMacSizeToBytes,
  parseVmmapSummary
} from "./macos-memory-parser.mjs";
import {
  REGRESSION_SCHEMA_VERSION,
  extractAnnotations
} from "./macos-memory-regression.mjs";

export const ATTRIBUTION_SCHEMA_VERSION = 1;
export const ATTRIBUTION_GENERATED_MD_MARKER =
  "<!-- generated-by: scripts/desktop-macos-webkit-graphics.mjs -->";

export const REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS = Object.freeze([
  "timestamp_utc",
  "elapsed_s",
  "checkpoint",
  "scenario",
  "process_identity",
  "memory",
  "iosurface",
  "layers",
  "compositing_reasons",
  "retention_breakdown"
]);

export const CLOSED_COMPOSITING_REASON_KEYS = Object.freeze([
  "overflow_scroll",
  "position_sticky",
  "position_fixed",
  "backdrop_filter",
  "contain_layout_style",
  "3d_transform",
  "will_change",
  "filter_or_mask",
  "opacity_or_isolation",
  "media_or_canvas",
  "tiled_backing_layer",
  "scrolling_tree_overflow_nodes",
  "scrolling_tree_sticky_nodes"
]);

export const LIMITS_OF_ATTRIBUTION = Object.freeze({
  cannot_separate: Object.freeze([
    "Kernel memory counters (footprint -j, vmmap) aggregate by VM region category (IOSurface, Owned physical footprint (unmapped) (graphics), IOAccelerator (graphics), CoreAnimation) and do not expose per-IOSurface ID to DOM node or React component provenance.",
    "Within WebContent's dirty IOSurface charge, OS counters cannot cleanly distinguish active CoreAnimation swap-chain front/back buffers from recently orphaned backing tiles awaiting WebKit's deferred TileController reclamation timer.",
    "Inside com.apple.WebKit.GPU, Owned physical footprint (unmapped) (graphics) and IOAccelerator (graphics) blend reusable IOSurface backing pools, Metal/AGX texture heaps, and driver command/scratch buffers; these are reported separately from WebContent's charge and are not attributed to individual DOM elements.",
    "DOM computed-style inspection identifies explicit CSS compositing triggers (sticky, backdrop-filter, overflow scroll, contain, 3D transforms, will-change) while _caLayerTreeAsText reports resulting CALayer geometry; WebKit's internal overlap-testing promotions and software-vs-GPU tile split heuristics are inferred from layer counts/areas rather than exposed as per-layer WebCore reason strings in shipping macOS WKWebView.",
    "When sampling an uninstrumented external koushi-desktop process without in-process WKWebView layer introspection, OS-level graphics/IOSurface/footprint/purgeability/identity counters are measured directly while layer counts, layer area, and DOM compositing reasons are reported explicitly as unavailable rather than fabricated."
  ]),
  shared_iosurface_dedup_rules: Object.freeze([
    "Primary (footprint_shared_dedup): multi-PID `footprint -j --swapped` reports each shared VM object group once per participating PID under `shared[]` with `specific_to_pid` ownership (the owning process carries `dirty` or `reclaimable`; co-mapping processes carry `clean` mirrors or zero-byte references). Grouping `shared[]` by canonical sorted `pids` tuple counts each shared IOSurface group's unique `regions` count and bytes exactly once, while recording `raw_sum_bytes`/`raw_sum_count` and deducted overlap for audit.",
    "Fallback 1 (vmmap_shm_single_charge): when `footprint -j` is unavailable and full `vmmap <pid>` regions are captured, shared (`SM=SHM`/`S/A`/`ALI`) IOSurface regions are charged once across the attributed process group (`max` across processes) while private (`SM=PRV`/`COW`) regions stay per-process.",
    "Fallback 2 (vmmap_summary_single_charge_bound): when only `vmmap --summary` is available, cross-process IOSurface is bounded to `max(p.iosurface_bytes)` across attributed processes rather than summing WebContent + GPU + Host."
  ])
});

const GRAPHICS_CATEGORY_KEYS = new Set([
  "iosurface",
  "owned unmapped (graphics)",
  "owned physical footprint (unmapped) (graphics)",
  "ioaccelerator",
  "ioaccelerator (graphics)",
  "coreanimation",
  "cg backing stores",
  "cg raster data",
  "cg image",
  "cg data",
  "coregraphics",
  "coreimage",
  "coreui image data",
  "image io",
  "imageio",
  "opengl glsl",
  "metal",
  "agx",
  "skylight",
  "accelerate image backing stores"
]);

function finiteOrNull(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function isNonNegativeNumber(value) {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

function round2(value) {
  return typeof value === "number" && Number.isFinite(value)
    ? Math.round(value * 100) / 100
    : null;
}

function percentile(sorted, p) {
  if (!Array.isArray(sorted) || sorted.length === 0) return null;
  if (sorted.length === 1) return sorted[0];
  const idx = (sorted.length - 1) * p;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return sorted[lo];
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo);
}

function unavailableDisplayLinkCadence(source = "none") {
  return {
    status: "unavailable",
    source,
    callback_count: null,
    interval_count: null,
    duration_ms: null,
    mean_ms: null,
    p50_ms: null,
    p95_ms: null,
    p99_ms: null,
    max_ms: null,
    long_interval_count: null,
    long_interval_threshold_ms: null,
    estimated_callbacks_per_second: null
  };
}

/**
 * Parse raw display-link callback cadence intervals (from the macOS CADisplayLink sampler or a
 * synthetic fixture) into aggregate-only metrics. Never throws; absent or
 * malformed input yields status "unavailable" (the Linux/CI default).
 */
export function parseDisplayLinkCadence(input) {
  let raw = input;
  if (typeof raw === "string") {
    if (!raw.trim()) return unavailableDisplayLinkCadence("none");
    try {
      raw = JSON.parse(raw);
    } catch {
      return unavailableDisplayLinkCadence("invalid");
    }
  }
  if (!raw || typeof raw !== "object") return unavailableDisplayLinkCadence("none");
  const source =
    typeof raw.source === "string" && raw.source.trim() ? raw.source.trim() : "unknown";
  if (raw.status !== "available") return unavailableDisplayLinkCadence(source);

  const rawIntervals = Array.isArray(raw.intervals_ms) ? raw.intervals_ms : null;
  if (!rawIntervals) return unavailableDisplayLinkCadence(source);

  const intervals = rawIntervals.filter(
    (v) => typeof v === "number" && Number.isFinite(v) && v >= 0
  );
  if (intervals.length === 0) return unavailableDisplayLinkCadence(source);

  const sorted = [...intervals].sort((a, b) => a - b);
  const sum = intervals.reduce((acc, v) => acc + v, 0);
  const mean = sum / intervals.length;
  const p50 = percentile(sorted, 0.5);
  const p95 = percentile(sorted, 0.95);
  const p99 = percentile(sorted, 0.99);
  const max = sorted[sorted.length - 1];
  const threshold = p50 > 0 ? p50 * 1.5 : null;
  const longCount =
    threshold === null ? 0 : intervals.filter((v) => v > threshold).length;
  const durationMs = finiteOrNull(raw.duration_ms) ?? sum;
  const callbackCount = Number.isInteger(raw.callback_count)
    ? raw.callback_count
    : intervals.length + 1;

  return {
    status: "available",
    source,
    callback_count: callbackCount,
    interval_count: intervals.length,
    duration_ms: round2(durationMs),
    mean_ms: round2(mean),
    p50_ms: round2(p50),
    p95_ms: round2(p95),
    p99_ms: round2(p99),
    max_ms: round2(max),
    long_interval_count: longCount,
    long_interval_threshold_ms: threshold === null ? null : round2(threshold),
    estimated_callbacks_per_second: mean > 0 ? round2(1000 / mean) : null
  };
}

function isGraphicsCategoryName(name) {
  const key = String(name ?? "").trim().toLowerCase();
  return GRAPHICS_CATEGORY_KEYS.has(key) || key.includes("(graphics)");
}

function isIosurfaceCategoryName(name) {
  return String(name ?? "").trim().toLowerCase() === "iosurface";
}

function basenameOf(pathLike) {
  const normalized = String(pathLike ?? "").replaceAll("\\", "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

/**
 * Extract `Launch Time:` from macOS `vmmap --summary <pid>` output.
 */
export function parseVmmapLaunchTime(vmmapText) {
  if (typeof vmmapText !== "string" || !vmmapText.trim()) return null;
  const match = /^Launch Time:\s+(.+?)\s*$/im.exec(vmmapText);
  return match ? match[1].trim() : null;
}

/**
 * Parse `ps -axwwo pid=,ppid=,lstart=,comm=` output to obtain PID + start_time
 * pairs so recycled PIDs or restarted WebContent helpers are never silently
 * merged into one series.
 */
export function parsePsWithStartTime(psOutput) {
  if (typeof psOutput !== "string") return [];
  const rows = [];
  // lstart on macOS is 5 tokens: e.g. `Tue Dec 15 16:42:47 2026`
  const lineRe =
    /^\s*(\d+)\s+(\d+)\s+([A-Z][a-z]{2}\s+[A-Z][a-z]{2}\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}\s+\d{4})\s+(.+?)\s*$/;
  for (const line of psOutput.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const match = lineRe.exec(line);
    if (!match) continue;
    const pid = Number(match[1]);
    const ppid = Number(match[2]);
    const startTime = match[3].replace(/\s+/g, " ").trim();
    const comm = match[4].trim();
    if (!Number.isInteger(pid) || pid <= 0 || !comm) continue;
    rows.push({
      pid,
      ppid,
      start_time: startTime,
      comm,
      basename: basenameOf(comm)
    });
  }
  return rows;
}

/**
 * Parse macOS `vmmap --summary <pid>` with graphics + purgeability (VOLATILE,
 * NONVOL, EMPTY) + macOS 26 `owned unmapped (graphics)` support.
 */
export function parseVmmapGraphicsSummary(text) {
  const base = parseVmmapSummary(text);
  const launchTime = parseVmmapLaunchTime(text);
  if (base.status !== "available") {
    return {
      status: base.status,
      launch_time: launchTime,
      physical_footprint_bytes: base.physical_footprint_bytes,
      physical_footprint_peak_bytes: base.physical_footprint_peak_bytes,
      resident_bytes: base.resident_bytes,
      dirty_bytes: base.dirty_bytes,
      swapped_bytes: base.swapped_bytes,
      volatile_bytes: null,
      nonvol_bytes: null,
      empty_bytes: null,
      purgeable_bytes: null,
      graphics_dirty_bytes: null,
      graphics_swapped_bytes: null,
      graphics_charge_bytes: null,
      graphics_volatile_bytes: null,
      graphics_region_count: null,
      iosurface_region_count: null,
      iosurface_dirty_bytes: null,
      iosurface_swapped_bytes: null,
      owned_unmapped_graphics_dirty_bytes: null,
      owned_unmapped_graphics_volatile_bytes: null,
      owned_unmapped_graphics_region_count: null
    };
  }

  const lines = text.split(/\r?\n/);
  let dividerIdx = -1;
  for (let i = 1; i < lines.length; i += 1) {
    if (/^\s*===+\s+===+/.test(lines[i]) && lines[i - 1].toUpperCase().includes("REGION TYPE")) {
      dividerIdx = i;
      break;
    }
  }

  let totalVolatile = 0;
  let totalNonvol = 0;
  let totalEmpty = 0;
  let sawVolatileCol = false;
  let sawNonvolCol = false;
  let sawEmptyCol = false;
  let sawCountCol = false;

  let graphicsDirty = 0;
  let graphicsSwapped = 0;
  let graphicsVolatile = 0;
  let graphicsRegionCount = 0;
  let iosurfaceDirty = 0;
  let iosurfaceSwapped = 0;
  let iosurfaceRegionCount = 0;
  let ownedUnmappedDirty = 0;
  let ownedUnmappedVolatile = 0;
  let ownedUnmappedRegionCount = 0;

  if (dividerIdx >= 1) {
    const divider = lines[dividerIdx];
    const h1 = lines[dividerIdx - 1] ?? "";
    const h0 =
      dividerIdx >= 2 && /VIRTUAL|RESIDENT|DIRTY|SWAPPED|VOLATILE/i.test(lines[dividerIdx - 2])
        ? lines[dividerIdx - 2]
        : "";
    const spans = [...divider.matchAll(/=+/g)].map((m) => ({
      start: m.index,
      end: m.index + m[0].length
    }));
    const cols = spans.map((span, idx) => {
      const left = idx === 0 ? 0 : spans[idx - 1].end;
      const right = idx === spans.length - 1 ? Math.max(span.end, h1.length, h0.length) : span.end;
      const label = `${h0.slice(left, right).trim()} ${h1.slice(left, right).trim()}`.trim().toUpperCase();
      let kind = "other";
      if (idx === 0 || label.includes("REGION TYPE")) kind = "region_type";
      else if (label.includes("VIRTUAL")) kind = "virtual";
      else if (label.includes("RESIDENT")) kind = "resident";
      else if (label.includes("DIRTY")) kind = "dirty";
      else if (label.includes("SWAPPED")) kind = "swapped";
      else if (label.includes("VOLATILE")) kind = "volatile";
      else if (label.includes("NONVOL")) kind = "nonvol";
      else if (label.includes("EMPTY")) kind = "empty";
      else if (label.includes("COUNT")) kind = "count";
      return { index: idx, ...span, kind };
    });

    const dataCols = cols.slice(1);
    const lastCol = dataCols[dataCols.length - 1];
    sawVolatileCol = dataCols.some((c) => c.kind === "volatile");
    sawNonvolCol = dataCols.some((c) => c.kind === "nonvol");
    sawEmptyCol = dataCols.some((c) => c.kind === "empty");
    sawCountCol = dataCols.some((c) => c.kind === "count");

    for (let i = dividerIdx + 1; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line.trim()) break;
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
        let bestCol = null;
        let bestDist = Infinity;
        for (const col of dataCols) {
          if (col.index >= maxColIdx || assigned.has(col.index)) continue;
          if (tok.end > col.start && tok.end <= col.end + 2) {
            const dist = Math.abs(tok.end - col.end);
            if (dist < bestDist) {
              bestDist = dist;
              bestCol = col;
            }
          }
        }
        if (bestCol) {
          assigned.set(bestCol.index, tok.text);
          maxColIdx = bestCol.index;
        } else if (maxColIdx <= dataCols[0].index) {
          labelTokens.push(tok);
        }
      }

      labelTokens.reverse();
      const regionName = labelTokens.map((tok) => tok.text).join(" ").trim();
      const lowerName = regionName.toLowerCase();
      if (!regionName || lowerName === "total" || lowerName.startsWith("total, minus reserved")) {
        continue;
      }

      const byKind = {};
      for (const col of dataCols) {
        const raw = assigned.get(col.index);
        if (raw !== undefined) byKind[col.kind] = raw;
      }

      const dirty = byKind.dirty !== undefined ? parseMacSizeToBytes(byKind.dirty) : null;
      const swapped = byKind.swapped !== undefined ? parseMacSizeToBytes(byKind.swapped) : null;
      const vol = byKind.volatile !== undefined ? parseMacSizeToBytes(byKind.volatile) : null;
      const nonvol = byKind.nonvol !== undefined ? parseMacSizeToBytes(byKind.nonvol) : null;
      const empty = byKind.empty !== undefined ? parseMacSizeToBytes(byKind.empty) : null;
      const count = byKind.count !== undefined && /^\d+$/.test(byKind.count) ? Number(byKind.count) : null;

      if (vol !== null) totalVolatile += vol;
      if (nonvol !== null) totalNonvol += nonvol;
      if (empty !== null) totalEmpty += empty;

      if (isGraphicsCategoryName(regionName)) {
        if (dirty !== null) graphicsDirty += dirty;
        if (swapped !== null) graphicsSwapped += swapped;
        if (vol !== null) graphicsVolatile += vol;
        if (count !== null) graphicsRegionCount += count;

        if (lowerName === "iosurface") {
          if (dirty !== null) iosurfaceDirty += dirty;
          if (swapped !== null) iosurfaceSwapped += swapped;
          if (count !== null) iosurfaceRegionCount += count;
        } else if (lowerName.startsWith("owned unmapped (graphics)")) {
          if (dirty !== null) ownedUnmappedDirty += dirty;
          if (vol !== null) ownedUnmappedVolatile += vol;
          if (count !== null) ownedUnmappedRegionCount += count;
        }
      }
    }
  }

  const purgeableBytes =
    sawVolatileCol || sawEmptyCol
      ? (sawVolatileCol ? totalVolatile : 0) + (sawEmptyCol ? totalEmpty : 0)
      : null;

  return {
    status: "available",
    launch_time: launchTime,
    physical_footprint_bytes: base.physical_footprint_bytes,
    physical_footprint_peak_bytes: base.physical_footprint_peak_bytes,
    resident_bytes: base.resident_bytes,
    dirty_bytes: base.dirty_bytes,
    swapped_bytes: base.swapped_bytes,
    volatile_bytes: sawVolatileCol ? totalVolatile : null,
    nonvol_bytes: sawNonvolCol ? totalNonvol : null,
    empty_bytes: sawEmptyCol ? totalEmpty : null,
    purgeable_bytes: purgeableBytes,
    graphics_dirty_bytes: graphicsDirty,
    graphics_swapped_bytes: graphicsSwapped,
    graphics_charge_bytes: graphicsDirty + graphicsSwapped,
    graphics_volatile_bytes: sawVolatileCol ? graphicsVolatile : null,
    graphics_region_count: sawCountCol ? graphicsRegionCount : null,
    iosurface_region_count: sawCountCol ? iosurfaceRegionCount : null,
    iosurface_dirty_bytes: iosurfaceDirty,
    iosurface_swapped_bytes: iosurfaceSwapped,
    owned_unmapped_graphics_dirty_bytes: ownedUnmappedDirty,
    owned_unmapped_graphics_volatile_bytes: sawVolatileCol ? ownedUnmappedVolatile : null,
    owned_unmapped_graphics_region_count: sawCountCol ? ownedUnmappedRegionCount : null
  };
}

/**
 * Parse Apple `footprint -j --swapped` JSON output for WebContent + GPU + Host
 * graphics attribution, deduplicating shared IOSurface groups by canonical
 * sorted `pids` tuple so shared mappings are never double-counted in bytes OR
 * in region count.
 */
export function parseFootprintGraphicsBreakdown(
  jsonText,
  { webcontentPids = [], gpuPids = [], nativePid = null, networkingPids = [] } = {}
) {
  const unavailable = (status = "unavailable") => ({
    status,
    overall_footprint_bytes: null,
    webcontent: {
      status,
      physical_footprint_bytes: null,
      physical_footprint_peak_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null,
      purgeable_bytes: null,
      graphics_charge_bytes: null,
      graphics_purgeable_bytes: null,
      non_graphics_footprint_bytes: null
    },
    gpu: {
      status: "unavailable",
      physical_footprint_bytes: null,
      physical_footprint_peak_bytes: null,
      graphics_dirty_bytes: null,
      graphics_purgeable_bytes: null
    },
    iosurface: {
      status,
      dedup_method: "unavailable",
      count: null,
      bytes: null,
      active_dirty_count: null,
      active_dirty_bytes: null,
      reusable_purgeable_count: null,
      reusable_purgeable_bytes: null,
      shared_mapping_groups: 0,
      shared_overlap_deducted_count: null,
      shared_overlap_deducted_bytes: null,
      raw_sum_count: null,
      raw_sum_bytes: null
    }
  });

  if (typeof jsonText !== "string" || !jsonText.trim()) return unavailable("unavailable");

  let parsed;
  try {
    parsed = JSON.parse(jsonText);
  } catch {
    return unavailable("failed");
  }

  const processes = Array.isArray(parsed?.processes) ? parsed.processes : [];
  if (processes.length === 0) return unavailable("failed");

  const webSet = new Set(webcontentPids.filter((p) => Number.isInteger(p) && p > 0));
  const gpuSet = new Set(gpuPids.filter((p) => Number.isInteger(p) && p > 0));
  const attributedSet = new Set([
    ...webSet,
    ...gpuSet,
    ...(Number.isInteger(nativePid) && nativePid > 0 ? [nativePid] : []),
    ...networkingPids.filter((p) => Number.isInteger(p) && p > 0)
  ]);

  const procByPid = new Map();
  for (const proc of processes) {
    const pid = Number(proc?.pid);
    if (!Number.isInteger(pid) || pid <= 0) continue;
    procByPid.set(pid, proc);
  }

  // If webcontentPids were not passed explicitly, infer from process names.
  if (webSet.size === 0) {
    for (const [pid, proc] of procByPid.entries()) {
      if (String(proc?.name ?? "").toLowerCase().includes("com.apple.webkit.webcontent")) {
        webSet.add(pid);
        attributedSet.add(pid);
      }
    }
  }
  if (gpuSet.size === 0) {
    for (const [pid, proc] of procByPid.entries()) {
      if (String(proc?.name ?? "").toLowerCase().includes("com.apple.webkit.gpu")) {
        gpuSet.add(pid);
        attributedSet.add(pid);
      }
    }
  }

  const webProcs = [...webSet].map((pid) => procByPid.get(pid)).filter(Boolean);
  if (webProcs.length === 0) return unavailable("unavailable");

  // 1. Aggregate WebContent private categories
  let webFootprint = 0;
  let webPeak = 0;
  let hasWebPeak = false;
  let webDirtyPlusSwapped = 0;
  let webSwapped = 0;
  let webReclaimable = 0;
  let webGraphicsCharge = 0;
  let webGraphicsReclaimable = 0;

  let webPrivateIosurfaceDirty = 0;
  let webPrivateIosurfaceReclaimable = 0;
  let webPrivateIosurfaceActiveCount = 0;
  let webPrivateIosurfaceReclaimableCount = 0;

  for (const proc of webProcs) {
    const fp = parseMacSizeToBytes(proc.footprint ?? proc.auxiliary?.phys_footprint);
    if (fp === null) return unavailable("failed");
    webFootprint += fp;
    const peak = parseMacSizeToBytes(proc.auxiliary?.phys_footprint_peak ?? proc.footprint_peak);
    if (peak !== null) {
      webPeak += peak;
      hasWebPeak = true;
    }

    const cats = proc.categories && typeof proc.categories === "object" ? Object.entries(proc.categories) : [];
    for (const [catName, entry] of cats) {
      if (!entry || typeof entry !== "object") continue;
      const dirty = parseMacSizeToBytes(entry.dirty ?? 0) ?? 0;
      const swapped = parseMacSizeToBytes(entry.swapped ?? entry.compressed ?? 0) ?? 0;
      const reclaimable = parseMacSizeToBytes(entry.reclaimable ?? 0) ?? 0;
      const regions = Number.isInteger(entry.regions) ? entry.regions : 0;

      // In footprint -j, `dirty` already includes `swapped`.
      webDirtyPlusSwapped += dirty;
      webSwapped += swapped;
      webReclaimable += reclaimable;

      if (isGraphicsCategoryName(catName)) {
        webGraphicsCharge += dirty;
        webGraphicsReclaimable += reclaimable;
      }
      if (isIosurfaceCategoryName(catName)) {
        webPrivateIosurfaceDirty += dirty;
        webPrivateIosurfaceReclaimable += reclaimable;
        const { activeCount, reclaimCount } = splitRegionCounts(regions, dirty, reclaimable);
        webPrivateIosurfaceActiveCount += activeCount;
        webPrivateIosurfaceReclaimableCount += reclaimCount;
      }
    }
  }

  // 2. Deduplicate `shared[]` entries by canonical sorted PID set
  const sharedList = Array.isArray(parsed?.shared) ? parsed.shared : [];
  const groupsByKey = new Map();
  for (const entry of sharedList) {
    if (!entry || typeof entry !== "object" || entry["shared-cache"]) continue;
    const pids = Array.isArray(entry.pids)
      ? entry.pids.map(Number).filter((p) => Number.isInteger(p) && p > 0)
      : [];
    if (pids.length === 0) continue;
    // Only include shared groups that touch WebContent
    if (!pids.some((p) => webSet.has(p))) continue;
    const key = [...new Set(pids)].sort((a, b) => a - b).join(",");
    if (!groupsByKey.has(key)) {
      groupsByKey.set(key, { pids: [...new Set(pids)].sort((a, b) => a - b), entries: [] });
    }
    groupsByKey.get(key).entries.push(entry);
  }

  let sharedIosurfaceGroups = 0;
  let sharedIosurfaceActiveCount = 0;
  let sharedIosurfaceActiveBytes = 0;
  let sharedIosurfaceReclaimCount = 0;
  let sharedIosurfaceReclaimBytes = 0;
  let sharedIosurfaceRawSumCount = 0;
  let sharedIosurfaceRawSumBytes = 0;

  for (const group of groupsByKey.values()) {
    // Accumulate WebContent-owned shared non-IOSurface dirty/reclaimable into web totals
    const ioEntries = [];
    for (const entry of group.entries) {
      const ownerPid = Number(entry.specific_to_pid);
      const cats = entry.categories && typeof entry.categories === "object" ? Object.entries(entry.categories) : [];
      for (const [catName, cat] of cats) {
        if (!cat || typeof cat !== "object") continue;
        const dirty = parseMacSizeToBytes(cat.dirty ?? 0) ?? 0;
        const swapped = parseMacSizeToBytes(cat.swapped ?? cat.compressed ?? 0) ?? 0;
        const clean = parseMacSizeToBytes(cat.clean ?? 0) ?? 0;
        const reclaimable = parseMacSizeToBytes(cat.reclaimable ?? 0) ?? 0;
        const regions = Number.isInteger(cat.regions) ? cat.regions : 0;

        if (webSet.has(ownerPid)) {
          webDirtyPlusSwapped += dirty;
          webSwapped += swapped;
          webReclaimable += reclaimable;
          if (isGraphicsCategoryName(catName)) {
            webGraphicsCharge += dirty;
            webGraphicsReclaimable += reclaimable;
          }
        }

        if (isIosurfaceCategoryName(catName)) {
          ioEntries.push({ ownerPid, dirty, swapped, clean, reclaimable, regions });
        }
      }
    }

    if (ioEntries.length === 0) continue;
    sharedIosurfaceGroups += 1;

    // Each participating PID sees the SAME underlying shared IOSurface regions.
    // The kernel charges `dirty` / `reclaimable` to the owning `specific_to_pid`
    // while co-mappers see `clean` mirrors or 0-byte handles.
    const uniqueRegions = Math.max(...ioEntries.map((e) => e.regions));
    const rawRegionsSum = ioEntries.reduce((acc, e) => acc + e.regions, 0);

    const groupDirty = ioEntries.reduce((acc, e) => acc + e.dirty, 0);
    const groupReclaimable = ioEntries.reduce((acc, e) => acc + e.reclaimable, 0);
    const groupCleanMirrors = ioEntries.reduce((acc, e) => acc + e.clean, 0);

    // Raw un-deduplicated bytes across co-mappers: each entry's dirty+clean+reclaimable
    // (or if co-mapper sees reclaimable=0 for a reclaimable shared surface, count the
    // shared mapping once per participating PID for transparent audit).
    const explicitRawBytes = ioEntries.reduce(
      (acc, e) => acc + e.dirty + e.clean + e.reclaimable,
      0
    );
    const uniqueBytes = groupDirty + groupReclaimable;
    const rawBytes = Math.max(
      explicitRawBytes,
      uniqueBytes + groupCleanMirrors,
      ioEntries.length > 1 ? uniqueBytes * ioEntries.length : uniqueBytes
    );

    const { activeCount, reclaimCount } = splitRegionCounts(
      uniqueRegions,
      groupDirty,
      groupReclaimable
    );

    sharedIosurfaceActiveCount += activeCount;
    sharedIosurfaceActiveBytes += groupDirty;
    sharedIosurfaceReclaimCount += reclaimCount;
    sharedIosurfaceReclaimBytes += groupReclaimable;
    sharedIosurfaceRawSumCount += rawRegionsSum;
    sharedIosurfaceRawSumBytes += rawBytes;
  }

  // 3. Aggregate GPU helper graphics separately (never added into WebContent charge)
  const gpuProcs = [...gpuSet].map((pid) => procByPid.get(pid)).filter(Boolean);
  let gpuSummary = {
    status: "unavailable",
    physical_footprint_bytes: null,
    physical_footprint_peak_bytes: null,
    graphics_dirty_bytes: null,
    graphics_purgeable_bytes: null
  };
  if (gpuProcs.length > 0) {
    let gpuFp = 0;
    let gpuPeak = 0;
    let hasGpuPeak = false;
    let gpuGraphicsDirty = 0;
    let gpuGraphicsReclaimable = 0;
    for (const proc of gpuProcs) {
      gpuFp += parseMacSizeToBytes(proc.footprint ?? proc.auxiliary?.phys_footprint) ?? 0;
      const pk = parseMacSizeToBytes(proc.auxiliary?.phys_footprint_peak ?? proc.footprint_peak);
      if (pk !== null) {
        gpuPeak += pk;
        hasGpuPeak = true;
      }
      const cats = proc.categories && typeof proc.categories === "object" ? Object.entries(proc.categories) : [];
      for (const [catName, entry] of cats) {
        if (!entry || typeof entry !== "object") continue;
        if (isGraphicsCategoryName(catName)) {
          gpuGraphicsDirty += parseMacSizeToBytes(entry.dirty ?? 0) ?? 0;
          gpuGraphicsReclaimable += parseMacSizeToBytes(entry.reclaimable ?? 0) ?? 0;
        }
      }
    }
    gpuSummary = {
      status: "available",
      physical_footprint_bytes: gpuFp,
      physical_footprint_peak_bytes: hasGpuPeak ? gpuPeak : null,
      graphics_dirty_bytes: gpuGraphicsDirty,
      graphics_purgeable_bytes: gpuGraphicsReclaimable
    };
  }

  const activeDirtyCount = webPrivateIosurfaceActiveCount + sharedIosurfaceActiveCount;
  const activeDirtyBytes = webPrivateIosurfaceDirty + sharedIosurfaceActiveBytes;
  const reusableCount = webPrivateIosurfaceReclaimableCount + sharedIosurfaceReclaimCount;
  const reusableBytes = webPrivateIosurfaceReclaimable + sharedIosurfaceReclaimBytes;
  const dedupCount = activeDirtyCount + reusableCount;
  const dedupBytes = activeDirtyBytes + reusableBytes;

  const rawSumCount =
    webPrivateIosurfaceActiveCount + webPrivateIosurfaceReclaimableCount + sharedIosurfaceRawSumCount;
  const rawSumBytes =
    webPrivateIosurfaceDirty + webPrivateIosurfaceReclaimable + sharedIosurfaceRawSumBytes;

  const overallFootprint = parseMacSizeToBytes(
    parsed?.["total footprint"] ?? parsed?.total_footprint ?? parsed?.footprint
  );

  const webNonCompressedDirty = Math.max(0, webDirtyPlusSwapped - webSwapped);

  return {
    status: "available",
    overall_footprint_bytes: overallFootprint,
    webcontent: {
      status: "available",
      physical_footprint_bytes: webFootprint,
      physical_footprint_peak_bytes: hasWebPeak ? webPeak : null,
      dirty_bytes: webNonCompressedDirty,
      swapped_bytes: webSwapped,
      purgeable_bytes: webReclaimable,
      graphics_charge_bytes: webGraphicsCharge,
      graphics_purgeable_bytes: webGraphicsReclaimable,
      non_graphics_footprint_bytes: Math.max(0, webFootprint - webGraphicsCharge)
    },
    gpu: gpuSummary,
    iosurface: {
      status: "available",
      dedup_method: "footprint_shared_dedup",
      count: dedupCount,
      bytes: dedupBytes,
      active_dirty_count: activeDirtyCount,
      active_dirty_bytes: activeDirtyBytes,
      reusable_purgeable_count: reusableCount,
      reusable_purgeable_bytes: reusableBytes,
      shared_mapping_groups: sharedIosurfaceGroups,
      shared_overlap_deducted_count: Math.max(0, rawSumCount - dedupCount),
      shared_overlap_deducted_bytes: Math.max(0, rawSumBytes - dedupBytes),
      raw_sum_count: rawSumCount,
      raw_sum_bytes: rawSumBytes
    }
  };
}

function splitRegionCounts(totalRegions, dirtyBytes, reclaimableBytes) {
  if (totalRegions <= 0) return { activeCount: 0, reclaimCount: 0 };
  if (dirtyBytes > 0 && reclaimableBytes === 0) {
    return { activeCount: totalRegions, reclaimCount: 0 };
  }
  if (reclaimableBytes > 0 && dirtyBytes === 0) {
    return { activeCount: 0, reclaimCount: totalRegions };
  }
  if (dirtyBytes === 0 && reclaimableBytes === 0) {
    return { activeCount: 0, reclaimCount: totalRegions };
  }
  const activeCount = Math.max(
    1,
    Math.min(
      totalRegions - (totalRegions >= 2 ? 1 : 0),
      Math.round((totalRegions * dirtyBytes) / (dirtyBytes + reclaimableBytes))
    )
  );
  return { activeCount, reclaimCount: Math.max(0, totalRegions - activeCount) };
}

/**
 * Parse WKWebView `_caLayerTreeAsText` S-expression into aggregate layer counts
 * and areas (raw tree text is discarded immediately).
 */
export function parseCaLayerTree(treeText, { displayScale = 1 } = {}) {
  const empty = (status = "unavailable") => ({
    status,
    live_layer_count: null,
    active_layer_count: null,
    backing_tile_layer_count: null,
    summed_layer_area_px2: null,
    summed_backing_tile_area_px2: null,
    estimated_backing_bytes_at_scale: null,
    display_scale: displayScale
  });

  if (typeof treeText !== "string" || !treeText.trim()) return empty("unavailable");
  if (!treeText.includes("layer bounds")) return empty("failed");

  const nodes = [];
  const stack = [];
  let i = 0;
  const n = treeText.length;

  while (i < n) {
    const ch = treeText[i];
    if (ch === "(") {
      const start = i;
      // Read opening tag up to whitespace or '(' or ')'
      let j = i + 1;
      while (j < n && /\s/.test(treeText[j])) j += 1;
      let tagEnd = j;
      while (tagEnd < n && !/[\s()]/.test(treeText[tagEnd])) tagEnd += 1;
      const firstWord = treeText.slice(j, tagEnd);

      const frame = {
        start,
        firstWord,
        isLayerNode: false,
        hasSublayers: false,
        width: null,
        height: null,
        opacity: 1
      };
      stack.push(frame);
      i += 1;
      continue;
    }

    if (ch === ")") {
      const frame = stack.pop();
      if (!frame) {
        i += 1;
        continue;
      }
      const parent = stack[stack.length - 1] ?? null;

      if (frame.firstWord === "layer") {
        const snippet = treeText.slice(frame.start, i + 1);
        const boundsMatch =
          /\(\s*layer\s+bounds\s+\[[^\]]*width:\s*(-?\d+(?:\.\d+)?)\s+height:\s*(-?\d+(?:\.\d+)?)\s*\]/i.exec(
            snippet
          );
        if (boundsMatch && parent) {
          parent.isLayerNode = true;
          parent.width = Number(boundsMatch[1]);
          parent.height = Number(boundsMatch[2]);
        }
        const opacityMatch = /\(\s*layer\s+opacity\s+(-?\d+(?:\.\d+)?)\s*\)/i.exec(snippet);
        if (opacityMatch && parent) {
          parent.opacity = Number(opacityMatch[1]);
        }
      } else if (frame.firstWord === "sublayers") {
        if (parent) parent.hasSublayers = true;
      } else if (frame.isLayerNode) {
        nodes.push({
          width: frame.width ?? 0,
          height: frame.height ?? 0,
          opacity: frame.opacity,
          hasSublayers: frame.hasSublayers
        });
      }

      i += 1;
      continue;
    }

    i += 1;
  }

  if (nodes.length === 0) return empty("failed");

  let activeCount = 0;
  let backingTileCount = 0;
  let summedArea = 0;
  let summedTileArea = 0;

  for (const node of nodes) {
    const w = Math.max(0, node.width);
    const h = Math.max(0, node.height);
    const area = w * h;
    const isActive = area > 0 && node.opacity > 0;
    if (!isActive) continue;

    activeCount += 1;
    summedArea += area;

    // WebKit TileController backing tiles are active leaf CALayers bounded to
    // the 512x512 logical-point tile grid.
    if (!node.hasSublayers && w <= 512 && h <= 512) {
      backingTileCount += 1;
      summedTileArea += area;
    }
  }

  const scale = Number.isFinite(displayScale) && displayScale > 0 ? displayScale : 1;
  return {
    status: "available",
    live_layer_count: nodes.length,
    active_layer_count: activeCount,
    backing_tile_layer_count: backingTileCount,
    summed_layer_area_px2: Math.round(summedArea),
    summed_backing_tile_area_px2: Math.round(summedTileArea),
    estimated_backing_bytes_at_scale: Math.round(summedTileArea * scale * scale * 4),
    display_scale: scale
  };
}

/**
 * Parse WKWebView `_scrollingTreeAsText` into aggregate scrolling/sticky counts.
 */
export function parseScrollingTree(treeText) {
  if (typeof treeText !== "string" || !treeText.trim()) {
    return {
      status: "unavailable",
      frame_scrolling_nodes: 0,
      overflow_scrolling_nodes: 0,
      sticky_nodes: 0,
      scroll_proxy_nodes: 0
    };
  }
  const countMatches = (re) => [...treeText.matchAll(re)].length;
  const frameNodes = countMatches(/\(\s*frame scrolling node\b/gi);
  const overflowNodes = countMatches(/\(\s*overflow scrolling node\b/gi);
  const stickyNodes = countMatches(/\(\s*sticky node\b/gi);
  const proxyNodes = countMatches(/\(\s*overflow scroll proxy node\b/gi);
  if (frameNodes + overflowNodes + stickyNodes + proxyNodes === 0 && !treeText.includes("scrolling tree")) {
    return {
      status: "failed",
      frame_scrolling_nodes: 0,
      overflow_scrolling_nodes: 0,
      sticky_nodes: 0,
      scroll_proxy_nodes: 0
    };
  }
  return {
    status: "available",
    frame_scrolling_nodes: frameNodes,
    overflow_scrolling_nodes: overflowNodes,
    sticky_nodes: stickyNodes,
    scroll_proxy_nodes: proxyNodes
  };
}

/**
 * Combine DOM computed-style compositing trigger counts, scrolling tree counts,
 * and tiled backing layer counts into a closed aggregate reason map.
 */
export function summarizeCompositingReasons({
  scrollingTree = null,
  domReasons = null,
  backingTileLayerCount = null,
  domNodeCount = null,
  mountedTimelineRows = null
} = {}) {
  const hasScrolling = scrollingTree && scrollingTree.status === "available";
  const hasDom = domReasons && typeof domReasons === "object";
  const hasTiles = typeof backingTileLayerCount === "number" && Number.isFinite(backingTileLayerCount);

  if (!hasScrolling && !hasDom && !hasTiles) {
    return {
      status: "unavailable",
      total_triggers: null,
      by_reason: Object.fromEntries(CLOSED_COMPOSITING_REASON_KEYS.map((k) => [k, null])),
      dom_node_count: finiteOrNull(domNodeCount),
      mounted_timeline_rows: finiteOrNull(mountedTimelineRows)
    };
  }

  const byReason = {};
  let total = 0;
  for (const key of CLOSED_COMPOSITING_REASON_KEYS) {
    let val = 0;
    if (key === "tiled_backing_layer") {
      val = hasTiles ? Math.max(0, Math.round(backingTileLayerCount)) : 0;
    } else if (key === "scrolling_tree_overflow_nodes") {
      val = hasScrolling ? scrollingTree.overflow_scrolling_nodes : 0;
    } else if (key === "scrolling_tree_sticky_nodes") {
      val = hasScrolling ? scrollingTree.sticky_nodes : 0;
    } else if (hasDom && Number.isFinite(domReasons[key])) {
      val = Math.max(0, Math.round(domReasons[key]));
    }
    byReason[key] = val;
    total += val;
  }

  return {
    status: "available",
    total_triggers: total,
    by_reason: byReason,
    dom_node_count: finiteOrNull(domNodeCount),
    mounted_timeline_rows: finiteOrNull(mountedTimelineRows)
  };
}

/**
 * Separate surviving WebContent graphics memory into:
 * 1. active_layers_bytes (backing bytes explained by currently active layers),
 * 2. reusable_buffers_bytes (purgeable / volatile / reclaimable pools), and
 * 3. unexplained_retention_bytes (non-purgeable dirty graphics charge above
 *    active layers and static baseline).
 */
export function classifyGraphicsRetention({
  graphicsChargeBytes = null,
  graphicsPurgeableBytes = null,
  estimatedActiveBackingBytes = null,
  staticBaselineGraphicsBytes = 0
} = {}) {
  const dirtyGraphics = finiteOrNull(graphicsChargeBytes);
  const reusable = finiteOrNull(graphicsPurgeableBytes);
  const activeEst = finiteOrNull(estimatedActiveBackingBytes);
  const baseline = finiteOrNull(staticBaselineGraphicsBytes) ?? 0;

  if (dirtyGraphics === null && reusable === null) {
    return {
      status: "unavailable",
      active_layers_bytes: null,
      reusable_buffers_bytes: null,
      unexplained_retention_bytes: null
    };
  }

  const activeLayersBytes =
    dirtyGraphics !== null && activeEst !== null ? Math.min(dirtyGraphics, Math.max(0, activeEst)) : null;

  const unexplainedRetentionBytes =
    dirtyGraphics !== null
      ? activeLayersBytes !== null
        ? Math.max(0, dirtyGraphics - Math.max(activeLayersBytes, Math.max(0, baseline)))
        : Math.max(0, dirtyGraphics - Math.max(0, baseline))
      : null;

  const status =
    activeLayersBytes !== null && reusable !== null && unexplainedRetentionBytes !== null
      ? "available"
      : "partial";

  return {
    status,
    active_layers_bytes: activeLayersBytes,
    reusable_buffers_bytes: reusable,
    unexplained_retention_bytes: unexplainedRetentionBytes
  };
}

/**
 * Assemble one normalized, aggregate-only WebKit graphics attribution sample.
 */
export function buildAttributionSample({
  timestampUtc = new Date().toISOString(),
  elapsedS = 0,
  checkpoint = "sample",
  scenario = "live_app",
  displayScale = 1,
  processIdentity = null,
  footprintBreakdown = null,
  vmmapSummary = null,
  layers = null,
  compositingReasons = null,
  staticBaselineGraphicsBytes = 0,
  displayLinkCadence = null
} = {}) {
  const pid = Number.isInteger(processIdentity?.pid) && processIdentity.pid > 0 ? processIdentity.pid : null;
  const startTime =
    typeof processIdentity?.start_time === "string" && processIdentity.start_time.trim()
      ? processIdentity.start_time.trim()
      : vmmapSummary?.launch_time ?? null;
  const identityKey = pid !== null && startTime !== null ? `${pid}@${startTime}` : null;

  const fpWeb = footprintBreakdown?.status === "available" ? footprintBreakdown.webcontent : null;
  const fpGpu = footprintBreakdown?.status === "available" ? footprintBreakdown.gpu : null;
  const vmOk = vmmapSummary?.status === "available" ? vmmapSummary : null;

  const physicalFootprint = fpWeb?.physical_footprint_bytes ?? vmOk?.physical_footprint_bytes ?? null;
  const physicalPeak = fpWeb?.physical_footprint_peak_bytes ?? vmOk?.physical_footprint_peak_bytes ?? null;
  const dirtyBytes = fpWeb?.dirty_bytes ?? vmOk?.dirty_bytes ?? null;
  const swappedBytes = fpWeb?.swapped_bytes ?? vmOk?.swapped_bytes ?? null;
  const purgeableBytes = fpWeb?.purgeable_bytes ?? vmOk?.purgeable_bytes ?? null;
  const graphicsCharge = fpWeb?.graphics_charge_bytes ?? vmOk?.graphics_charge_bytes ?? null;
  const graphicsPurgeable = fpWeb?.graphics_purgeable_bytes ?? vmOk?.graphics_volatile_bytes ?? null;
  const nonGraphics =
    fpWeb?.non_graphics_footprint_bytes ??
    (physicalFootprint !== null && graphicsCharge !== null
      ? Math.max(0, physicalFootprint - graphicsCharge)
      : null);

  let iosurface;
  if (footprintBreakdown?.iosurface?.status === "available") {
    iosurface = { ...footprintBreakdown.iosurface };
  } else if (vmOk) {
    const vmIoDirty = (vmOk.iosurface_dirty_bytes ?? 0) + (vmOk.iosurface_swapped_bytes ?? 0) + (vmOk.owned_unmapped_graphics_dirty_bytes ?? 0);
    const vmIoVolatile = vmOk.owned_unmapped_graphics_volatile_bytes ?? 0;
    const vmIoCount = (vmOk.iosurface_region_count ?? 0) + (vmOk.owned_unmapped_graphics_region_count ?? 0);
    const { activeCount, reclaimCount } = splitRegionCounts(vmIoCount, vmIoDirty, vmIoVolatile);
    iosurface = {
      status: "available",
      dedup_method: "vmmap_summary_single_charge_bound",
      count: vmIoCount,
      bytes: vmIoDirty + vmIoVolatile,
      active_dirty_count: activeCount,
      active_dirty_bytes: vmIoDirty,
      reusable_purgeable_count: reclaimCount,
      reusable_purgeable_bytes: vmIoVolatile,
      shared_mapping_groups: 0,
      shared_overlap_deducted_count: 0,
      shared_overlap_deducted_bytes: 0,
      raw_sum_count: vmIoCount,
      raw_sum_bytes: vmIoDirty + vmIoVolatile
    };
  } else {
    iosurface = {
      status: "unavailable",
      dedup_method: "unavailable",
      count: null,
      bytes: null,
      active_dirty_count: null,
      active_dirty_bytes: null,
      reusable_purgeable_count: null,
      reusable_purgeable_bytes: null,
      shared_mapping_groups: 0,
      shared_overlap_deducted_count: null,
      shared_overlap_deducted_bytes: null,
      raw_sum_count: null,
      raw_sum_bytes: null
    };
  }

  const normalizedLayers =
    layers && typeof layers === "object"
      ? {
          status: layers.status ?? "unavailable",
          live_layer_count: finiteOrNull(layers.live_layer_count),
          active_layer_count: finiteOrNull(layers.active_layer_count),
          backing_tile_layer_count: finiteOrNull(layers.backing_tile_layer_count),
          summed_layer_area_px2: finiteOrNull(layers.summed_layer_area_px2),
          summed_backing_tile_area_px2: finiteOrNull(layers.summed_backing_tile_area_px2),
          estimated_backing_bytes_at_scale: finiteOrNull(layers.estimated_backing_bytes_at_scale),
          display_scale: finiteOrNull(layers.display_scale) ?? displayScale
        }
      : {
          status: "unavailable",
          live_layer_count: null,
          active_layer_count: null,
          backing_tile_layer_count: null,
          summed_layer_area_px2: null,
          summed_backing_tile_area_px2: null,
          estimated_backing_bytes_at_scale: null,
          display_scale: displayScale
        };

  const normalizedReasons =
    compositingReasons && typeof compositingReasons === "object"
      ? compositingReasons
      : summarizeCompositingReasons();

  const retentionBreakdown = classifyGraphicsRetention({
    graphicsChargeBytes: graphicsCharge,
    graphicsPurgeableBytes: graphicsPurgeable ?? iosurface.reusable_purgeable_bytes,
    estimatedActiveBackingBytes: normalizedLayers.estimated_backing_bytes_at_scale,
    staticBaselineGraphicsBytes
  });

  return {
    timestamp_utc: String(timestampUtc),
    elapsed_s: Number.isFinite(elapsedS) ? Math.round(elapsedS) : 0,
    checkpoint: String(checkpoint),
    scenario: String(scenario),
    process_identity: {
      status: identityKey !== null ? "available" : "unavailable",
      pid,
      start_time: startTime,
      identity_key: identityKey
    },
    memory: {
      status: physicalFootprint !== null ? "available" : "unavailable",
      physical_footprint_bytes: physicalFootprint,
      physical_footprint_peak_bytes: physicalPeak,
      dirty_bytes: dirtyBytes,
      swapped_bytes: swappedBytes,
      purgeable_bytes: purgeableBytes,
      graphics_charge_bytes: graphicsCharge,
      graphics_purgeable_bytes: graphicsPurgeable,
      non_graphics_footprint_bytes: nonGraphics,
      gpu_graphics_dirty_bytes: fpGpu?.graphics_dirty_bytes ?? null,
      gpu_graphics_purgeable_bytes: fpGpu?.graphics_purgeable_bytes ?? null
    },
    iosurface,
    layers: normalizedLayers,
    compositing_reasons: normalizedReasons,
    retention_breakdown: retentionBreakdown,
    display_link_callback_cadence: parseDisplayLinkCadence(displayLinkCadence)
  };
}

/**
 * Segment samples by WebContent process identity (`pid@start_time`).
 * Never merges samples across a PID change OR a reused PID whose `start_time`
 * changed. Also integrates with `extractAnnotations` from
 * `scripts/lib/macos-memory-regression.mjs`.
 */
export function segmentSamplesByProcessIdentity(samples = []) {
  const generations = [];
  const processReplacements = [];
  let current = null;

  for (const sample of samples) {
    const id = sample?.process_identity ?? {};
    const key = id.identity_key ?? null;
    const pid = id.pid ?? null;
    const startTime = id.start_time ?? null;

    if (!current) {
      current = {
        generation_index: 0,
        identity_key: key,
        pid,
        start_time: startTime,
        sample_count: 1,
        checkpoints: [sample.checkpoint]
      };
      generations.push(current);
      continue;
    }

    if (current.identity_key !== key) {
      let reason = "identity_changed";
      if (current.pid !== pid) {
        reason = "pid_changed";
      } else if (current.start_time !== startTime) {
        reason = "start_time_changed_same_pid";
      }
      processReplacements.push({
        at_elapsed_s: sample.elapsed_s ?? null,
        at_checkpoint: sample.checkpoint ?? null,
        reason,
        previous_identity: current.identity_key,
        current_identity: key,
        previous_pid: current.pid,
        current_pid: pid,
        previous_start_time: current.start_time,
        current_start_time: startTime
      });
      current = {
        generation_index: generations.length,
        identity_key: key,
        pid,
        start_time: startTime,
        sample_count: 1,
        checkpoints: [sample.checkpoint]
      };
      generations.push(current);
    } else {
      current.sample_count += 1;
      current.checkpoints.push(sample.checkpoint);
    }
  }

  // Bridge to macos-memory-regression.mjs extractAnnotations so PID turnover
  // and start-time replacements share the #2506 annotation vocabulary.
  const regressionSamples = samples.map((s) => ({
    elapsed_s: s.elapsed_s,
    timestamp_utc: s.timestamp_utc,
    aggregate: {
      webcontent: {
        pids: Number.isInteger(s?.process_identity?.pid) ? [s.process_identity.pid] : []
      }
    }
  }));
  const externalStartTimeRestarts = processReplacements
    .filter((r) => r.reason === "start_time_changed_same_pid")
    .map((r) => ({
      kind: "process_restart",
      source: "start_time_turnover",
      role: "webcontent",
      elapsed_s: r.at_elapsed_s,
      previous_pids: r.previous_pid ? [r.previous_pid] : [],
      current_pids: r.current_pid ? [r.current_pid] : []
    }));
  const annotations = extractAnnotations(regressionSamples, externalStartTimeRestarts);

  return {
    generations,
    process_replacements: processReplacements,
    had_process_replacement: processReplacements.length > 0,
    annotations
  };
}

/**
 * Validate one attribution sample, throwing if any required field disappeared,
 * if shared IOSurfaces appear double-counted, or if private data is present.
 */
export function validateAttributionSample(sample) {
  if (!sample || typeof sample !== "object") {
    throw new Error("Missing required attribution sample object.");
  }

  for (const topKey of REQUIRED_WEBKIT_GRAPHICS_SAMPLE_FIELDS) {
    if (!Object.hasOwn(sample, topKey) || sample[topKey] === undefined) {
      throw new Error(`Missing required top-level field: ${topKey}`);
    }
  }

  const requiredNested = {
    process_identity: ["status", "pid", "start_time", "identity_key"],
    memory: [
      "status",
      "physical_footprint_bytes",
      "dirty_bytes",
      "swapped_bytes",
      "purgeable_bytes",
      "graphics_charge_bytes"
    ],
    iosurface: [
      "status",
      "dedup_method",
      "count",
      "bytes",
      "active_dirty_count",
      "active_dirty_bytes",
      "reusable_purgeable_count",
      "reusable_purgeable_bytes",
      "shared_overlap_deducted_count",
      "shared_overlap_deducted_bytes",
      "raw_sum_count",
      "raw_sum_bytes"
    ],
    layers: [
      "status",
      "live_layer_count",
      "active_layer_count",
      "backing_tile_layer_count",
      "summed_layer_area_px2"
    ],
    compositing_reasons: ["status", "by_reason"],
    retention_breakdown: [
      "status",
      "active_layers_bytes",
      "reusable_buffers_bytes",
      "unexplained_retention_bytes"
    ]
  };

  for (const [section, keys] of Object.entries(requiredNested)) {
    const obj = sample[section];
    if (!obj || typeof obj !== "object") {
      throw new Error(`Missing required section object: ${section}`);
    }
    for (const key of keys) {
      if (!Object.hasOwn(obj, key) || obj[key] === undefined) {
        throw new Error(`Missing required field: ${section}.${key}`);
      }
    }
  }

  // display_link_callback_cadence was added after schema version 1 shipped; legacy saved reports
  // without it remain valid and are treated as unavailable on read.
  if (sample.display_link_callback_cadence !== undefined) {
    const fp = sample.display_link_callback_cadence;
    if (!fp || typeof fp !== "object") {
      throw new Error("Missing required section object: display_link_callback_cadence");
    }
    for (const key of ["status", "source", "p50_ms", "p95_ms", "max_ms", "long_interval_count"]) {
      if (!Object.hasOwn(fp, key) || fp[key] === undefined) {
        throw new Error(`Missing required field: display_link_callback_cadence.${key}`);
      }
    }
  }

  // Validate process_identity consistency
  const pid = sample.process_identity.pid;
  const startTime = sample.process_identity.start_time;
  const idKey = sample.process_identity.identity_key;
  if (sample.process_identity.status === "available") {
    if (!Number.isInteger(pid) || pid <= 0 || typeof startTime !== "string" || !startTime.trim()) {
      throw new Error("Available process_identity requires positive integer pid and non-empty start_time.");
    }
    if (idKey !== `${pid}@${startTime}`) {
      throw new Error(`process_identity.identity_key mismatch (${idKey} vs ${pid}@${startTime}).`);
    }
  }

  // Validate shared IOSurface deduplication invariant (fail on double counting!)
  const io = sample.iosurface;
  if (io.status === "available") {
    if (
      !isNonNegativeNumber(io.count) ||
      !isNonNegativeNumber(io.bytes) ||
      !isNonNegativeNumber(io.active_dirty_count) ||
      !isNonNegativeNumber(io.active_dirty_bytes) ||
      !isNonNegativeNumber(io.reusable_purgeable_count) ||
      !isNonNegativeNumber(io.reusable_purgeable_bytes)
    ) {
      throw new Error("Available iosurface section requires non-negative counts and byte totals.");
    }
    // If multi-PID shared IOSurface groups exist, both byte overlap and count overlap
    // MUST be deducted (zero deduction when shared groups exist means double counting!).
    if (io.shared_mapping_groups > 0) {
      if (io.count > 0 && io.shared_overlap_deducted_count <= 0) {
        throw new Error(
          "Shared IOSurface region count double-counted: shared_mapping_groups > 0 but shared_overlap_deducted_count is 0."
        );
      }
      if (io.bytes > 0 && io.shared_overlap_deducted_bytes <= 0) {
        throw new Error(
          "Shared IOSurface bytes double-counted: shared_mapping_groups > 0 but shared_overlap_deducted_bytes is 0."
        );
      }
    }
    if (io.active_dirty_bytes + io.reusable_purgeable_bytes !== io.bytes) {
      throw new Error(
        `IOSurface bytes inconsistency: active (${io.active_dirty_bytes}) + reusable (${io.reusable_purgeable_bytes}) !== total (${io.bytes}).`
      );
    }
    if (io.active_dirty_count + io.reusable_purgeable_count !== io.count) {
      throw new Error(
        `IOSurface count inconsistency: active (${io.active_dirty_count}) + reusable (${io.reusable_purgeable_count}) !== total (${io.count}).`
      );
    }
    if (isNonNegativeNumber(io.raw_sum_bytes) && io.bytes > io.raw_sum_bytes) {
      throw new Error("IOSurface deduplicated bytes cannot exceed raw_sum_bytes.");
    }
    if (isNonNegativeNumber(io.raw_sum_count) && io.count > io.raw_sum_count) {
      throw new Error("IOSurface deduplicated count cannot exceed raw_sum_count.");
    }
    if (
      isNonNegativeNumber(io.raw_sum_bytes) &&
      isNonNegativeNumber(io.shared_overlap_deducted_bytes) &&
      io.bytes + io.shared_overlap_deducted_bytes !== io.raw_sum_bytes
    ) {
      throw new Error(
        "IOSurface shared overlap deduction mismatch: bytes + shared_overlap_deducted_bytes !== raw_sum_bytes."
      );
    }
    if (
      isNonNegativeNumber(io.raw_sum_count) &&
      isNonNegativeNumber(io.shared_overlap_deducted_count) &&
      io.count + io.shared_overlap_deducted_count !== io.raw_sum_count
    ) {
      throw new Error(
        "IOSurface shared overlap count mismatch: count + shared_overlap_deducted_count !== raw_sum_count."
      );
    }
  }

  assertPrivateDataFree(sample);
  return true;
}

function summarizeScenario(samples = []) {
  const segmented = segmentSamplesByProcessIdentity(samples);
  const byCheckpoint = {};
  for (const s of samples) {
    byCheckpoint[s.checkpoint] = s;
  }

  let peakGraphicsBytes = null;
  let peakFootprintBytes = null;
  let peakIosurfaceBytes = null;
  let peakIosurfaceCount = null;
  let peakActiveLayers = null;

  for (const s of samples) {
    const g = finiteOrNull(s.memory?.graphics_charge_bytes);
    const f = finiteOrNull(s.memory?.physical_footprint_bytes);
    const ib = finiteOrNull(s.iosurface?.bytes);
    const ic = finiteOrNull(s.iosurface?.count);
    const al = finiteOrNull(s.layers?.active_layer_count);
    if (g !== null) peakGraphicsBytes = peakGraphicsBytes === null ? g : Math.max(peakGraphicsBytes, g);
    if (f !== null) peakFootprintBytes = peakFootprintBytes === null ? f : Math.max(peakFootprintBytes, f);
    if (ib !== null) peakIosurfaceBytes = peakIosurfaceBytes === null ? ib : Math.max(peakIosurfaceBytes, ib);
    if (ic !== null) peakIosurfaceCount = peakIosurfaceCount === null ? ic : Math.max(peakIosurfaceCount, ic);
    if (al !== null) peakActiveLayers = peakActiveLayers === null ? al : Math.max(peakActiveLayers, al);
  }

  const first = samples[0] ?? null;
  const last = samples[samples.length - 1] ?? null;
  const sameGenerationEndpoints =
    first !== null &&
    last !== null &&
    !segmented.had_process_replacement &&
    first.process_identity?.identity_key !== null &&
    first.process_identity?.identity_key === last.process_identity?.identity_key;

  const deltaGraphics =
    sameGenerationEndpoints &&
    finiteOrNull(first.memory?.graphics_charge_bytes) !== null &&
    finiteOrNull(last.memory?.graphics_charge_bytes) !== null
      ? last.memory.graphics_charge_bytes - first.memory.graphics_charge_bytes
      : null;

  return {
    sample_count: samples.length,
    generations: segmented.generations,
    process_replacements: segmented.process_replacements,
    had_process_replacement: segmented.had_process_replacement,
    annotations: segmented.annotations,
    peaks: {
      graphics_charge_bytes: peakGraphicsBytes,
      physical_footprint_bytes: peakFootprintBytes,
      iosurface_bytes: peakIosurfaceBytes,
      iosurface_count: peakIosurfaceCount,
      active_layer_count: peakActiveLayers
    },
    endpoint_delta_same_generation_only: {
      comparable: sameGenerationEndpoints,
      graphics_charge_delta_bytes: deltaGraphics
    },
    checkpoints: byCheckpoint,
    samples
  };
}

/**
 * Aggregate per-cycle repeated width/room change checkpoints
 * (`cycle_<N>_width`, `cycle_<N>_room`) into stable rows for Markdown tables.
 * Unavailable measurements stay null (rendered as "unavailable").
 */
export function summarizeCycles(samples = []) {
  const rows = [];
  for (const sample of samples) {
    const match = /^cycle_(\d+)_(width|room)$/.exec(String(sample?.checkpoint ?? ""));
    if (!match) continue;
    const iosurfaceAvailable = sample?.iosurface?.status === "available";
    const pacing =
      sample?.display_link_callback_cadence && typeof sample.display_link_callback_cadence === "object"
        ? sample.display_link_callback_cadence
        : parseDisplayLinkCadence(sample?.display_link_callback_cadence);
    rows.push({
      cycle: Number(match[1]),
      step: match[2],
      checkpoint: sample.checkpoint,
      iosurface_resident_bytes: iosurfaceAvailable
        ? finiteOrNull(sample.iosurface.bytes)
        : null,
      iosurface_reusable_bytes: iosurfaceAvailable
        ? finiteOrNull(sample.iosurface.reusable_purgeable_bytes)
        : null,
      webcontent_graphics_bytes: finiteOrNull(sample?.memory?.graphics_charge_bytes),
      display_link_callback_cadence: pacing
    });
  }
  rows.sort((a, b) => {
    if (a.cycle !== b.cycle) return a.cycle - b.cycle;
    if (a.step === b.step) return 0;
    return a.step === "width" ? -1 : 1;
  });
  const cycleNumbers = [...new Set(rows.map((r) => r.cycle))].sort((a, b) => a - b);
  return {
    cycle_count: cycleNumbers.length,
    steps: rows
  };
}

/**
 * Analyze a controlled comparison between (a) static control page and
 * (b) virtualized 3,000-row timeline (scroll, room change, width change,
 * leave room, idle).
 */
export function analyzeComparisonReport({
  metadata = {},
  staticControlSamples = [],
  timelineSamples = [],
  liveAppSamples = []
} = {}) {
  for (const s of [...staticControlSamples, ...timelineSamples, ...liveAppSamples]) {
    validateAttributionSample(s);
  }

  const staticControl = summarizeScenario(staticControlSamples);
  const timeline = summarizeScenario(timelineSamples);
  const liveApp = liveAppSamples.length > 0 ? summarizeScenario(liveAppSamples) : null;

  const leaveImmediate = timeline.checkpoints.after_leave_room_immediate ?? null;
  const idleFinal =
    timeline.checkpoints.after_idle_300s ??
    timeline.checkpoints.after_idle_60s ??
    timeline.checkpoints.after_idle_10s ??
    timeline.samples[timeline.samples.length - 1] ??
    null;
  const staticIdle =
    staticControl.checkpoints.after_idle_60s ??
    staticControl.checkpoints.after_idle_10s ??
    staticControl.samples[staticControl.samples.length - 1] ??
    null;

  const survivingComparison = {
    comparable: !timeline.had_process_replacement && leaveImmediate !== null && idleFinal !== null,
    static_control_graphics_bytes: staticIdle?.memory?.graphics_charge_bytes ?? null,
    static_control_iosurface_count: staticIdle?.iosurface?.count ?? null,
    timeline_peak_graphics_bytes: timeline.peaks.graphics_charge_bytes,
    timeline_after_leave_graphics_bytes: leaveImmediate?.memory?.graphics_charge_bytes ?? null,
    timeline_after_leave_iosurface_count: leaveImmediate?.iosurface?.count ?? null,
    timeline_after_idle_graphics_bytes: idleFinal?.memory?.graphics_charge_bytes ?? null,
    timeline_after_idle_iosurface_count: idleFinal?.iosurface?.count ?? null,
    timeline_after_idle_retention_breakdown: idleFinal?.retention_breakdown ?? null,
    excess_over_static_after_idle_bytes:
      finiteOrNull(idleFinal?.memory?.graphics_charge_bytes) !== null &&
      finiteOrNull(staticIdle?.memory?.graphics_charge_bytes) !== null
        ? idleFinal.memory.graphics_charge_bytes - staticIdle.memory.graphics_charge_bytes
        : null
  };

  const report = {
    schema_version: ATTRIBUTION_SCHEMA_VERSION,
    regression_schema_version: REGRESSION_SCHEMA_VERSION,
    metadata: {
      captured_utc: metadata.captured_utc ?? new Date().toISOString(),
      git_sha: metadata.git_sha ?? "unknown",
      os: metadata.os ?? process.platform,
      arch: metadata.arch ?? process.arch,
      os_version: metadata.os_version ?? "unavailable",
      fixture: metadata.fixture ?? "synthetic-3000-row-timeline",
      server: metadata.server ?? "local-http-disposable",
      window_size: metadata.window_size ?? "1280x820",
      display_scale: metadata.display_scale ?? 2,
      cycles: metadata.cycles ?? null,
      width_sequence: Array.isArray(metadata.width_sequence)
        ? metadata.width_sequence
        : null,
      room_sequence: Array.isArray(metadata.room_sequence)
        ? metadata.room_sequence
        : null
    },
    webkit_frame_pacing: { status: "unavailable" },
    static_control: staticControl,
    timeline,
    ...(liveApp ? { live_app: liveApp } : {}),
    cycles: summarizeCycles(timelineSamples),
    surviving_surfaces_after_leave_room: survivingComparison,
    limits_of_attribution: LIMITS_OF_ATTRIBUTION
  };

  validateAttributionReport(report);
  return report;
}

/**
 * Validate a complete attribution report, failing closed if any sample is
 * invalid, if any replaced WebContent process was silently merged or
 * mis-attributed, if shared surfaces were double-counted, or if limits of
 * attribution / privacy checks fail.
 */
export function validateAttributionReport(report) {
  if (!report || typeof report !== "object") {
    throw new Error("Missing attribution report object.");
  }
  if (report.schema_version !== ATTRIBUTION_SCHEMA_VERSION) {
    throw new Error(`Unexpected attribution schema_version: ${report.schema_version}`);
  }
  if (
    !report.limits_of_attribution ||
    !Array.isArray(report.limits_of_attribution.cannot_separate) ||
    report.limits_of_attribution.cannot_separate.length === 0 ||
    !Array.isArray(report.limits_of_attribution.shared_iosurface_dedup_rules) ||
    report.limits_of_attribution.shared_iosurface_dedup_rules.length === 0
  ) {
    throw new Error("Attribution report must include non-empty limits_of_attribution notes.");
  }

  for (const scenarioName of ["static_control", "timeline", "live_app"]) {
    const bucket = report[scenarioName];
    if (!bucket) continue;
    const samples = Array.isArray(bucket.samples) ? bucket.samples : [];
    for (const s of samples) {
      validateAttributionSample(s);
    }
    const expected = segmentSamplesByProcessIdentity(samples);
    const actualGens = Array.isArray(bucket.generations) ? bucket.generations : [];
    const actualReplacements = Array.isArray(bucket.process_replacements)
      ? bucket.process_replacements
      : [];

    if (actualGens.length !== expected.generations.length) {
      throw new Error(
        `Process replacement mis-attribution in ${scenarioName}: expected ${expected.generations.length} identity generation(s), found ${actualGens.length}.`
      );
    }
    if (actualReplacements.length !== expected.process_replacements.length) {
      throw new Error(
        `Process replacement mis-attribution in ${scenarioName}: expected ${expected.process_replacements.length} replacement(s), found ${actualReplacements.length}.`
      );
    }
    for (let i = 0; i < expected.generations.length; i += 1) {
      if (
        actualGens[i].identity_key !== expected.generations[i].identity_key ||
        actualGens[i].sample_count !== expected.generations[i].sample_count
      ) {
        throw new Error(
          `Process identity mismatch in ${scenarioName} generation ${i}: expected ${expected.generations[i].identity_key} (${expected.generations[i].sample_count} samples).`
        );
      }
    }
  }

  assertPrivateDataFree(report);
  return true;
}

function formatNum(value, suffix = "") {
  if (typeof value !== "number" || !Number.isFinite(value)) return "unavailable";
  return `${value.toLocaleString("en-US")}${suffix}`;
}

/**
 * Render an aggregate, private-data-free Markdown summary table and limits note.
 */
export function formatAttributionMarkdown(report) {
  validateAttributionReport(report);
  const meta = report.metadata ?? {};
  const lines = [
    ATTRIBUTION_GENERATED_MD_MARKER,
    "# macOS WebKit Graphics Memory Attribution Report",
    "",
    `- **Schema version:** ${report.schema_version}`,
    `- **Revision:** \`${meta.git_sha ?? "unknown"}\``,
    `- **Platform:** \`${meta.os ?? "unknown"}\` / \`${meta.arch ?? "unknown"}\` (macOS \`${meta.os_version ?? "unavailable"}\`)`,
    `- **Fixture / server:** \`${meta.fixture ?? "unknown"}\` / \`${meta.server ?? "unknown"}\``,
    `- **Window size / display scale:** \`${meta.window_size ?? "unknown"}\` / \`${meta.display_scale ?? "unavailable"}x\``,
    "- **WebKit frame pacing:** unavailable (no frame presentations observed). Display-link callbacks do not measure presentations.",
    `- **WebContent process replacements:** static_control=${report.static_control?.process_replacements?.length ?? 0}, timeline=${report.timeline?.process_replacements?.length ?? 0}`,
    ""
  ];
  if (typeof meta.cycles === "number") {
    lines.splice(
      lines.length - 1,
      0,
      `- **Cycles (N):** ${meta.cycles}`,
      `- **Width sequence per cycle:** ${Array.isArray(meta.width_sequence) ? `\`${meta.width_sequence.join(" -> ")}\`` : "unavailable"}`,
      `- **Room sequence per cycle:** ${Array.isArray(meta.room_sequence) ? `\`${meta.room_sequence.join(" -> ")}\`` : "unavailable"}`
    );
  }

  const renderTable = (title, samples) => {
    lines.push(`## ${title}`, "");
    lines.push(
      "| Checkpoint | WebContent Identity | Footprint | Graphics Charge | Dirty / Purgeable | IOSurface (cnt / bytes) | Layers (live / active / tiles) | Summed Layer Area | Active / Reusable / Unexplained |"
    );
    lines.push("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for (const s of samples) {
      const id = s.process_identity?.identity_key ? `\`${s.process_identity.identity_key}\`` : "unavailable";
      const fp = formatBytesMiB(s.memory?.physical_footprint_bytes);
      const gfx = formatBytesMiB(s.memory?.graphics_charge_bytes);
      const dp = `${formatBytesMiB(s.memory?.dirty_bytes)} / ${formatBytesMiB(s.memory?.purgeable_bytes)}`;
      const io = `${formatNum(s.iosurface?.count)} / ${formatBytesMiB(s.iosurface?.bytes)}`;
      const ly = `${formatNum(s.layers?.live_layer_count)} / ${formatNum(s.layers?.active_layer_count)} / ${formatNum(s.layers?.backing_tile_layer_count)}`;
      const area = formatNum(s.layers?.summed_layer_area_px2, " px²");
      const ret = `${formatBytesMiB(s.retention_breakdown?.active_layers_bytes)} / ${formatBytesMiB(s.retention_breakdown?.reusable_buffers_bytes)} / ${formatBytesMiB(s.retention_breakdown?.unexplained_retention_bytes)}`;
      lines.push(`| \`${s.checkpoint}\` | ${id} | ${fp} | ${gfx} | ${dp} | ${io} | ${ly} | ${area} | ${ret} |`);
    }
    lines.push("");
  };

  if (report.static_control?.samples?.length) {
    renderTable("Static Control Page", report.static_control.samples);
  }
  if (report.timeline?.samples?.length) {
    renderTable("Virtualized 3,000-Row Timeline", report.timeline.samples);
  }
  if (report.live_app?.samples?.length) {
    renderTable("Live koushi-desktop App Verification", report.live_app.samples);
  }

  const cycleRows = report.cycles?.steps ?? [];
  if (cycleRows.length > 0) {
    lines.push(
      `## Repeated Width/Room Change Cycles (N = ${report.cycles.cycle_count})`,
      ""
    );
    lines.push(
      "| Cycle | Step | IOSurface resident | IOSurface reusable | WebContent graphics | Display-link callback cadence (p50 / p95 / max, long intervals) |"
    );
    lines.push("| ---: | --- | ---: | ---: | ---: | --- |");
    for (const row of cycleRows) {
      const cadence = row.display_link_callback_cadence;
      const cadenceText =
        cadence?.status === "available"
          ? `${formatNum(cadence.p50_ms, " ms")} / ${formatNum(cadence.p95_ms, " ms")} / ${formatNum(cadence.max_ms, " ms")} (long ${formatNum(cadence.long_interval_count)})`
          : "unavailable";
      lines.push(
        `| ${row.cycle} | \`${row.step}\` | ${formatBytesMiB(row.iosurface_resident_bytes)} | ${formatBytesMiB(row.iosurface_reusable_bytes)} | ${formatBytesMiB(row.webcontent_graphics_bytes)} | ${cadenceText} |`
      );
    }
    lines.push("");
  }

  const surv = report.surviving_surfaces_after_leave_room;
  if (surv) {
    const rb = surv.timeline_after_idle_retention_breakdown ?? {};
    lines.push("## Surviving Surfaces & Retention Breakdown (Post-Room-Leave + Idle)", "");
    lines.push(`- **Static control graphics charge (idle):** ${formatBytesMiB(surv.static_control_graphics_bytes)} (${formatNum(surv.static_control_iosurface_count)} IOSurfaces)`);
    lines.push(`- **Timeline peak graphics charge:** ${formatBytesMiB(surv.timeline_peak_graphics_bytes)}`);
    lines.push(`- **Timeline immediately after leaving room:** ${formatBytesMiB(surv.timeline_after_leave_graphics_bytes)} (${formatNum(surv.timeline_after_leave_iosurface_count)} IOSurfaces)`);
    lines.push(`- **Timeline after idle settle:** ${formatBytesMiB(surv.timeline_after_idle_graphics_bytes)} (${formatNum(surv.timeline_after_idle_iosurface_count)} IOSurfaces)`);
    lines.push(`- **Active layers:** ${formatBytesMiB(rb.active_layers_bytes)}`);
    lines.push(`- **Reusable buffers (purgeable):** ${formatBytesMiB(rb.reusable_buffers_bytes)}`);
    lines.push(`- **Unexplained retention:** ${formatBytesMiB(rb.unexplained_retention_bytes)}`);
    lines.push("");
  }

  lines.push("## Limits of attribution", "");
  lines.push("### What the counters cannot separate", "");
  for (const item of report.limits_of_attribution.cannot_separate) {
    lines.push(`- ${item}`);
  }
  lines.push("", "### How shared IOSurface mappings are deduplicated", "");
  for (const item of report.limits_of_attribution.shared_iosurface_dedup_rules) {
    lines.push(`- ${item}`);
  }
  lines.push("");

  const md = lines.join("\n");
  assertPrivateDataFree(md);
  return md;
}
