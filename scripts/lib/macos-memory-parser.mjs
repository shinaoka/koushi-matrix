// Pure parsing, process attribution, IOSurface single-charge accounting,
// idle-window growth-per-hour derivation, and private-data-free formatting
// for the macOS desktop memory baseline harness (Refs #2503).
//
// Zero external dependencies; runs identically on macOS, Linux, and Windows so
// all parsing, math, and privacy guards are unit-tested cross-platform.

export const SAMPLER_SCHEMA_VERSION = 1;
export const GENERATED_MD_MARKER = "<!-- generated-by: scripts/desktop-macos-memory-sampler.mjs -->";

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
  "skylight",
  // macOS 26: graphics memory (IOSurface backing stores) owned by this task but
  // not mapped into it. WebKit's WebContent charges its layer backing stores
  // here while the GPU process maps them; without this entry the WebContent
  // graphics charge was reported as non-graphics (#2504).
  "owned unmapped (graphics)"
]);

// `footprint` category names for the same owned-but-unmapped graphics charge.
const FOOTPRINT_OWNED_UNMAPPED_GRAPHICS_CATEGORIES = new Set([
  "owned physical footprint (unmapped) (graphics)"
]);

const SHARED_SHARING_MODES = new Set(["SHM", "S/A", "ALI"]);
const PRIVATE_SHARING_MODES = new Set(["PRV", "COW", "ZER", "NUL"]);

const SIZE_UNIT_MULTIPLIERS = Object.freeze({
  "": 1,
  B: 1,
  BYTE: 1,
  BYTES: 1,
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
 * Parse `ps -axwwo pid=,ppid=,comm=` (comm last so macOS does not truncate it to
 * 16 characters or terminal width, preserving spaces in executable paths).
 */
export function parsePsCommTable(commOutput) {
  if (typeof commOutput !== "string") return [];
  const rows = [];
  for (const line of commOutput.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const match = /^(\d+)\s+(\d+)\s+(.+)$/.exec(trimmed);
    if (!match) continue;
    const pid = Number(match[1]);
    const ppid = Number(match[2]);
    const comm = match[3].trim();
    if (!Number.isInteger(pid) || pid <= 0 || !comm) continue;
    rows.push({
      pid,
      ppid,
      comm,
      basename: basenameOf(comm),
      args: ""
    });
  }
  return rows;
}

/**
 * Parse `ps -axwwo pid=,args=` into a PID -> args map (empty args allowed).
 */
export function parsePsArgsTable(argsOutput) {
  const argsByPid = new Map();
  if (typeof argsOutput !== "string") return argsByPid;
  for (const line of argsOutput.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const match = /^(\d+)(?:\s+(.*))?$/.exec(trimmed);
    if (!match) continue;
    const pid = Number(match[1]);
    if (!Number.isInteger(pid) || pid <= 0) continue;
    argsByPid.set(pid, (match[2] ?? "").trim());
  }
  return argsByPid;
}

/**
 * Parse macOS `ps` output into structured rows.
 * - Preferred 2-argument form: `parsePsTable(commOutput, argsOutput)` joins
 *   `ps -axwwo pid=,ppid=,comm=` (comm last -> full path) and
 *   `ps -axwwo pid=,args=` by PID.
 * - Legacy 1-argument form: parses a single `pid ppid comm [args]` table; if
 *   macOS truncated `comm` to 16 chars (`comm.length === 16`) and `args` starts
 *   with that prefix, recovers the executable path from `argv[0]`.
 *
 * Note: `args` and `comm` are used strictly in-memory for process attribution
 * and MUST NEVER be written into aggregate artifacts.
 */
export function parsePsTable(psOutput, psArgsOutput = null) {
  if (typeof psOutput !== "string") return [];
  if (typeof psArgsOutput === "string") {
    const commRows = parsePsCommTable(psOutput);
    const argsByPid = parsePsArgsTable(psArgsOutput);
    return commRows.map((row) => ({
      ...row,
      args: argsByPid.get(row.pid) ?? ""
    }));
  }
  const rows = [];
  for (const line of psOutput.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const match = /^(\d+)\s+(\d+)\s+(\S+)(?:\s+(.*))?$/.exec(trimmed);
    if (!match) continue;
    const pid = Number(match[1]);
    const ppid = Number(match[2]);
    let comm = match[3];
    const args = (match[4] ?? "").trim();
    if (!Number.isInteger(pid) || pid <= 0) continue;
    if (comm.length === 16 && args && args.startsWith(comm)) {
      const argv0 = args.split(/\s+/, 1)[0];
      if (argv0 && argv0.length > comm.length) {
        comm = argv0;
      }
    }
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

  // Fail closed if a present header footprint line has an unparseable size token.
  if (
    (footprintMatch && physical_footprint_bytes === null) ||
    (peakMatch && physical_footprint_peak_bytes === null) ||
    (logicalMatch && logical_footprint_bytes === null)
  ) {
    return emptyVmmapSummary("failed");
  }

  const lines = text.split(/\r?\n/);
  const dividerIndex = findVmmapDividerLine(lines);
  const regions = [];
  let totalRow = null;
  let tableParseFailed = false;
  let hasVirtualCol = false;
  let hasResidentCol = false;
  let hasDirtyCol = false;
  let hasSwappedCol = false;

  if (dividerIndex >= 1) {
    const columns = parseVmmapHeaderColumns(lines, dividerIndex);
    const dataKinds = new Set(columns.slice(1).map((c) => c.kind));
    hasVirtualCol = dataKinds.has("virtual");
    hasResidentCol = dataKinds.has("resident");
    hasDirtyCol = dataKinds.has("dirty");
    hasSwappedCol = dataKinds.has("swapped");

    for (let i = dividerIndex + 1; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line.trim()) {
        if (regions.length > 0 || totalRow) break;
        continue;
      }
      if (/^\s*===+/.test(line)) continue;
      const parsed = parseVmmapRegionRow(line, columns);
      if (!parsed) continue;
      if (parsed.parse_failed) {
        tableParseFailed = true;
        break;
      }
      const lowerName = parsed.region_type.toLowerCase();
      const isSecondaryTotal = lowerName.startsWith("total, minus reserved");
      const enforceCoreColumns = !isSecondaryTotal || !totalRow;
      if (
        enforceCoreColumns &&
        ((hasVirtualCol && parsed.virtual_bytes === null) ||
          (hasResidentCol && parsed.resident_bytes === null) ||
          (hasDirtyCol && parsed.dirty_bytes === null) ||
          (hasSwappedCol && parsed.swapped_bytes === null))
      ) {
        tableParseFailed = true;
        break;
      }
      if (lowerName === "total") {
        totalRow = parsed;
      } else if (isSecondaryTotal) {
        if (!totalRow) totalRow = parsed;
      } else {
        regions.push(parsed);
      }
    }
  }

  if (tableParseFailed) {
    return emptyVmmapSummary("failed");
  }

  const hasAnyMetric =
    physical_footprint_bytes !== null ||
    physical_footprint_peak_bytes !== null ||
    regions.length > 0 ||
    totalRow !== null;

  if (!hasAnyMetric) {
    return emptyVmmapSummary("failed");
  }

  const hasRegions = regions.length > 0;
  const canSumDirty = hasRegions && hasDirtyCol && regions.every((r) => r.dirty_bytes !== null);
  const canSumSwapped = hasRegions && hasSwappedCol && regions.every((r) => r.swapped_bytes !== null);
  const canSumResident =
    hasRegions && hasResidentCol && regions.every((r) => r.resident_bytes !== null);
  const canSumVirtual =
    hasRegions && hasVirtualCol && regions.every((r) => r.virtual_bytes !== null);
  const canSumDirtyAndSwapped = canSumDirty && canSumSwapped;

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
    if (canSumDirty) sumDirty += r.dirty_bytes;
    if (canSumSwapped) sumSwapped += r.swapped_bytes;
    if (canSumResident) sumResident += r.resident_bytes;
    if (canSumVirtual) sumVirtual += r.virtual_bytes;

    if (EMPTY_LARGE_AND_REALLOC_REGION_TYPES.has(key)) {
      if (canSumDirty) emptyLargeReallocDirty += r.dirty_bytes;
      if (canSumSwapped) emptyLargeReallocSwapped += r.swapped_bytes;
      emptyLargeReallocSawRegion = true;
    }
    if (ALL_EMPTY_MALLOC_REGION_TYPES.has(key)) {
      if (canSumDirty) allEmptyMallocDirty += r.dirty_bytes;
      if (canSumSwapped) allEmptyMallocSwapped += r.swapped_bytes;
    }
    if (key === "iosurface") {
      if (canSumDirty) iosurfaceDirty += r.dirty_bytes;
      if (canSumSwapped) iosurfaceSwapped += r.swapped_bytes;
    } else if (OTHER_GRAPHICS_REGION_TYPES.has(key)) {
      if (canSumDirty) otherGraphicsDirty += r.dirty_bytes;
      if (canSumSwapped) otherGraphicsSwapped += r.swapped_bytes;
    } else if (key === "webkit malloc" || key.startsWith("webkit malloc")) {
      if (canSumDirty) webkitMallocDirty += r.dirty_bytes;
      if (canSumSwapped) webkitMallocSwapped += r.swapped_bytes;
    }
  }

  const totalDirtyBytes =
    totalRow?.dirty_bytes !== null && totalRow?.dirty_bytes !== undefined
      ? totalRow.dirty_bytes
      : canSumDirty
        ? sumDirty
        : null;
  const totalSwappedBytes =
    totalRow?.swapped_bytes !== null && totalRow?.swapped_bytes !== undefined
      ? totalRow.swapped_bytes
      : canSumSwapped
        ? sumSwapped
        : null;
  const totalResidentBytes =
    totalRow?.resident_bytes !== null && totalRow?.resident_bytes !== undefined
      ? totalRow.resident_bytes
      : canSumResident
        ? sumResident
        : null;
  const totalVirtualBytes =
    totalRow?.virtual_bytes !== null && totalRow?.virtual_bytes !== undefined
      ? totalRow.virtual_bytes
      : canSumVirtual
        ? sumVirtual
        : null;

  const iosurfaceBytes = canSumDirtyAndSwapped ? iosurfaceDirty + iosurfaceSwapped : null;
  const otherGraphicsBytes = canSumDirtyAndSwapped
    ? otherGraphicsDirty + otherGraphicsSwapped
    : null;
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
    empty_large_realloc_dirty_bytes: canSumDirty ? emptyLargeReallocDirty : null,
    empty_large_realloc_swapped_bytes: canSumSwapped ? emptyLargeReallocSwapped : null,
    empty_large_realloc_dirty_plus_swapped_bytes: canSumDirtyAndSwapped
      ? emptyLargeReallocDirty + emptyLargeReallocSwapped
      : null,
    empty_large_realloc_region_present: emptyLargeReallocSawRegion,
    all_empty_malloc_dirty_plus_swapped_bytes: canSumDirtyAndSwapped
      ? allEmptyMallocDirty + allEmptyMallocSwapped
      : null,
    iosurface_dirty_bytes: canSumDirty ? iosurfaceDirty : null,
    iosurface_swapped_bytes: canSumSwapped ? iosurfaceSwapped : null,
    iosurface_bytes: iosurfaceBytes,
    other_graphics_bytes: otherGraphicsBytes,
    graphics_total_bytes: graphicsTotalBytes,
    non_graphics_footprint_bytes: nonGraphicsFootprintBytes,
    webkit_malloc_bytes: canSumDirtyAndSwapped ? webkitMallocDirty + webkitMallocSwapped : null,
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
  if (
    label.includes("SIZE") ||
    label.includes("VOLATILE") ||
    label.includes("NONVOL") ||
    label.includes("EMPTY")
  ) {
    return "size_other";
  }
  return "other";
}

function parseVmmapRegionRow(line, columns) {
  if (columns.length < 2) return null;
  const dataCols = columns.slice(1);
  const lastCol = dataCols[dataCols.length - 1];
  const tokens = [];
  for (const match of line.matchAll(/\S+/g)) {
    tokens.push({
      text: match[0],
      start: match.index,
      end: match.index + match[0].length
    });
  }
  if (tokens.length < 2) return null;

  // Assign tokens to data columns strictly by column geometry from right to left.
  // Never absorb an unparseable token inside a numeric column into the region name.
  const assigned = new Map();
  const labelTokens = [];
  let maxColIdx = Infinity;
  let parseFailed = false;

  for (let i = tokens.length - 1; i >= 0; i -= 1) {
    const token = tokens[i];
    if (assigned.size === 0 && token.start > lastCol.end + 2) {
      // Ignore trailing prose notes printed to the right of the last column
      // (e.g., "see MALLOC ZONE table below", "reserved VM address space (unallocated)").
      continue;
    }
    if (token.end <= dataCols[0].start) {
      labelTokens.push(token);
      continue;
    }

    let bestCol = null;
    let bestDist = Infinity;
    for (const col of dataCols) {
      if (col.index >= maxColIdx || assigned.has(col.index)) continue;
      if (token.end > col.start && token.end <= col.end + 2) {
        const dist = Math.abs(token.end - col.end);
        if (dist < bestDist) {
          bestDist = dist;
          bestCol = col;
        }
      }
    }

    if (bestCol) {
      assigned.set(bestCol.index, token.text);
      maxColIdx = bestCol.index;
    } else if (maxColIdx <= dataCols[0].index) {
      // Already matched the leftmost numeric column; remaining tokens to the left are label text.
      labelTokens.push(token);
    } else {
      // Token lies inside the numeric column area but could not be matched to a valid column.
      parseFailed = true;
    }
  }

  labelTokens.reverse();
  const region_type = labelTokens.map((t) => t.text).join(" ").trim();
  if (!region_type || assigned.size === 0) {
    return parseFailed ? { parse_failed: true, region_type: region_type || "" } : null;
  }

  const byKind = {};
  for (const col of dataCols) {
    const val = assigned.get(col.index);
    if (val === undefined) continue;
    byKind[col.kind] = val;
    if (!validateVmmapCell(col.kind, val)) {
      parseFailed = true;
    }
  }

  if (parseFailed) {
    return { parse_failed: true, region_type };
  }

  const countRaw = byKind.count;
  const count = countRaw !== undefined ? Number(countRaw) : null;

  return {
    parse_failed: false,
    region_type,
    count,
    virtual_bytes: byKind.virtual !== undefined ? parseMacSizeToBytes(byKind.virtual) : null,
    resident_bytes: byKind.resident !== undefined ? parseMacSizeToBytes(byKind.resident) : null,
    dirty_bytes: byKind.dirty !== undefined ? parseMacSizeToBytes(byKind.dirty) : null,
    swapped_bytes: byKind.swapped !== undefined ? parseMacSizeToBytes(byKind.swapped) : null
  };
}

function validateVmmapCell(kind, raw) {
  switch (kind) {
    case "virtual":
    case "resident":
    case "dirty":
    case "swapped":
    case "bytes_allocated":
    case "frag_size":
    case "size_other":
      return parseMacSizeToBytes(raw) !== null;
    case "count":
    case "allocation_count":
      return /^\d+$/.test(raw);
    case "frag_pct":
      return /^\d+(?:\.\d+)?%$/.test(raw);
    default:
      return true;
  }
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
    const dirty = parseMacSizeToBytes(match[3]);
    const swapped = parseMacSizeToBytes(match[4]);
    if (dirty === null || swapped === null) {
      return {
        status: "failed",
        shared_bytes: null,
        private_bytes: null,
        unknown_sharing_bytes: null,
        shared_region_count: 0,
        private_region_count: 0
      };
    }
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
    if (bytes === null) {
      return {
        source: "heap_s",
        status: "failed",
        live_heap_bytes: null,
        live_allocation_count: null
      };
    }
    return {
      source: "heap_s",
      status: "available",
      live_heap_bytes: bytes,
      live_allocation_count: Number.isFinite(count) ? count : null
    };
  }

  // Modern macOS `heap -s` summary line: `All zones: 10982 nodes (1853456 bytes)`
  const allZonesMatch = /^\s*All zones:\s+(\d+)\s+nodes\s+\(([^)]+)\)/im.exec(text);
  if (allZonesMatch) {
    const count = Number(allZonesMatch[1]);
    const bytes = parseMacSizeToBytes(allZonesMatch[2]);
    if (bytes === null) {
      return {
        source: "heap_s",
        status: "failed",
        live_heap_bytes: null,
        live_allocation_count: null
      };
    }
    return {
      source: "heap_s",
      status: "available",
      live_heap_bytes: bytes,
      live_allocation_count: Number.isFinite(count) ? count : null
    };
  }

  // Header line fallback: `Process 12345: 412345 nodes malloced for 171008 KB`
  const headerMatch = /Process\s+\d+:\s+(\d+)\s+nodes\s+malloced\s+for\s+([0-9.,]+\s*[A-Za-z]+)/i.exec(
    text
  );
  if (headerMatch) {
    const count = Number(headerMatch[1]);
    const bytes = parseMacSizeToBytes(headerMatch[2]);
    if (bytes === null) {
      return {
        source: "heap_s",
        status: "failed",
        live_heap_bytes: null,
        live_allocation_count: null
      };
    }
    return {
      source: "heap_s",
      status: "available",
      live_heap_bytes: bytes,
      live_allocation_count: Number.isFinite(count) ? count : null
    };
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
  let parseFailed = false;

  for (const proc of processesList) {
    const pid = Number(proc?.pid);
    if (!Number.isInteger(pid) || pid <= 0) continue;
    if (targetSet && !targetSet.has(pid)) continue;
    const rawFootprint = proc.footprint ?? proc.phys_footprint;
    const rawPeak =
      proc.footprint_peak ??
      proc.phys_footprint_peak ??
      proc.peak ??
      proc.auxiliary?.phys_footprint_peak;
    const footprint = parseMacSizeToBytes(rawFootprint);
    const peak = parseMacSizeToBytes(rawPeak);
    if (
      (rawFootprint !== undefined && rawFootprint !== null && footprint === null) ||
      (rawPeak !== undefined && rawPeak !== null && peak === null)
    ) {
      parseFailed = true;
      continue;
    }
    const categories = extractFootprintCategories(proc.categories);
    if (categories.failed) {
      parseFailed = true;
      continue;
    }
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
      swapped_bytes: categories.swapped_bytes,
      dirty_plus_swapped_bytes: categories.dirty_plus_swapped_bytes
    });
  }

  const rawTopFootprint =
    parsed?.footprint ??
    parsed?.total_footprint ??
    parsed?.["total footprint"] ??
    parsed?.summary?.footprint;
  const topFootprint = parseMacSizeToBytes(rawTopFootprint);
  if (rawTopFootprint !== undefined && rawTopFootprint !== null && topFootprint === null) {
    parseFailed = true;
  }

  if (parseFailed || processesByPid.size === 0) {
    return {
      source: "footprint_json",
      status: "failed",
      aggregate_footprint_bytes: null,
      processes_by_pid: new Map()
    };
  }

  const coversAllTargets = !targetSet || processesByPid.size >= targetSet.size;
  const allHaveFootprint = [...processesByPid.values()].every((p) => p.footprint_bytes !== null);
  const status = coversAllTargets && allHaveFootprint ? "available" : "partial";

  return {
    source: "footprint_json",
    status,
    aggregate_footprint_bytes: status === "available" ? topFootprint : null,
    processes_by_pid: processesByPid
  };
}

function extractFootprintCategories(categories) {
  if (!categories || typeof categories !== "object") {
    return {
      failed: false,
      iosurface_bytes: null,
      other_graphics_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null,
      dirty_plus_swapped_bytes: null
    };
  }
  let iosurface = 0;
  let otherGraphics = 0;
  let totalDirty = 0;
  let totalSwapped = 0;
  let sawAny = false;
  let allHaveDirty = true;
  let allHaveSwapped = true;
  let allHaveContribution = true;

  const entries = Array.isArray(categories)
    ? categories.map((c) => [c?.name ?? "", c])
    : Object.entries(categories);

  for (const [name, entry] of entries) {
    if (!entry || typeof entry !== "object") continue;
    sawAny = true;

    const rawDirty = entry.dirty;
    const rawSwapped = entry.swapped !== undefined ? entry.swapped : entry.compressed;
    const rawFootprint = entry.footprint;

    const dirty = rawDirty !== undefined && rawDirty !== null ? parseMacSizeToBytes(rawDirty) : null;
    const swapped =
      rawSwapped !== undefined && rawSwapped !== null ? parseMacSizeToBytes(rawSwapped) : null;
    const explicitFootprint =
      rawFootprint !== undefined && rawFootprint !== null
        ? parseMacSizeToBytes(rawFootprint)
        : null;

    // Any present numeric field that fails to parse invalidates the category summary.
    if (
      (rawDirty !== undefined && rawDirty !== null && dirty === null) ||
      (rawSwapped !== undefined && rawSwapped !== null && swapped === null) ||
      (rawFootprint !== undefined && rawFootprint !== null && explicitFootprint === null)
    ) {
      return {
        failed: true,
        iosurface_bytes: null,
        other_graphics_bytes: null,
        dirty_bytes: null,
        swapped_bytes: null,
        dirty_plus_swapped_bytes: null
      };
    }

    if (dirty === null) {
      allHaveDirty = false;
    } else {
      totalDirty += dirty;
    }
    if (swapped === null) {
      allHaveSwapped = false;
    } else {
      totalSwapped += swapped;
    }

    // In `footprint -j`, `swapped` is already counted inside `dirty`
    // (unlike `vmmap`, where DIRTY excludes SWAPPED). Taking `dirty + swapped`
    // would double-count compressed memory.
    const footprintContribution = explicitFootprint !== null ? explicitFootprint : dirty;

    if (footprintContribution === null) {
      allHaveContribution = false;
    } else {
      const key = String(name).toLowerCase();
      if (key === "iosurface") {
        iosurface += footprintContribution;
      } else if (
        OTHER_GRAPHICS_REGION_TYPES.has(key) ||
        FOOTPRINT_OWNED_UNMAPPED_GRAPHICS_CATEGORIES.has(key) ||
        key === "iokit"
      ) {
        otherGraphics += footprintContribution;
      }
    }
  }

  if (!sawAny) {
    return {
      failed: false,
      iosurface_bytes: null,
      other_graphics_bytes: null,
      dirty_bytes: null,
      swapped_bytes: null,
      dirty_plus_swapped_bytes: null
    };
  }
  // In `footprint -j`, `dirty` is total dirty + compressed/swapped (`dirty_plus_swapped_bytes`)
  // and non-compressed dirty (`dirty_bytes`, matching `vmmap` DIRTY) is `dirty - swapped`.
  const dirtyPlusSwapped = allHaveDirty ? totalDirty : null;
  const swappedBytes = allHaveSwapped ? totalSwapped : null;
  const nonCompressedDirty =
    allHaveDirty && allHaveSwapped ? Math.max(0, totalDirty - totalSwapped) : null;
  return {
    failed: false,
    iosurface_bytes: allHaveContribution ? iosurface : null,
    other_graphics_bytes: allHaveContribution ? otherGraphics : null,
    dirty_bytes: nonCompressedDirty,
    swapped_bytes: swappedBytes,
    dirty_plus_swapped_bytes: dirtyPlusSwapped
  };
}

/**
 * Merge per-process `vmmap`, `footprint -j`, `heap -s`, and optional sharing-mode
 * probe results into one normalized process sample without double-counting
 * compressed memory or mixing `vmmap` dirty with `footprint -j` swapped.
 */
export function mergeProcessProbeMetrics({
  proc,
  vm,
  fp = null,
  heap,
  iosurfaceSharing,
  footprintResultStatus = "unavailable"
}) {
  const footprintBytes = vm.physical_footprint_bytes ?? fp?.footprint_bytes ?? null;
  const hasVmDirty = vm.dirty_bytes !== null;
  const dirtyBytes = hasVmDirty ? vm.dirty_bytes : (fp?.dirty_bytes ?? null);
  const swappedBytes = hasVmDirty ? vm.swapped_bytes : (fp?.swapped_bytes ?? null);
  const dirtyPlusSwappedBytes = hasVmDirty
    ? vm.dirty_plus_swapped_bytes
    : (fp?.dirty_plus_swapped_bytes ?? null);
  const iosurfaceBytes = vm.iosurface_bytes ?? fp?.iosurface_bytes ?? null;
  const otherGraphicsBytes = vm.other_graphics_bytes ?? fp?.other_graphics_bytes ?? null;
  const graphicsTotalBytes = vm.graphics_total_bytes ?? fp?.graphics_total_bytes ?? null;
  const nonGraphicsFootprintBytes =
    vm.non_graphics_footprint_bytes ??
    (footprintBytes !== null && graphicsTotalBytes !== null
      ? Math.max(0, footprintBytes - graphicsTotalBytes)
      : null);

  return {
    role: proc.role,
    pid: proc.pid,
    attribution: proc.attribution,
    vmmap_status: vm.status,
    heap_status: heap.status,
    footprint_status:
      fp && typeof fp.footprint_bytes === "number" && Number.isFinite(fp.footprint_bytes)
        ? "available"
        : fp
          ? "failed"
          : footprintResultStatus,
    footprint_bytes: footprintBytes,
    footprint_peak_bytes: vm.physical_footprint_peak_bytes ?? fp?.footprint_peak_bytes ?? null,
    resident_bytes: vm.resident_bytes ?? null,
    dirty_bytes: dirtyBytes,
    swapped_bytes: swappedBytes,
    dirty_plus_swapped_bytes: dirtyPlusSwappedBytes,
    live_heap_bytes: heap.live_heap_bytes,
    live_allocation_count: heap.live_allocation_count,
    empty_large_realloc_dirty_bytes: vm.empty_large_realloc_dirty_bytes,
    empty_large_realloc_swapped_bytes: vm.empty_large_realloc_swapped_bytes,
    empty_large_realloc_dirty_plus_swapped_bytes: vm.empty_large_realloc_dirty_plus_swapped_bytes,
    all_empty_malloc_dirty_plus_swapped_bytes: vm.all_empty_malloc_dirty_plus_swapped_bytes,
    iosurface_bytes: iosurfaceBytes,
    other_graphics_bytes: otherGraphicsBytes,
    graphics_total_bytes: graphicsTotalBytes,
    non_graphics_footprint_bytes: nonGraphicsFootprintBytes,
    webkit_malloc_bytes: vm.webkit_malloc_bytes,
    iosurface_sharing: iosurfaceSharing
  };
}

/**
 * Aggregate per-process metrics for one sampling tick, enforcing single-charge
 * IOSurface accounting so shared mappings between WebContent and GPU are never
 * counted twice in `overall`.
 */
export function aggregateSampleProcesses(
  processSamples,
  footprintAggregate = null,
  { requireWebcontent = true } = {}
) {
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

  // IOSurface single-charge overall derivation.
  // Fail closed: if ANY attributed process has no footprint — or if a non-one-shot
  // tick has zero attributed WebContent helpers — do NOT report "available"; mark
  // the tick/overall as "partial" or "failed" with null totals.
  const totalCount = processSamples.length;
  const measuredProcs = processSamples.filter(
    (p) => typeof p.footprint_bytes === "number" && Number.isFinite(p.footprint_bytes)
  );
  const measuredCount = measuredProcs.length;
  const allMeasured = totalCount > 0 && measuredCount === totalCount;
  const missingWebcontent = requireWebcontent && byRole.webcontent.length === 0;
  const overallComplete = allMeasured && !missingWebcontent;
  const overallStatus =
    measuredCount === 0 ? "failed" : overallComplete ? "available" : "partial";
  const overallStatusDetail =
    measuredCount === 0
      ? `failed 0/${totalCount}`
      : overallComplete
        ? "available"
        : allMeasured && missingWebcontent
          ? "partial (webcontent not attributed)"
          : missingWebcontent
            ? `partial ${measuredCount}/${totalCount}; webcontent not attributed`
            : `partial ${measuredCount}/${totalCount}`;

  let rawSumFootprint = overallComplete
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
    overallComplete &&
    footprintAggregate &&
    footprintAggregate.status === "available" &&
    footprintAggregate.aggregate_footprint_bytes !== null &&
    footprintCoversAllMeasured;

  if (hasFootprintMultiPid) {
    // Compute the raw sum from `footprint -j`'s own per-process footprints so
    // `raw_sum - overall` reflects VM-object deduplication from the same snapshot,
    // not timing drift between `footprint -j` and `vmmap --summary`.
    const fpPerProcFootprints =
      footprintAggregate.processes_by_pid instanceof Map
        ? measuredProcs.map((p) => footprintAggregate.processes_by_pid.get(p.pid)?.footprint_bytes)
        : [];
    const fpRawSum =
      fpPerProcFootprints.length === measuredProcs.length
        ? sumComplete(fpPerProcFootprints)
        : null;
    if (fpRawSum !== null) {
      rawSumFootprint = fpRawSum;
    }

    overallFootprintBytes = footprintAggregate.aggregate_footprint_bytes;
    iosurfaceDedupMethod = "footprint_vm_object_dedup";
    const iosurfacePerProc = measuredProcs
      .map((p) => p.iosurface_bytes)
      .filter((v) => typeof v === "number" && Number.isFinite(v));
    if (iosurfacePerProc.length === measuredProcs.length && iosurfacePerProc.length > 0) {
      iosurfaceChargedOnceBytes = Math.max(...iosurfacePerProc);
    }
    iosurfaceOverlapDeductedBytes =
      rawSumFootprint !== null ? Math.max(0, rawSumFootprint - overallFootprintBytes) : null;
  } else if (overallComplete) {
    const allHaveSharingMode = measuredProcs.every(
      (p) =>
        p.iosurface_sharing &&
        p.iosurface_sharing.status === "available" &&
        typeof p.iosurface_sharing.shared_bytes === "number" &&
        Number.isFinite(p.iosurface_sharing.shared_bytes) &&
        typeof p.iosurface_sharing.private_bytes === "number" &&
        Number.isFinite(p.iosurface_sharing.private_bytes) &&
        (p.iosurface_sharing.unknown_sharing_bytes === undefined ||
          (typeof p.iosurface_sharing.unknown_sharing_bytes === "number" &&
            Number.isFinite(p.iosurface_sharing.unknown_sharing_bytes)))
    );
    const allHaveIosurface = measuredProcs.every(
      (p) => typeof p.iosurface_bytes === "number" && Number.isFinite(p.iosurface_bytes)
    );

    if (allHaveSharingMode) {
      const sharedList = measuredProcs.map((p) => p.iosurface_sharing.shared_bytes);
      const privateList = measuredProcs.map((p) => p.iosurface_sharing.private_bytes);
      const unknownList = measuredProcs.map(
        (p) => p.iosurface_sharing.unknown_sharing_bytes ?? 0
      );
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

  const incompleteRoles = [];
  for (const [roleName, bucket] of [
    ["native", native],
    ["webcontent", webcontent],
    ["gpu", gpu],
    ["networking", networking]
  ]) {
    if (bucket.status === "partial" || bucket.status === "failed") {
      incompleteRoles.push(`${roleName}: ${bucket.status_detail}`);
    }
  }
  if (missingWebcontent) {
    incompleteRoles.push("webcontent: not attributed");
  }

  return {
    status: overallStatus,
    status_detail: overallStatusDetail,
    incomplete_roles: incompleteRoles,
    native,
    webcontent,
    gpu,
    networking,
    gpu_and_networking: gpuAndNetworking,
    overall: {
      status: overallStatus,
      status_detail: overallStatusDetail,
      process_count: totalCount,
      measured_process_count: measuredCount,
      footprint_bytes: overallFootprintBytes,
      raw_sum_footprint_bytes: rawSumFootprint,
      iosurface_charged_once_bytes: iosurfaceChargedOnceBytes,
      iosurface_overlap_deducted_bytes: iosurfaceOverlapDeductedBytes,
      iosurface_dedup_method: iosurfaceDedupMethod
    }
  };
}

function sumComplete(values) {
  if (values.length === 0) return null;
  let total = 0;
  for (const v of values) {
    if (typeof v !== "number" || !Number.isFinite(v)) return null;
    total += v;
  }
  return total;
}

function summarizeRoleBucket(procs, { includeHeap = false, includeGraphicsSplit = false }) {
  if (procs.length === 0) {
    const empty = {
      status: "unavailable",
      status_detail: "unavailable",
      process_count: 0,
      measured_process_count: 0,
      pids: [],
      attributions: [],
      footprint_bytes: null,
      footprint_peak_bytes: null,
      resident_bytes: null,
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

  const measuredCount = procs.filter(
    (p) => typeof p.footprint_bytes === "number" && Number.isFinite(p.footprint_bytes)
  ).length;
  const isComplete = measuredCount === procs.length;
  const status = isComplete ? "available" : measuredCount > 0 ? "partial" : "failed";
  const statusDetail = isComplete
    ? "available"
    : measuredCount > 0
      ? `partial ${measuredCount}/${procs.length}`
      : `failed 0/${procs.length}`;

  const footprint = isComplete ? sumComplete(procs.map((p) => p.footprint_bytes)) : null;
  const peak = isComplete ? sumComplete(procs.map((p) => p.footprint_peak_bytes)) : null;
  const resident = isComplete ? sumComplete(procs.map((p) => p.resident_bytes)) : null;
  const dirty = isComplete ? sumComplete(procs.map((p) => p.dirty_bytes)) : null;
  const swapped = isComplete ? sumComplete(procs.map((p) => p.swapped_bytes)) : null;
  const explicitDirtyPlusSwapped = isComplete
    ? sumComplete(procs.map((p) => p.dirty_plus_swapped_bytes))
    : null;
  const dirtyPlusSwapped = isComplete
    ? explicitDirtyPlusSwapped ?? (dirty !== null && swapped !== null ? dirty + swapped : null)
    : null;

  const out = {
    status,
    status_detail: statusDetail,
    process_count: procs.length,
    measured_process_count: measuredCount,
    pids: procs.map((p) => p.pid).sort((a, b) => a - b),
    attributions: [...new Set(procs.map((p) => p.attribution))].sort(),
    footprint_bytes: footprint,
    footprint_peak_bytes: peak,
    resident_bytes: resident,
    dirty_bytes: dirty,
    swapped_bytes: swapped,
    dirty_plus_swapped_bytes: dirtyPlusSwapped
  };

  if (includeHeap) {
    out.live_heap_bytes = isComplete ? sumComplete(procs.map((p) => p.live_heap_bytes)) : null;
    out.live_allocation_count = isComplete
      ? sumComplete(procs.map((p) => p.live_allocation_count))
      : null;
    out.empty_large_realloc_dirty_bytes = isComplete
      ? sumComplete(procs.map((p) => p.empty_large_realloc_dirty_bytes))
      : null;
    out.empty_large_realloc_swapped_bytes = isComplete
      ? sumComplete(procs.map((p) => p.empty_large_realloc_swapped_bytes))
      : null;
    out.empty_large_realloc_dirty_plus_swapped_bytes = isComplete
      ? sumComplete(procs.map((p) => p.empty_large_realloc_dirty_plus_swapped_bytes))
      : null;
    out.all_empty_malloc_dirty_plus_swapped_bytes = isComplete
      ? sumComplete(procs.map((p) => p.all_empty_malloc_dirty_plus_swapped_bytes))
      : null;
  }

  if (includeGraphicsSplit) {
    const iosurface = isComplete ? sumComplete(procs.map((p) => p.iosurface_bytes)) : null;
    const otherGraphics = isComplete
      ? sumComplete(procs.map((p) => p.other_graphics_bytes))
      : null;
    const graphicsTotal =
      iosurface !== null && otherGraphics !== null ? iosurface + otherGraphics : null;
    out.iosurface_bytes = iosurface;
    out.other_graphics_bytes = otherGraphics;
    out.graphics_total_bytes = graphicsTotal;
    out.non_graphics_footprint_bytes =
      footprint !== null && graphicsTotal !== null
        ? Math.max(0, footprint - graphicsTotal)
        : null;
    out.webkit_malloc_bytes = isComplete
      ? sumComplete(procs.map((p) => p.webkit_malloc_bytes))
      : null;
  }

  return out;
}

function summarizeGpuAndNetworking(gpu, networking, procs) {
  if (procs.length === 0) {
    return {
      status: "unavailable",
      status_detail: "unavailable",
      process_count: 0,
      measured_process_count: 0,
      footprint_bytes: null,
      non_iosurface_footprint_bytes: null,
      iosurface_bytes: null
    };
  }
  const measuredCount = procs.filter(
    (p) => typeof p.footprint_bytes === "number" && Number.isFinite(p.footprint_bytes)
  ).length;
  const isComplete = measuredCount === procs.length;
  const status = isComplete ? "available" : measuredCount > 0 ? "partial" : "failed";
  const statusDetail = isComplete
    ? "available"
    : measuredCount > 0
      ? `partial ${measuredCount}/${procs.length}`
      : `failed 0/${procs.length}`;

  if (!isComplete) {
    return {
      status,
      status_detail: statusDetail,
      process_count: procs.length,
      measured_process_count: measuredCount,
      footprint_bytes: null,
      non_iosurface_footprint_bytes: null,
      iosurface_bytes: null
    };
  }

  const footprint = sumComplete(procs.map((p) => p.footprint_bytes));
  const iosurface =
    gpu.process_count > 0 ? gpu.iosurface_bytes : sumComplete(procs.map((p) => p.iosurface_bytes));
  const nonIosurface =
    footprint !== null && iosurface !== null ? Math.max(0, footprint - iosurface) : null;
  return {
    status,
    status_detail: statusDetail,
    process_count: procs.length,
    measured_process_count: measuredCount,
    footprint_bytes: footprint,
    non_iosurface_footprint_bytes: nonIosurface,
    iosurface_bytes: iosurface
  };
}

function isSampleMissingWebcontent(sample) {
  const wc = sample?.aggregate?.webcontent;
  if (!wc) return false;
  if (typeof wc.process_count === "number") return wc.process_count === 0;
  if (wc.status === "unavailable") return true;
  if (Array.isArray(wc.pids)) return wc.pids.length === 0;
  return false;
}

function isSampleFailed(sample) {
  return (
    sample?.status === "failed" ||
    sample?.aggregate?.status === "failed" ||
    sample?.aggregate?.overall?.status === "failed"
  );
}

function isSamplePartial(sample) {
  if (isSampleFailed(sample)) return false;
  if (sample?.phase !== "single_shot" && isSampleMissingWebcontent(sample)) return true;
  return (
    sample?.status === "partial" ||
    sample?.aggregate?.status === "partial" ||
    sample?.aggregate?.overall?.status === "partial"
  );
}

export function isSampleComplete(sample) {
  if (isSampleFailed(sample) || isSamplePartial(sample)) return false;
  const overallFootprint = sample?.aggregate?.overall?.footprint_bytes;
  return typeof overallFootprint === "number" && Number.isFinite(overallFootprint);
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
    if (isSampleFailed(sample)) continue;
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
  const completeSamples = samples.filter(isSampleComplete);
  const completeIdleSamples = idleSamples.filter(isSampleComplete);
  const partialSamples = samples.filter(isSamplePartial);
  const failedSamples = samples.filter(isSampleFailed);

  const idleDurationSeconds =
    completeIdleSamples.length >= 2
      ? Math.max(
          0,
          completeIdleSamples[completeIdleSamples.length - 1].elapsed_s -
            completeIdleSamples[0].elapsed_s
        )
      : 0;

  const pidChanges = countPidTurnover(samples);
  const dedupMethods = [
    ...new Set(
      samples
        .map((s) => s.aggregate?.overall?.iosurface_dedup_method)
        .filter((m) => m && m !== "unavailable")
    )
  ];
  const incompleteRoleDetails = [
    ...new Set([
      ...samples.flatMap((s) => s.aggregate?.incomplete_roles ?? []),
      ...(samples.some((s) => s?.phase !== "single_shot" && isSampleMissingWebcontent(s))
        ? ["webcontent: not attributed"]
        : [])
    ])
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
      complete_samples: completeSamples.length,
      complete_idle_samples: completeIdleSamples.length,
      partial_samples: partialSamples.length,
      failed_samples: failedSamples.length,
      observed_idle_duration_seconds: idleDurationSeconds
    },
    incomplete_role_details: incompleteRoleDetails,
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

/**
 * Determine final run status, fail-closed stop reason, and process exit code.
 * Never marks a truncated, partial-only, or short-idle run as "completed" / exit 0.
 */
export function evaluateRunOutcome({
  samples = [],
  summary,
  protocol = DEFAULT_PROTOCOL,
  oneShot = false,
  interrupted = false,
  stopReason = null
}) {
  const counts = summary?.counts ?? {};
  const completeSamples = counts.complete_samples ?? 0;
  const completeIdleSamples = counts.complete_idle_samples ?? 0;
  const partialSamples = counts.partial_samples ?? 0;
  const observedIdle = counts.observed_idle_duration_seconds ?? 0;

  if (interrupted) {
    return {
      status: "interrupted_partial",
      stop_reason: stopReason ?? "interrupted_by_signal",
      exit_code: 1
    };
  }

  if (stopReason) {
    return {
      status: samples.length === 0 || completeSamples === 0 ? "failed" : "stopped_partial",
      stop_reason: stopReason,
      exit_code: 1
    };
  }

  if (oneShot) {
    if (completeSamples === 0) {
      return partialSamples > 0
        ? {
            status: "stopped_partial",
            stop_reason: "partial_sample_only",
            exit_code: 1
          }
        : {
            status: "failed",
            stop_reason: "no_complete_sample",
            exit_code: 1
          };
    }
    return {
      status: "single_shot",
      stop_reason: null,
      exit_code: 0
    };
  }

  const hasUnattributedWebcontent =
    (summary?.incomplete_role_details ?? []).includes("webcontent: not attributed") ||
    samples.some((s) => s?.phase !== "single_shot" && isSampleMissingWebcontent(s));

  if (completeSamples === 0) {
    return {
      status: partialSamples > 0 ? "stopped_partial" : "failed",
      stop_reason:
        partialSamples > 0
          ? hasUnattributedWebcontent
            ? "webcontent_not_attributed"
            : "no_complete_idle_samples"
          : "no_complete_samples",
      exit_code: 1
    };
  }

  if (completeIdleSamples === 0) {
    return {
      status: "stopped_partial",
      stop_reason: hasUnattributedWebcontent
        ? "webcontent_not_attributed"
        : "no_complete_idle_samples",
      exit_code: 1
    };
  }

  if (protocol.idle_seconds > 0 && observedIdle < protocol.idle_seconds) {
    return {
      status: "stopped_partial",
      stop_reason: `idle_window_shorter_than_requested (${observedIdle}s < ${protocol.idle_seconds}s)`,
      exit_code: 1
    };
  }

  return {
    status: "completed",
    stop_reason: null,
    exit_code: 0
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

  const statusLine = meta.stop_reason
    ? `${meta.status ?? "unknown"} (reason: \`${meta.stop_reason}\`)`
    : `${meta.status ?? "unknown"}`;
  const completeIdle = summary.counts?.complete_idle_samples ?? summary.counts?.idle_samples ?? 0;
  const partialCount = summary.counts?.partial_samples ?? 0;
  const failedCount = summary.counts?.failed_samples ?? 0;
  const incompleteDetails = summary.incomplete_role_details ?? [];

  const lines = [
    GENERATED_MD_MARKER,
    "# macOS Desktop Memory Baseline Record",
    "",
    `- **Schema version:** ${record.schema_version ?? SAMPLER_SCHEMA_VERSION}`,
    `- **Status:** ${statusLine}`,
    `- **Revision:** \`${meta.git_sha ?? "unknown"}\` (version \`${meta.app_version ?? "unknown"}\`)`,
    `- **Platform:** \`${meta.os ?? "unknown"}\` / \`${meta.arch ?? "unknown"}\` (macOS \`${meta.os_version ?? "unavailable"}\`)`,
    `- **Fixture / server:** \`${meta.fixture ?? "unknown"}\` / \`${meta.server ?? "unknown"}\``,
    `- **WebKit 15-minute memory cache clear (#2479):** \`${meta.webkit_memory_cache_clear_15m ?? "unknown"}\``,
    `- **Window size / display scale:** \`${meta.window_size ?? "unknown"}\` / \`${meta.display_scale ?? "unavailable"}\``,
    `- **Protocol:** warm-up ${summary.protocol?.warmup_seconds ?? "unavailable"} s, idle ${summary.protocol?.idle_seconds ?? "unavailable"} s, interval ${summary.protocol?.interval_seconds ?? "unavailable"} s`,
    `- **Observed samples:** total ${summary.counts?.total_samples ?? 0} (warm-up ${summary.counts?.warmup_samples ?? 0}, idle ${summary.counts?.idle_samples ?? 0}, complete idle ${completeIdle}, partial ${partialCount}, failed ${failedCount}), observed idle window ${summary.counts?.observed_idle_duration_seconds ?? 0} s`,
    ...(incompleteDetails.length > 0
      ? [`- **Incomplete role measurements:** ${incompleteDetails.join("; ")}`]
      : []),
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
