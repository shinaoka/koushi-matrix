// Pure parsing, process attribution, IOSurface single-charge accounting,
// idle-window growth-per-hour derivation, and private-data-free formatting
// for the macOS desktop memory baseline harness (Refs #2503).
//
// Zero external dependencies; runs identically on macOS, Linux, and Windows so
// all parsing, math, and privacy guards are unit-tested cross-platform.

export const SAMPLER_SCHEMA_VERSION = 1;

export const MIB = 1024 * 1024;
export const SECONDS_PER_HOUR = 3600;

// Provisional reference targets quoted from issue #2503.
// Informational only: this harness NEVER enforces pass/fail thresholds (#2506).
export const PROVISIONAL_REFERENCE_TARGETS = Object.freeze({
  native_mib: 300,
  webcontent_mib: 400,
  gpu_and_networking_mib: 100,
  overall_mib: 800,
  sustained_growth_mib_per_hour: 5
});

export const DEFAULT_PROTOCOL = Object.freeze({
  warmup_seconds: 300,
  idle_seconds: 1800,
  interval_seconds: 60
});

// Region types classified as "empty large and realloc" in macOS vmmap --summary,
// matching the #2503 starting evidence breakdown.
const EMPTY_LARGE_AND_REALLOC_REGION_TYPES = new Set([
  "malloc_large (empty)",
  "malloc_large_reusable",
  "malloc_realloc",
  "malloc_realloc (empty)"
]);

// Broader set of all empty/reusable MALLOC regions reported separately for context.
const ALL_EMPTY_MALLOC_REGION_TYPES = new Set([
  ...EMPTY_LARGE_AND_REALLOC_REGION_TYPES,
  "malloc_tiny (empty)",
  "malloc_small (empty)",
  "malloc_medium (empty)"
]);

// Non-IOSurface graphics / compositor / image-backing vmmap region types.
const OTHER_GRAPHICS_REGION_TYPES = new Set([
  "ioaccelerator",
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
  "skylight"
]);

const SHARED_SHARING_MODES = new Set(["SHM", "S/A", "ALI"]);
const PRIVATE_SHARING_MODES = new Set(["PRV", "COW", "ZER", "NUL"]);

const SIZE_UNIT_MULTIPLIERS = Object.freeze({
  "": 1,
  B: 1,
  K: 1024,
  KB: 1024,
  KIB: 1024,
  M: 1024 ** 2,
  MB: 1024 ** 2,
  MIB: 1024 ** 2,
  G: 1024 ** 3,
  GB: 1024 ** 3,
  GIB: 1024 ** 3,
  T: 1024 ** 4,
  TB: 1024 ** 4,
  TIB: 1024 ** 4
});

/**
 * Parse a macOS vmmap / heap / footprint size token into integer bytes.
 * Returns null for missing, unparseable, or non-finite values (never 0).
 */
export function parseMacSizeToBytes(raw) {
  if (typeof raw === "number") {
    return Number.isFinite(raw) && raw >= 0 ? Math.round(raw) : null;
  }
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim().replaceAll(",", "");
  if (!trimmed || trimmed === "-" || trimmed.toLowerCase() === "n/a") return null;
  const match = /^(\d+(?:\.\d+)?)\s*([A-Za-z]*)$/.exec(trimmed);
  if (!match) return null;
  const value = Number(match[1]);
  const unit = match[2].toUpperCase();
  const multiplier = SIZE_UNIT_MULTIPLIERS[unit];
  if (!Number.isFinite(value) || multiplier === undefined) return null;
  return Math.round(value * multiplier);
}

/**
 * Parse `ps -axo pid=,ppid=,comm=,args=` output into structured rows.
 * Note: `args` and `comm` are used strictly in-memory for process attribution
 * and MUST NEVER be written into aggregate artifacts.
 */
export function parsePsTable(psOutput) {
  if (typeof psOutput !== "string") return [];
  const rows = [];
  for (const line of psOutput.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const match = /^(\d+)\s+(\d+)\s+(\S+)(?:\s+(.*))?$/.exec(trimmed);
    if (!match) continue;
    const pid = Number(match[1]);
    const ppid = Number(match[2]);
    const comm = match[3];
    const args = (match[4] ?? "").trim();
    if (!Number.isInteger(pid) || pid <= 0) continue;
    rows.push({
      pid,
      ppid,
      comm,
      basename: basenameOf(comm),
      args
    });
  }
  return rows;
}

function basenameOf(pathLike) {
  const normalized = String(pathLike ?? "").replaceAll("\\", "/");
  const idx = normalized.lastIndexOf("/");
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

/**
 * Parse `launchctl procinfo <pid>` output for responsible/domain PID attribution.
 * Only numeric PIDs and a boolean bundle-identifier match are extracted; raw
 * filesystem paths are discarded immediately.
 */
export function parseLaunchctlProcinfo(output, expectedBundleId = "chat.koushi.desktop") {
  if (typeof output !== "string" || !output.trim()) {
    return {
      responsible_pid: null,
      parent_pid: null,
      domain_pid: null,
      matches_bundle_id: false
    };
  }
  const responsiblePidMatch = /^\s*responsible pid\s*=\s*(\d+)\b/im.exec(output);
  const parentPidMatch = /^\s*parent pid\s*=\s*(\d+)\b/im.exec(output);
  const domainPidMatch = /^\s*domain\s*=\s*pid\/(\d+)\b/im.exec(output);
  const bundleMatch =
    expectedBundleId && output.toLowerCase().includes(expectedBundleId.toLowerCase());
  return {
    responsible_pid: responsiblePidMatch ? Number(responsiblePidMatch[1]) : null,
    parent_pid: parentPidMatch ? Number(parentPidMatch[1]) : null,
    domain_pid: domainPidMatch ? Number(domainPidMatch[1]) : null,
    matches_bundle_id: Boolean(bundleMatch)
  };
}

/**
 * Classify a process basename/command into a closed Koushi macOS process role.
 */
export function classifyProcessRole(row) {
  const base = (row.basename ?? basenameOf(row.comm)).toLowerCase();
  const commLower = String(row.comm ?? "").toLowerCase();
  if (base === "koushi-desktop" || base === "koushi") return "native";
  if (
    base.startsWith("com.apple.webkit.webcontent") ||
    commLower.includes("com.apple.webkit.webcontent")
  ) {
    return "webcontent";
  }
  if (base.startsWith("com.apple.webkit.gpu") || commLower.includes("com.apple.webkit.gpu")) {
    return "gpu";
  }
  if (
    base.startsWith("com.apple.webkit.networking") ||
    commLower.includes("com.apple.webkit.networking")
  ) {
    return "networking";
  }
  return null;
}

/**
 * Attribute desktop host + WebKit XPC helper processes to a single Koushi app PID.
 * Never guesses unattributed WebKit helpers (e.g., Safari's helpers); unattributed
 * helpers are omitted rather than mischarged.
 */
export function attributeAppProcesses({
  nativePid = null,
  psRows = [],
  procinfoByPid = new Map(),
  overrides = {},
  bundleId = "chat.koushi.desktop"
}) {
  const byPid = new Map(psRows.map((row) => [row.pid, row]));
  const warnings = [];

  // 1. Resolve native host PID
  let resolvedNativePid = nativePid;
  let nativeAttribution = nativePid ? "cli_override" : "auto_single_match";
  if (!resolvedNativePid) {
    const nativeCandidates = psRows.filter((row) => classifyProcessRole(row) === "native");
    if (nativeCandidates.length === 1) {
      resolvedNativePid = nativeCandidates[0].pid;
    } else if (nativeCandidates.length === 0) {
      return {
        ok: false,
        reason: "native_process_not_found",
        native_pid: null,
        processes: [],
        warnings: ["No running koushi-desktop / Koushi native process found."]
      };
    } else {
      return {
        ok: false,
        reason: "multiple_native_processes",
        native_pid: null,
        processes: [],
        warnings: [
          `Found ${nativeCandidates.length} running koushi-desktop / Koushi processes; pass --pid explicitly.`
        ]
      };
    }
  } else if (psRows.length > 0 && !byPid.has(resolvedNativePid)) {
    return {
      ok: false,
      reason: "native_pid_not_running",
      native_pid: resolvedNativePid,
      processes: [],
      warnings: [`Requested native PID ${resolvedNativePid} is not present in ps output.`]
    };
  }

  const processes = [
    {
      role: "native",
      pid: resolvedNativePid,
      attribution: nativeAttribution
    }
  ];
  const seenPids = new Set([resolvedNativePid]);

  // 2. Apply explicit CLI helper PID overrides first
  const overrideRoles = [
    ["webcontent", overrides.webcontentPids ?? []],
    ["gpu", overrides.gpuPids ?? []],
    ["networking", overrides.networkingPids ?? []]
  ];
  for (const [role, pids] of overrideRoles) {
    for (const pid of pids) {
      if (!Number.isInteger(pid) || pid <= 0 || seenPids.has(pid)) continue;
      seenPids.add(pid);
      processes.push({ role, pid, attribution: "cli_override" });
    }
  }

  // 3. Build direct-descendant set from nativePid (for PPID-linked helpers)
  const descendantPids = new Set([resolvedNativePid]);
  let expanded = true;
  while (expanded) {
    expanded = false;
    for (const row of psRows) {
      if (!descendantPids.has(row.pid) && descendantPids.has(row.ppid)) {
        descendantPids.add(row.pid);
        expanded = true;
      }
    }
  }

  // 4. Attribute WebKit XPC helper processes strictly by proof
  const bundleLower = bundleId.toLowerCase();
  let skippedUnattributedHelpers = 0;

  for (const row of psRows) {
    if (seenPids.has(row.pid)) continue;
    const role = classifyProcessRole(row);
    if (!role || role === "native") continue;

    const procinfo = procinfoByPid instanceof Map ? procinfoByPid.get(row.pid) : procinfoByPid?.[row.pid];
    let attribution = null;
    if (
      procinfo &&
      (procinfo.responsible_pid === resolvedNativePid ||
        procinfo.domain_pid === resolvedNativePid ||
        procinfo.parent_pid === resolvedNativePid)
    ) {
      attribution = "launchctl_procinfo";
    } else if (descendantPids.has(row.pid)) {
      attribution = "ppid_tree";
    } else if (row.args && row.args.toLowerCase().includes(bundleLower)) {
      attribution = "client_identifier_argv";
    }

    if (attribution) {
      seenPids.add(row.pid);
      processes.push({ role, pid: row.pid, attribution });
    } else {
      skippedUnattributedHelpers += 1;
    }
  }

  if (skippedUnattributedHelpers > 0) {
    warnings.push(
      `Skipped ${skippedUnattributedHelpers} unattributed WebKit helper process(es) belonging to other apps or lacking attribution proof.`
    );
  }

  return {
    ok: true,
    reason: null,
    native_pid: resolvedNativePid,
    processes,
    warnings
  };
}

/**
 * Parse `vmmap --summary <pid>` output across both classic (6-column) and
 * modern macOS 13-15 (multi-column with sparse allocation/frag cells) layouts.
 */
export function parseVmmapSummary(text) {
  if (typeof text !== "string" || !text.trim()) {
    return emptyVmmapSummary("unavailable");
  }

  const footprintMatch = /^Physical footprint:\s+(.+?)\s*$/im.exec(text);
  const peakMatch = /^Physical footprint \(peak\):\s+(.+?)\s*$/im.exec(text);
  const logicalMatch = /^Logical footprint:\s+(.+?)\s*$/im.exec(text);

  const physical_footprint_bytes = footprintMatch
    ? parseMacSizeToBytes(footprintMatch[1])
    : null;
  const physical_footprint_peak_bytes = peakMatch
    ? parseMacSizeToBytes(peakMatch[1])
    : null;
  const logical_footprint_bytes = logicalMatch
    ? parseMacSizeToBytes(logicalMatch[1])
    : null;

  const lines = text.split(/\r?\n/);
  const dividerIndex = findVmmapDividerLine(lines);
  const regions = [];
  let totalRow = null;

  if (dividerIndex >= 1) {
    const columns = parseVmmapHeaderColumns(lines, dividerIndex);
    for (let i = dividerIndex + 1; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line.trim()) {
        if (regions.length > 0 || totalRow) break;
        continue;
      }
      if (/^\s*===+/.test(line)) continue;
      const parsed = parseVmmapRegionRow(line, columns);
      if (!parsed) continue;
      const lowerName = parsed.region_type.toLowerCase();
      if (lowerName === "total") {
        totalRow = parsed;
      } else if (lowerName.startsWith("total, minus reserved")) {
        if (!totalRow) totalRow = parsed;
      } else {
        regions.push(parsed);
      }
    }
  }

  const hasAnyMetric =
    physical_footprint_bytes !== null ||
    physical_footprint_peak_bytes !== null ||
    regions.length > 0 ||
    totalRow !== null;

  if (!hasAnyMetric) {
    return emptyVmmapSummary("failed");
  }

  let emptyLargeReallocDirty = 0;
  let emptyLargeReallocSwapped = 0;
  let emptyLargeReallocSawRegion = false;

  let allEmptyMallocDirty = 0;
  let allEmptyMallocSwapped = 0;

  let iosurfaceDirty = 0;
  let iosurfaceSwapped = 0;
  let otherGraphicsDirty = 0;
  let otherGraphicsSwapped = 0;
  let webkitMallocDirty = 0;
  let webkitMallocSwapped = 0;
  let sumDirty = 0;
  let sumSwapped = 0;
  let sumResident = 0;
  let sumVirtual = 0;

  for (const r of regions) {
    const key = r.region_type.toLowerCase();
    const dirty = r.dirty_bytes ?? 0;
    const swapped = r.swapped_bytes ?? 0;
    sumDirty += dirty;
    sumSwapped += swapped;
    sumResident += r.resident_bytes ?? 0;
    sumVirtual += r.virtual_bytes ?? 0;

    if (EMPTY_LARGE_AND_REALLOC_REGION_TYPES.has(key)) {
      emptyLargeReallocDirty += dirty;
      emptyLargeReallocSwapped += swapped;
      emptyLargeReallocSawRegion = true;
    }
    if (ALL_EMPTY_MALLOC_REGION_TYPES.has(key)) {
      allEmptyMallocDirty += dirty;
      allEmptyMallocSwapped += swapped;
    }
    if (key === "iosurface") {
      iosurfaceDirty += dirty;
      iosurfaceSwapped += swapped;
    } else if (OTHER_GRAPHICS_REGION_TYPES.has(key)) {
      otherGraphicsDirty += dirty;
      otherGraphicsSwapped += swapped;
    } else if (key === "webkit malloc" || key.startsWith("webkit malloc")) {
      webkitMallocDirty += dirty;
      webkitMallocSwapped += swapped;
    }
  }

  const totalDirtyBytes =
    totalRow?.dirty_bytes !== null && totalRow?.dirty_bytes !== undefined
      ? totalRow.dirty_bytes
      : regions.length > 0
        ? sumDirty
        : null;
  const totalSwappedBytes =
    totalRow?.swapped_bytes !== null && totalRow?.swapped_bytes !== undefined
      ? totalRow.swapped_bytes
      : regions.length > 0
        ? sumSwapped
        : null;
  const totalResidentBytes =
    totalRow?.resident_bytes !== null && totalRow?.resident_bytes !== undefined
      ? totalRow.resident_bytes
      : regions.length > 0
        ? sumResident
        : null;
  const totalVirtualBytes =
    totalRow?.virtual_bytes !== null && totalRow?.virtual_bytes !== undefined
      ? totalRow.virtual_bytes
      : regions.length > 0
        ? sumVirtual
        : null;

  const hasRegionTable = regions.length > 0 || totalRow !== null;
  const iosurfaceBytes = hasRegionTable ? iosurfaceDirty + iosurfaceSwapped : null;
  const otherGraphicsBytes = hasRegionTable ? otherGraphicsDirty + otherGraphicsSwapped : null;
  const graphicsTotalBytes =
    iosurfaceBytes !== null && otherGraphicsBytes !== null
      ? iosurfaceBytes + otherGraphicsBytes
      : null;
  const nonGraphicsFootprintBytes =
    physical_footprint_bytes !== null && graphicsTotalBytes !== null
      ? Math.max(0, physical_footprint_bytes - graphicsTotalBytes)
      : null;

  return {
    source: "vmmap_summary",
    status: "available",
    physical_footprint_bytes,
    physical_footprint_peak_bytes,
    logical_footprint_bytes,
    resident_bytes: totalResidentBytes,
    virtual_bytes: totalVirtualBytes,
    dirty_bytes: totalDirtyBytes,
    swapped_bytes: totalSwappedBytes,
    dirty_plus_swapped_bytes:
      totalDirtyBytes !== null && totalSwappedBytes !== null
        ? totalDirtyBytes + totalSwappedBytes
        : null,
    empty_large_realloc_dirty_bytes: hasRegionTable ? emptyLargeReallocDirty : null,
    empty_large_realloc_swapped_bytes: hasRegionTable ? emptyLargeReallocSwapped : null,
    empty_large_realloc_dirty_plus_swapped_bytes: hasRegionTable
      ? emptyLargeReallocDirty + emptyLargeReallocSwapped
      : null,
    empty_large_realloc_region_present: emptyLargeReallocSawRegion,
    all_empty_malloc_dirty_plus_swapped_bytes: hasRegionTable
      ? allEmptyMallocDirty + allEmptyMallocSwapped
      : null,
    iosurface_dirty_bytes: hasRegionTable ? iosurfaceDirty : null,
    iosurface_swapped_bytes: hasRegionTable ? iosurfaceSwapped : null,
    iosurface_bytes: iosurfaceBytes,
    other_graphics_bytes: otherGraphicsBytes,
    graphics_total_bytes: graphicsTotalBytes,
    non_graphics_footprint_bytes: nonGraphicsFootprintBytes,
    webkit_malloc_bytes: hasRegionTable ? webkitMallocDirty + webkitMallocSwapped : null,
    region_type_count: regions.length
  };
}

function emptyVmmapSummary(status) {
  return {
    source: "vmmap_summary",
    status,
    physical_footprint_bytes: null,
    physical_footprint_peak_bytes: null,
    logical_footprint_bytes: null,
    resident_bytes: null,
    virtual_bytes: null,
    dirty_bytes: null,
    swapped_bytes: null,
    dirty_plus_swapped_bytes: null,
    empty_large_realloc_dirty_bytes: null,
    empty_large_realloc_swapped_bytes: null,
    empty_large_realloc_dirty_plus_swapped_bytes: null,
    empty_large_realloc_region_present: false,
    all_empty_malloc_dirty_plus_swapped_bytes: null,
    iosurface_dirty_bytes: null,
    iosurface_swapped_bytes: null,
    iosurface_bytes: null,
    other_graphics_bytes: null,
    graphics_total_bytes: null,
    non_graphics_footprint_bytes: null,
    webkit_malloc_bytes: null,
    region_type_count: 0
  };
}

function findVmmapDividerLine(lines) {
  for (let i = 1; i < lines.length; i += 1) {
    if (/^\s*===+\s+===+/.test(lines[i]) && lines[i - 1].toUpperCase().includes("REGION TYPE")) {
      return i;
    }
  }
  return -1;
}

function parseVmmapHeaderColumns(lines, dividerIndex) {
  const divider = lines[dividerIndex];
  const headerLine1 = lines[dividerIndex - 1] ?? "";
  const headerLine0 =
    dividerIndex >= 2 && /VIRTUAL|RESIDENT|DIRTY|SWAPPED/i.test(lines[dividerIndex - 2])
      ? lines[dividerIndex - 2]
      : "";

  const spans = [];
  for (const match of divider.matchAll(/=+/g)) {
    spans.push({ start: match.index, end: match.index + match[0].length });
  }

  return spans.map((span, idx) => {
    // Allow header labels to extend slightly left into the inter-column gap.
    const leftBound = idx === 0 ? 0 : spans[idx - 1].end;
    const rightBound = idx === spans.length - 1 ? Math.max(span.end, headerLine1.length, headerLine0.length) : span.end;
    const top = headerLine0.slice(leftBound, rightBound).trim();
    const bottom = headerLine1.slice(leftBound, rightBound).trim();
    const label = `${top} ${bottom}`.trim().toUpperCase();
    return {
      index: idx,
      start: span.start,
      end: span.end,
      leftBound,
      rightBound,
      kind: classifyVmmapColumn(label, idx)
    };
  });
}

function classifyVmmapColumn(label, idx) {
  if (idx === 0 || label.includes("REGION TYPE")) return "region_type";
  if (label.includes("FRAG") && label.includes("%")) return "frag_pct";
  if (label.includes("FRAG")) return "frag_size";
  if (label.includes("VIRTUAL")) return "virtual";
  if (label.includes("RESIDENT")) return "resident";
  if (label.includes("DIRTY")) return "dirty";
  if (label.includes("SWAPPED")) return "swapped";
  if (label.includes("ALLOCATION") && label.includes("COUNT")) return "allocation_count";
  if (label.includes("BYTES") && label.includes("ALLOCATED")) return "bytes_allocated";
  if (label.includes("COUNT")) return "count";
  return "other";
}

function parseVmmapRegionRow(line, columns) {
  if (columns.length < 2) return null;
  const dataCols = columns.slice(1);
  // Find all non-whitespace tokens whose end falls inside the numeric column area.
  const firstNumericStart = Math.max(columns[0].end, dataCols[0].leftBound);
  const tokens = [];
  for (const match of line.matchAll(/\S+/g)) {
    tokens.push({
      text: match[0],
      start: match.index,
      end: match.index + match[0].length
    });
  }
  if (tokens.length < 2) return null;

  // Map tokens right-to-left (or by closest right-aligned column edge) once
  // they sit inside the numeric column area.
  const assigned = new Map();
  const labelTokens = [];
  for (const token of tokens) {
    const looksNumeric =
      token.end > firstNumericStart &&
      (/^(\d+(?:\.\d+)?[BKMGT]?%?|-)$/i.test(token.text) || parseMacSizeToBytes(token.text) !== null);
    if (!looksNumeric) {
      labelTokens.push(token);
      continue;
    }
    let bestCol = null;
    let bestDist = Infinity;
    for (const col of dataCols) {
      if (assigned.has(col.index)) continue;
      // Right-aligned values align closely with col.end; keep region-name tokens
      // out of the first numeric column by requiring token.end inside [start-2, end+2].
      const dist = Math.abs(token.end - col.end);
      if (token.end >= col.start - 2 && token.end <= col.end + 2 && dist < bestDist) {
        bestDist = dist;
        bestCol = col;
      }
    }
    if (bestCol) {
      assigned.set(bestCol.index, token.text);
    } else {
      labelTokens.push(token);
    }
  }

  const region_type = labelTokens.map((t) => t.text).join(" ").trim();
  if (!region_type || assigned.size === 0) return null;

  const byKind = {};
  for (const col of dataCols) {
    const val = assigned.get(col.index);
    if (val !== undefined) byKind[col.kind] = val;
  }

  const countRaw = byKind.count;
  const count = countRaw && /^\d+$/.test(countRaw) ? Number(countRaw) : null;

  return {
    region_type,
    count,
    virtual_bytes: byKind.virtual !== undefined ? parseMacSizeToBytes(byKind.virtual) : null,
    resident_bytes: byKind.resident !== undefined ? parseMacSizeToBytes(byKind.resident) : null,
    dirty_bytes: byKind.dirty !== undefined ? parseMacSizeToBytes(byKind.dirty) : null,
    swapped_bytes: byKind.swapped !== undefined ? parseMacSizeToBytes(byKind.swapped) : null
  };
}

/**
 * Parse full `vmmap <pid>` region lines for IOSurface entries to separate
 * shared (`SM=SHM`/`S/A`/`ALI`) from private (`SM=PRV`/`COW`) IOSurface bytes.
 * Raw addresses and region details are discarded.
 */
export function parseVmmapIoSurfaceSharing(text) {
  if (typeof text !== "string" || !text.trim()) {
    return {
      status: "unavailable",
      shared_bytes: null,
      private_bytes: null,
      unknown_sharing_bytes: null,
      shared_region_count: 0,
      private_region_count: 0
    };
  }
  const regionRe =
    /^\s*IOSurface\s+[0-9a-f]+-[0-9a-f]+\s+\[\s*(\S+)\s+(\S+)\s+(\S+)\s+(\S+)\s*\]\s+\S+\s+SM=([A-Z/]+)/gim;
  let sharedBytes = 0;
  let privateBytes = 0;
  let unknownBytes = 0;
  let sharedCount = 0;
  let privateCount = 0;
  let matchedAny = false;

  for (const match of text.matchAll(regionRe)) {
    matchedAny = true;
    const dirty = parseMacSizeToBytes(match[3]) ?? 0;
    const swapped = parseMacSizeToBytes(match[4]) ?? 0;
    const bytes = dirty + swapped;
    const mode = match[5].toUpperCase();
    if (SHARED_SHARING_MODES.has(mode)) {
      sharedBytes += bytes;
      sharedCount += 1;
    } else if (PRIVATE_SHARING_MODES.has(mode)) {
      privateBytes += bytes;
      privateCount += 1;
    } else {
      unknownBytes += bytes;
    }
  }

  if (!matchedAny) {
    // Distinguish valid vmmap output with 0 IOSurface regions from non-vmmap output.
    const looksLikeVmmap =
      /====\s*Non-writable regions|====\s*Writable regions|REGION TYPE/i.test(text);
    if (!looksLikeVmmap) {
      return {
        status: "failed",
        shared_bytes: null,
        private_bytes: null,
        unknown_sharing_bytes: null,
        shared_region_count: 0,
        private_region_count: 0
      };
    }
  }

  return {
    status: "available",
    shared_bytes: sharedBytes,
    private_bytes: privateBytes,
    unknown_sharing_bytes: unknownBytes,
    shared_region_count: sharedCount,
    private_region_count: privateCount
  };
}

/**
 * Parse `heap -s <pid>` summary output to extract native live heap bytes.
 * Never fabricates 0 when heap inspection fails (e.g., hardened runtime).
 */
export function parseHeapSummary(text) {
  if (typeof text !== "string" || !text.trim()) {
    return {
      source: "heap_s",
      status: "unavailable",
      live_heap_bytes: null,
      live_allocation_count: null
    };
  }

  // Exact byte total row: `TOTAL   412345  175112192   424.7  100.0%`
  const totalLineMatch = /^\s*TOTAL\s+(\d+)\s+(\S+)/m.exec(text);
  if (totalLineMatch) {
    const count = Number(totalLineMatch[1]);
    const bytes = parseMacSizeToBytes(totalLineMatch[2]);
    if (bytes !== null) {
      return {
        source: "heap_s",
        status: "available",
        live_heap_bytes: bytes,
        live_allocation_count: Number.isFinite(count) ? count : null
      };
    }
  }

  // Header line fallback: `Process 12345: 412345 nodes malloced for 171008 KB`
  const headerMatch = /Process\s+\d+:\s+(\d+)\s+nodes\s+malloced\s+for\s+([0-9.,]+\s*[A-Za-z]+)/i.exec(
    text
  );
  if (headerMatch) {
    const count = Number(headerMatch[1]);
    const bytes = parseMacSizeToBytes(headerMatch[2]);
    if (bytes !== null) {
      return {
        source: "heap_s",
        status: "available",
        live_heap_bytes: bytes,
        live_allocation_count: Number.isFinite(count) ? count : null
      };
    }
  }

  return {
    source: "heap_s",
    status: "failed",
    live_heap_bytes: null,
    live_allocation_count: null
  };
}

/**
 * Parse Apple `footprint -j` JSON output.
 * Extracts kernel-deduplicated multi-PID total footprint and per-PID metrics.
 */
export function parseFootprintJson(jsonText, targetPids = null) {
  if (typeof jsonText !== "string" || !jsonText.trim()) {
    return {
      source: "footprint_json",
      status: "unavailable",
      aggregate_footprint_bytes: null,
      processes_by_pid: new Map()
    };
  }

  let parsed;
  try {
    parsed = JSON.parse(jsonText);
  } catch {
    return {
      source: "footprint_json",
      status: "failed",
      aggregate_footprint_bytes: null,
      processes_by_pid: new Map()
    };
  }

  const targetSet = Array.isArray(targetPids) && targetPids.length > 0 ? new Set(targetPids) : null;
  const processesList = Array.isArray(parsed?.processes) ? parsed.processes : [];
  const processesByPid = new Map();

  for (const proc of processesList) {
    const pid = Number(proc?.pid);
    if (!Number.isInteger(pid) || pid <= 0) continue;
    if (targetSet && !targetSet.has(pid)) continue;
    const footprint = parseMacSizeToBytes(proc.footprint ?? proc.phys_footprint);
    const peak = parseMacSizeToBytes(proc.footprint_peak ?? proc.phys_footprint_peak ?? proc.peak);
    const categories = extractFootprintCategories(proc.categories);
    processesByPid.set(pid, {
      pid,
      footprint_bytes: footprint,
      footprint_peak_bytes: peak,
      iosurface_bytes: categories.iosurface_bytes,
      other_graphics_bytes: categories.other_graphics_bytes,
      graphics_total_bytes:
        categories.iosurface_bytes !== null && categories.other_graphics_bytes !== null
          ? categories.iosurface_bytes + categories.other_graphics_bytes
          : null,
      dirty_bytes: categories.dirty_bytes,
      swapped_bytes: categories.swapped_bytes
    });
  }

  const topFootprint = parseMacSizeToBytes(
    parsed?.footprint ?? parsed?.total_footprint ?? parsed?.summary?.footprint
  );
  const status = processesByPid.size > 0 || topFootprint !== null ? "available" : "failed";

  return {
    source: "footprint_json",
    status,
    aggregate_footprint_bytes: topFootprint,
    processes_by_pid: processesByPid
  };
}

function extractFootprintCategories(categories) {
  if (!categories || typeof categories !== "object") {
    return {
      iosurface_bytes: null,
      other_graphics_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null
    };
  }
  let iosurface = 0;
  let otherGraphics = 0;
  let totalDirty = 0;
  let totalSwapped = 0;
  let sawAny = false;

  const entries = Array.isArray(categories)
    ? categories.map((c) => [c?.name ?? "", c])
    : Object.entries(categories);

  for (const [name, entry] of entries) {
    if (!entry || typeof entry !== "object") continue;
    sawAny = true;
    const dirty = parseMacSizeToBytes(entry.dirty) ?? 0;
    const swapped = parseMacSizeToBytes(entry.swapped ?? entry.compressed) ?? 0;
    const footprintContribution =
      parseMacSizeToBytes(entry.footprint) ?? dirty + swapped;
    totalDirty += dirty;
    totalSwapped += swapped;
    const key = String(name).toLowerCase();
    if (key === "iosurface") {
      iosurface += footprintContribution;
    } else if (OTHER_GRAPHICS_REGION_TYPES.has(key) || key === "iokit") {
      otherGraphics += footprintContribution;
    }
  }

  if (!sawAny) {
    return {
      iosurface_bytes: null,
      other_graphics_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null
    };
  }
  return {
    iosurface_bytes: iosurface,
    other_graphics_bytes: otherGraphics,
    dirty_bytes: totalDirty,
    swapped_bytes: totalSwapped
  };
}

/**
 * Aggregate per-process metrics for one sampling tick, enforcing single-charge
 * IOSurface accounting so shared mappings between WebContent and GPU are never
 * counted twice in `overall`.
 */
export function aggregateSampleProcesses(processSamples, footprintAggregate = null) {
  const byRole = {
    native: [],
    webcontent: [],
    gpu: [],
    networking: []
  };

  for (const proc of processSamples) {
    if (byRole[proc.role]) byRole[proc.role].push(proc);
  }

  const native = summarizeRoleBucket(byRole.native, { includeHeap: true });
  const webcontent = summarizeRoleBucket(byRole.webcontent, { includeGraphicsSplit: true });
  const gpu = summarizeRoleBucket(byRole.gpu, { includeGraphicsSplit: true });
  const networking = summarizeRoleBucket(byRole.networking, {});

  const gpuAndNetworkingProcs = [...byRole.gpu, ...byRole.networking];
  const gpuAndNetworking = summarizeGpuAndNetworking(gpu, networking, gpuAndNetworkingProcs);

  // IOSurface single-charge overall derivation
  const measuredProcs = processSamples.filter((p) => p.footprint_bytes !== null);
  const rawSumFootprint =
    measuredProcs.length > 0
      ? measuredProcs.reduce((acc, p) => acc + p.footprint_bytes, 0)
      : null;

  let overallFootprintBytes = null;
  let iosurfaceChargedOnceBytes = null;
  let iosurfaceOverlapDeductedBytes = null;
  let iosurfaceDedupMethod = "unavailable";

  const footprintCoversAllMeasured =
    !(footprintAggregate?.processes_by_pid instanceof Map) ||
    measuredProcs.every((p) => footprintAggregate.processes_by_pid.has(p.pid));

  const hasFootprintMultiPid =
    footprintAggregate &&
    footprintAggregate.status === "available" &&
    footprintAggregate.aggregate_footprint_bytes !== null &&
    footprintCoversAllMeasured &&
    measuredProcs.length > 0;

  if (hasFootprintMultiPid) {
    overallFootprintBytes = footprintAggregate.aggregate_footprint_bytes;
    iosurfaceDedupMethod = "footprint_vm_object_dedup";
    const iosurfacePerProc = measuredProcs
      .map((p) => p.iosurface_bytes)
      .filter((v) => v !== null);
    if (iosurfacePerProc.length > 0) {
      iosurfaceChargedOnceBytes = Math.max(...iosurfacePerProc);
    }
    iosurfaceOverlapDeductedBytes =
      rawSumFootprint !== null ? Math.max(0, rawSumFootprint - overallFootprintBytes) : null;
  } else if (measuredProcs.length > 0) {
    const allHaveSharingMode = measuredProcs.every(
      (p) => p.iosurface_sharing && p.iosurface_sharing.status === "available"
    );
    const allHaveIosurface = measuredProcs.every((p) => p.iosurface_bytes !== null);

    if (allHaveSharingMode) {
      const sharedList = measuredProcs.map((p) => p.iosurface_sharing.shared_bytes ?? 0);
      const privateList = measuredProcs.map((p) => p.iosurface_sharing.private_bytes ?? 0);
      const unknownList = measuredProcs.map((p) => p.iosurface_sharing.unknown_sharing_bytes ?? 0);
      const sumShared = sharedList.reduce((a, b) => a + b, 0);
      const maxShared = sharedList.length > 0 ? Math.max(...sharedList) : 0;
      const sumPrivate = privateList.reduce((a, b) => a + b, 0);
      const sumUnknown = unknownList.reduce((a, b) => a + b, 0);
      iosurfaceOverlapDeductedBytes = Math.max(0, sumShared - maxShared);
      iosurfaceChargedOnceBytes = maxShared + sumPrivate + sumUnknown;
      overallFootprintBytes = Math.max(0, rawSumFootprint - iosurfaceOverlapDeductedBytes);
      iosurfaceDedupMethod = "vmmap_shm_single_charge";
    } else if (allHaveIosurface) {
      const iosurfaceList = measuredProcs.map((p) => p.iosurface_bytes);
      const sumIosurface = iosurfaceList.reduce((a, b) => a + b, 0);
      const maxIosurface = iosurfaceList.length > 0 ? Math.max(...iosurfaceList) : 0;
      iosurfaceOverlapDeductedBytes = Math.max(0, sumIosurface - maxIosurface);
      iosurfaceChargedOnceBytes = maxIosurface;
      overallFootprintBytes = Math.max(0, rawSumFootprint - iosurfaceOverlapDeductedBytes);
      iosurfaceDedupMethod = "vmmap_summary_single_charge_bound";
    } else {
      overallFootprintBytes = rawSumFootprint;
      iosurfaceDedupMethod = "no_iosurface_breakdown_raw_sum";
    }
  }

  return {
    native,
    webcontent,
    gpu,
    networking,
    gpu_and_networking: gpuAndNetworking,
    overall: {
      process_count: processSamples.length,
      footprint_bytes: overallFootprintBytes,
      raw_sum_footprint_bytes: rawSumFootprint,
      iosurface_charged_once_bytes: iosurfaceChargedOnceBytes,
      iosurface_overlap_deducted_bytes: iosurfaceOverlapDeductedBytes,
      iosurface_dedup_method: iosurfaceDedupMethod
    }
  };
}

function sumOptional(values) {
  const present = values.filter((v) => typeof v === "number" && Number.isFinite(v));
  if (present.length === 0) return null;
  return present.reduce((a, b) => a + b, 0);
}

function summarizeRoleBucket(procs, { includeHeap = false, includeGraphicsSplit = false }) {
  if (procs.length === 0) {
    const empty = {
      status: "unavailable",
      process_count: 0,
      pids: [],
      attributions: [],
      footprint_bytes: null,
      footprint_peak_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null,
      dirty_plus_swapped_bytes: null
    };
    if (includeHeap) {
      empty.live_heap_bytes = null;
      empty.live_allocation_count = null;
      empty.empty_large_realloc_dirty_bytes = null;
      empty.empty_large_realloc_swapped_bytes = null;
      empty.empty_large_realloc_dirty_plus_swapped_bytes = null;
      empty.all_empty_malloc_dirty_plus_swapped_bytes = null;
    }
    if (includeGraphicsSplit) {
      empty.iosurface_bytes = null;
      empty.other_graphics_bytes = null;
      empty.graphics_total_bytes = null;
      empty.non_graphics_footprint_bytes = null;
      empty.webkit_malloc_bytes = null;
    }
    return empty;
  }

  const footprint = sumOptional(procs.map((p) => p.footprint_bytes));
  const peak = sumOptional(procs.map((p) => p.footprint_peak_bytes));
  const dirty = sumOptional(procs.map((p) => p.dirty_bytes));
  const swapped = sumOptional(procs.map((p) => p.swapped_bytes));
  const dirtyPlusSwapped =
    dirty !== null && swapped !== null
      ? dirty + swapped
      : sumOptional(procs.map((p) => p.dirty_plus_swapped_bytes));

  const out = {
    status: footprint !== null ? "available" : "failed",
    process_count: procs.length,
    pids: procs.map((p) => p.pid).sort((a, b) => a - b),
    attributions: [...new Set(procs.map((p) => p.attribution))].sort(),
    footprint_bytes: footprint,
    footprint_peak_bytes: peak,
    dirty_bytes: dirty,
    swapped_bytes: swapped,
    dirty_plus_swapped_bytes: dirtyPlusSwapped
  };

  if (includeHeap) {
    out.live_heap_bytes = sumOptional(procs.map((p) => p.live_heap_bytes));
    out.live_allocation_count = sumOptional(procs.map((p) => p.live_allocation_count));
    out.empty_large_realloc_dirty_bytes = sumOptional(
      procs.map((p) => p.empty_large_realloc_dirty_bytes)
    );
    out.empty_large_realloc_swapped_bytes = sumOptional(
      procs.map((p) => p.empty_large_realloc_swapped_bytes)
    );
    out.empty_large_realloc_dirty_plus_swapped_bytes = sumOptional(
      procs.map((p) => p.empty_large_realloc_dirty_plus_swapped_bytes)
    );
    out.all_empty_malloc_dirty_plus_swapped_bytes = sumOptional(
      procs.map((p) => p.all_empty_malloc_dirty_plus_swapped_bytes)
    );
  }

  if (includeGraphicsSplit) {
    const iosurface = sumOptional(procs.map((p) => p.iosurface_bytes));
    const otherGraphics = sumOptional(procs.map((p) => p.other_graphics_bytes));
    const graphicsTotal =
      iosurface !== null && otherGraphics !== null ? iosurface + otherGraphics : null;
    out.iosurface_bytes = iosurface;
    out.other_graphics_bytes = otherGraphics;
    out.graphics_total_bytes = graphicsTotal;
    out.non_graphics_footprint_bytes =
      footprint !== null && graphicsTotal !== null
        ? Math.max(0, footprint - graphicsTotal)
        : null;
    out.webkit_malloc_bytes = sumOptional(procs.map((p) => p.webkit_malloc_bytes));
  }

  return out;
}

function summarizeGpuAndNetworking(gpu, networking, procs) {
  if (procs.length === 0) {
    return {
      status: "unavailable",
      process_count: 0,
      footprint_bytes: null,
      non_iosurface_footprint_bytes: null,
      iosurface_bytes: null
    };
  }
  const footprint = sumOptional([gpu.footprint_bytes, networking.footprint_bytes]);
  const iosurface = gpu.iosurface_bytes;
  const nonIosurface =
    footprint !== null && iosurface !== null
      ? Math.max(0, footprint - iosurface)
      : footprint;
  return {
    status: footprint !== null ? "available" : "failed",
    process_count: procs.length,
    footprint_bytes: footprint,
    non_iosurface_footprint_bytes: nonIosurface,
    iosurface_bytes: iosurface
  };
}

/**
 * Compute OLS linear regression slope (MiB/hour), R^2, endpoint delta (MiB/hour),
 * and distribution stats over idle-window samples for a metric accessor.
 */
export function summarizeMetricSeries(samples, accessor, peakAccessor = null) {
  const allPoints = [];
  const idlePoints = [];
  let osPeakBytes = null;

  for (const sample of samples) {
    const value = accessor(sample);
    if (typeof value === "number" && Number.isFinite(value)) {
      allPoints.push({ t: sample.elapsed_s, y: value });
      if (sample.phase === "idle") {
        idlePoints.push({ t: sample.elapsed_s, y: value });
      }
    }
    if (peakAccessor) {
      const pVal = peakAccessor(sample);
      if (typeof pVal === "number" && Number.isFinite(pVal)) {
        osPeakBytes = osPeakBytes === null ? pVal : Math.max(osPeakBytes, pVal);
      }
    }
  }

  if (allPoints.length === 0) {
    return {
      status: "unavailable",
      sample_count_total: 0,
      sample_count_idle: 0,
      idle_start_bytes: null,
      idle_end_bytes: null,
      idle_min_bytes: null,
      idle_median_bytes: null,
      idle_p95_bytes: null,
      idle_max_bytes: null,
      run_observed_peak_bytes: null,
      os_reported_peak_bytes: osPeakBytes,
      growth_ols_mib_per_hour: null,
      growth_ols_r_squared: null,
      growth_endpoint_mib_per_hour: null
    };
  }

  const runObservedPeak = Math.max(...allPoints.map((p) => p.y));
  if (idlePoints.length === 0) {
    return {
      status: "warmup_or_single_shot_only",
      sample_count_total: allPoints.length,
      sample_count_idle: 0,
      idle_start_bytes: null,
      idle_end_bytes: null,
      idle_min_bytes: null,
      idle_median_bytes: null,
      idle_p95_bytes: null,
      idle_max_bytes: null,
      run_observed_peak_bytes: runObservedPeak,
      os_reported_peak_bytes: osPeakBytes,
      growth_ols_mib_per_hour: null,
      growth_ols_r_squared: null,
      growth_endpoint_mib_per_hour: null
    };
  }

  const sortedIdle = [...idlePoints.map((p) => p.y)].sort((a, b) => a - b);
  const ols = computeOlsGrowth(idlePoints);
  const first = idlePoints[0];
  const last = idlePoints[idlePoints.length - 1];
  const dtHours = (last.t - first.t) / SECONDS_PER_HOUR;
  const endpointDelta =
    idlePoints.length >= 2 && dtHours > 0
      ? roundTo((last.y - first.y) / MIB / dtHours, 3)
      : null;

  return {
    status: "available",
    sample_count_total: allPoints.length,
    sample_count_idle: idlePoints.length,
    idle_start_bytes: first.y,
    idle_end_bytes: last.y,
    idle_min_bytes: sortedIdle[0],
    idle_median_bytes: percentileSorted(sortedIdle, 0.5),
    idle_p95_bytes: percentileSorted(sortedIdle, 0.95),
    idle_max_bytes: sortedIdle[sortedIdle.length - 1],
    run_observed_peak_bytes: runObservedPeak,
    os_reported_peak_bytes: osPeakBytes,
    growth_ols_mib_per_hour: ols.slope_mib_per_hour,
    growth_ols_r_squared: ols.r_squared,
    growth_endpoint_mib_per_hour: endpointDelta
  };
}

function computeOlsGrowth(points) {
  if (points.length < 2) {
    return { slope_mib_per_hour: null, r_squared: null };
  }
  const n = points.length;
  const meanT = points.reduce((a, p) => a + p.t, 0) / n;
  const meanY = points.reduce((a, p) => a + p.y, 0) / n;

  let sxx = 0;
  let sxy = 0;
  let syy = 0;
  for (const p of points) {
    const dt = p.t - meanT;
    const dy = p.y - meanY;
    sxx += dt * dt;
    sxy += dt * dy;
    syy += dy * dy;
  }

  if (sxx <= 0) {
    return { slope_mib_per_hour: null, r_squared: null };
  }

  const slopeBytesPerSec = sxy / sxx;
  const slopeMibPerHour = roundTo((slopeBytesPerSec * SECONDS_PER_HOUR) / MIB, 3);

  let rSquared = null;
  if (syy > 0) {
    const rawR2 = (sxy * sxy) / (sxx * syy);
    rSquared = roundTo(Math.min(1, Math.max(0, rawR2)), 4);
  }

  return {
    slope_mib_per_hour: slopeMibPerHour,
    r_squared: rSquared
  };
}

function percentileSorted(sorted, q) {
  if (sorted.length === 0) return null;
  if (sorted.length === 1) return sorted[0];
  const idx = (sorted.length - 1) * q;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return sorted[lo];
  return Math.round(sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo));
}

function roundTo(num, decimals) {
  const factor = 10 ** decimals;
  return Math.round(num * factor) / factor;
}

/**
 * Compute full run summary across all sampled ticks, including PID turnover
 * tracking and informational comparisons (never pass/fail thresholds).
 */
export function computeRunSummary(samples, protocol = DEFAULT_PROTOCOL) {
  const warmupSamples = samples.filter((s) => s.phase === "warmup");
  const idleSamples = samples.filter((s) => s.phase === "idle");

  const idleDurationSeconds =
    idleSamples.length >= 2
      ? Math.max(0, idleSamples[idleSamples.length - 1].elapsed_s - idleSamples[0].elapsed_s)
      : 0;

  const pidChanges = countPidTurnover(samples);
  const dedupMethods = [
    ...new Set(
      samples
        .map((s) => s.aggregate?.overall?.iosurface_dedup_method)
        .filter((m) => m && m !== "unavailable")
    )
  ];

  return {
    protocol: {
      warmup_seconds: protocol.warmup_seconds,
      idle_seconds: protocol.idle_seconds,
      interval_seconds: protocol.interval_seconds
    },
    counts: {
      total_samples: samples.length,
      warmup_samples: warmupSamples.length,
      idle_samples: idleSamples.length,
      observed_idle_duration_seconds: idleDurationSeconds
    },
    iosurface_dedup_methods_observed: dedupMethods,
    pid_changes_by_role: pidChanges,
    metrics: {
      native_footprint: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.native?.footprint_bytes ?? null,
        (s) => s.aggregate?.native?.footprint_peak_bytes ?? null
      ),
      native_live_heap: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.native?.live_heap_bytes ?? null
      ),
      native_dirty_plus_swapped: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.native?.dirty_plus_swapped_bytes ?? null
      ),
      native_empty_large_realloc_dirty_plus_swapped: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.native?.empty_large_realloc_dirty_plus_swapped_bytes ?? null
      ),
      webcontent_footprint: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.webcontent?.footprint_bytes ?? null,
        (s) => s.aggregate?.webcontent?.footprint_peak_bytes ?? null
      ),
      webcontent_graphics: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.webcontent?.graphics_total_bytes ?? null
      ),
      webcontent_iosurface: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.webcontent?.iosurface_bytes ?? null
      ),
      webcontent_non_graphics: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.webcontent?.non_graphics_footprint_bytes ?? null
      ),
      gpu_and_networking_footprint: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.gpu_and_networking?.footprint_bytes ?? null
      ),
      gpu_and_networking_non_iosurface: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.gpu_and_networking?.non_iosurface_footprint_bytes ?? null
      ),
      overall_footprint_iosurface_once: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.overall?.footprint_bytes ?? null
      ),
      overall_raw_sum_footprint: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.overall?.raw_sum_footprint_bytes ?? null
      ),
      overall_iosurface_overlap_deducted: summarizeMetricSeries(
        samples,
        (s) => s.aggregate?.overall?.iosurface_overlap_deducted_bytes ?? null
      )
    },
    provisional_reference_targets_informational_only: PROVISIONAL_REFERENCE_TARGETS
  };
}

function countPidTurnover(samples) {
  const roles = ["native", "webcontent", "gpu", "networking"];
  const changes = { native: 0, webcontent: 0, gpu: 0, networking: 0 };
  const lastSig = { native: null, webcontent: null, gpu: null, networking: null };

  for (const sample of samples) {
    for (const role of roles) {
      const pids = sample.aggregate?.[role]?.pids ?? [];
      if (pids.length === 0) continue;
      const sig = pids.join(",");
      if (lastSig[role] !== null && lastSig[role] !== sig) {
        changes[role] += 1;
      }
      lastSig[role] = sig;
    }
  }
  return changes;
}

// Patterns that must NEVER appear in aggregate private-data-free artifacts.
const FORBIDDEN_PRIVACY_PATTERNS = [
  { name: "home_directory_path", re: /(?:\/Users\/|\/home\/|[A-Za-z]:\\Users\\)[^\s"']+/ },
  { name: "matrix_user_id", re: /@[A-Za-z0-9._=\-/+]+:[A-Za-z0-9.-]+/ },
  { name: "matrix_room_id", re: /![A-Za-z0-9._=\-/+]+:[A-Za-z0-9.-]+/ },
  { name: "matrix_event_id", re: /\$[A-Za-z0-9_-]{16,}/ },
  { name: "access_token_like", re: /\b(?:syt|syr|mda|Bearer)\s*[A-Za-z0-9._-]{16,}/i },
  { name: "external_homeserver_url", re: /https?:\/\/(?!(?:127\.0\.0\.1|localhost|\[::1\]|example\.invalid)\b)/i }
];

/**
 * Walk a JSON-serializable object or string and throw if any string contains
 * home paths, Matrix IDs, bearer/access tokens, or external server URLs.
 */
export function assertPrivateDataFree(payload, pathPrefix = "$") {
  if (payload === null || payload === undefined) return;
  if (typeof payload === "string") {
    for (const rule of FORBIDDEN_PRIVACY_PATTERNS) {
      if (rule.re.test(payload)) {
        throw new Error(
          `Private-data guard rejected artifact at ${pathPrefix}: matched ${rule.name}`
        );
      }
    }
    return;
  }
  if (Array.isArray(payload)) {
    for (let i = 0; i < payload.length; i += 1) {
      assertPrivateDataFree(payload[i], `${pathPrefix}[${i}]`);
    }
    return;
  }
  if (typeof payload === "object") {
    for (const [key, value] of Object.entries(payload)) {
      assertPrivateDataFree(key, `${pathPrefix}.<key:${key}>`);
      assertPrivateDataFree(value, `${pathPrefix}.${key}`);
    }
  }
}

export function formatBytesMiB(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return "unavailable";
  return `${(bytes / MIB).toFixed(1)} MiB`;
}

export function formatSlope(slope) {
  if (typeof slope !== "number" || !Number.isFinite(slope)) return "unavailable";
  const sign = slope > 0 ? "+" : "";
  return `${sign}${slope.toFixed(2)} MiB/h`;
}

/**
 * Render an aggregate baseline record JSON into the prescribed Markdown format.
 * Never fabricates numbers; missing fields render explicitly as `unavailable`.
 */
export function formatBaselineMarkdown(record) {
  assertPrivateDataFree(record);
  const meta = record.metadata ?? {};
  const summary = record.summary ?? {};
  const metrics = summary.metrics ?? {};

  const rows = [
    ["Native host footprint", metrics.native_footprint, "300 MiB (provisional)"],
    ["Native live heap (`heap -s`)", metrics.native_live_heap, "—"],
    ["Native dirty + compressed (all)", metrics.native_dirty_plus_swapped, "—"],
    [
      "Native empty large + realloc (dirty + compressed)",
      metrics.native_empty_large_realloc_dirty_plus_swapped,
      "—"
    ],
    ["WebContent total footprint", metrics.webcontent_footprint, "400 MiB (provisional)"],
    ["WebContent graphics (IOSurface + other)", metrics.webcontent_graphics, "—"],
    ["WebContent IOSurface", metrics.webcontent_iosurface, "—"],
    ["WebContent non-graphics (derived: total − graphics)", metrics.webcontent_non_graphics, "—"],
    ["GPU + Networking (raw combined)", metrics.gpu_and_networking_footprint, "100 MiB (provisional)"],
    ["GPU + Networking (excl. IOSurface)", metrics.gpu_and_networking_non_iosurface, "—"],
    ["Overall (IOSurface charged once)", metrics.overall_footprint_iosurface_once, "800 MiB (provisional)"],
    ["Overall raw sum (may double-count IOSurface)", metrics.overall_raw_sum_footprint, "—"],
    ["IOSurface overlap deducted", metrics.overall_iosurface_overlap_deducted, "—"]
  ];

  const lines = [
    "# macOS Desktop Memory Baseline Record",
    "",
    `- **Schema version:** ${record.schema_version ?? SAMPLER_SCHEMA_VERSION}`,
    `- **Status:** ${meta.status ?? "unknown"}`,
    `- **Revision:** \`${meta.git_sha ?? "unknown"}\` (version \`${meta.app_version ?? "unknown"}\`)`,
    `- **Platform:** \`${meta.os ?? "unknown"}\` / \`${meta.arch ?? "unknown"}\` (macOS \`${meta.os_version ?? "unavailable"}\`)`,
    `- **Fixture / server:** \`${meta.fixture ?? "unknown"}\` / \`${meta.server ?? "unknown"}\``,
    `- **WebKit 15-minute memory cache clear (#2479):** \`${meta.webkit_memory_cache_clear_15m ?? "unknown"}\``,
    `- **Window size / display scale:** \`${meta.window_size ?? "unknown"}\` / \`${meta.display_scale ?? "unavailable"}\``,
    `- **Protocol:** warm-up ${summary.protocol?.warmup_seconds ?? "unavailable"} s, idle ${summary.protocol?.idle_seconds ?? "unavailable"} s, interval ${summary.protocol?.interval_seconds ?? "unavailable"} s`,
    `- **Observed samples:** total ${summary.counts?.total_samples ?? 0} (warm-up ${summary.counts?.warmup_samples ?? 0}, idle ${summary.counts?.idle_samples ?? 0}), observed idle window ${summary.counts?.observed_idle_duration_seconds ?? 0} s`,
    `- **IOSurface deduplication method(s):** ${(summary.iosurface_dedup_methods_observed ?? []).join(", ") || "unavailable"}`,
    `- **WebKit helper PID changes:** native=${summary.pid_changes_by_role?.native ?? 0}, webcontent=${summary.pid_changes_by_role?.webcontent ?? 0}, gpu=${summary.pid_changes_by_role?.gpu ?? 0}, networking=${summary.pid_changes_by_role?.networking ?? 0}`,
    "",
    "## Per-process idle baseline",
    "",
    "Provisional targets from #2503 are shown for informational comparison only; no pass/fail threshold is enforced here.",
    "",
    "| Metric | Idle start | Idle median | Idle p95 | Idle max | Run peak (OS peak) | Idle growth (OLS, R²) | Endpoint delta | Provisional ref |",
    "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"
  ];

  for (const [label, series, ref] of rows) {
    const s = series ?? {};
    const peakCell =
      s.os_reported_peak_bytes !== null && s.os_reported_peak_bytes !== undefined
        ? `${formatBytesMiB(s.run_observed_peak_bytes)} (${formatBytesMiB(s.os_reported_peak_bytes)})`
        : formatBytesMiB(s.run_observed_peak_bytes);
    const olsCell =
      s.growth_ols_mib_per_hour !== null && s.growth_ols_mib_per_hour !== undefined
        ? `${formatSlope(s.growth_ols_mib_per_hour)}${s.growth_ols_r_squared !== null ? ` (R²=${s.growth_ols_r_squared.toFixed(2)})` : ""}`
        : "unavailable";
    lines.push(
      `| ${label} | ${formatBytesMiB(s.idle_start_bytes)} | ${formatBytesMiB(s.idle_median_bytes)} | ${formatBytesMiB(s.idle_p95_bytes)} | ${formatBytesMiB(s.idle_max_bytes)} | ${peakCell} | ${olsCell} | ${formatSlope(s.growth_endpoint_mib_per_hour)} | ${ref} |`
    );
  }

  lines.push("");
  return lines.join("\n");
}
