// Deterministic macOS desktop memory regression analysis, workload catalog,
// checkpoint extraction, plateau-vs-sustained-growth classification, multi-run
// calibration, calibrated threshold gating, synthetic trace verification, and
// private-data-free reporting (Refs #2503, #2506).
//
// Zero external dependencies; runs identically on macOS, Linux, and Windows.

import {
  MIB,
  PROVISIONAL_REFERENCE_TARGETS,
  SECONDS_PER_HOUR,
  assertPrivateDataFree,
  computeRunSummary,
  formatBytesMiB,
  formatSlope,
  isSampleComplete
} from "./macos-memory-parser.mjs";

export const REGRESSION_SCHEMA_VERSION = 1;
export const REGRESSION_GENERATED_MD_MARKER =
  "<!-- generated-by: scripts/desktop-macos-memory-regression.mjs -->";

export const REQUIRED_CHECKPOINTS = Object.freeze([
  "after_warmup",
  "peak",
  "on_completion",
  "idle_10s",
  "idle_60s",
  "idle_5m"
]);

export const CLOSED_QA_TOKEN_SPECS = Object.freeze([
  Object.freeze({
    key: "macos_memory_workload",
    valueSpec: "<id>",
    pattern: /^[a-z0-9_-]+$/i
  }),
  Object.freeze({
    key: "macos_memory_mode",
    valueSpec: "<observe|gate|calibrate|synthetic_verify>",
    allowedValues: Object.freeze(["observe", "gate", "calibrate", "synthetic_verify"])
  }),
  Object.freeze({
    key: "macos_memory_checkpoints",
    valueSpec: "<ok|incomplete>",
    allowedValues: Object.freeze(["ok", "incomplete"])
  }),
  Object.freeze({
    key: "macos_memory_trend",
    valueSpec: "<plateau|sustained_growth|missing_data>",
    allowedValues: Object.freeze(["plateau", "sustained_growth", "missing_data"])
  }),
  Object.freeze({
    key: "macos_memory_annotations",
    valueSpec: "cache_clears:<n>,process_restarts:<n>",
    pattern: /^cache_clears:\d+,process_restarts:\d+$/
  }),
  Object.freeze({
    key: "macos_memory_privacy",
    valueSpec: "ok",
    allowedValues: Object.freeze(["ok"])
  }),
  Object.freeze({
    key: "macos_memory_cleanup",
    valueSpec: "<ok|fail>",
    allowedValues: Object.freeze(["ok", "fail"])
  }),
  Object.freeze({
    key: "macos_memory_regression",
    valueSpec: "<ok|fail|observe_only>",
    allowedValues: Object.freeze(["ok", "fail", "observe_only"])
  }),
  Object.freeze({
    key: "macos_memory_calibration_runs",
    valueSpec: "<n>",
    pattern: /^\d+$/
  }),
  Object.freeze({
    key: "macos_memory_calibration_ready",
    valueSpec: "<ok|noisy>",
    allowedValues: Object.freeze(["ok", "noisy"])
  }),
  Object.freeze({
    key: "macos_memory_synthetic_cases",
    valueSpec: "<passed>/<total>",
    pattern: /^\d+\/\d+$/
  }),
  Object.freeze({
    key: "macos_memory_synthetic_verify",
    valueSpec: "<ok|fail>",
    allowedValues: Object.freeze(["ok", "fail"])
  })
]);

export const CLOSED_QA_TOKENS = Object.freeze(
  CLOSED_QA_TOKEN_SPECS.map((spec) => `${spec.key}=${spec.valueSpec}`)
);

const CLOSED_QA_TOKEN_SPEC_BY_KEY = new Map(
  CLOSED_QA_TOKEN_SPECS.map((spec) => [spec.key, spec])
);

export function assertValidQaTokens(tokenText) {
  const lines = String(tokenText ?? "")
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  if (lines.length === 0) {
    throw new Error("QA token output must not be empty.");
  }
  for (const line of lines) {
    const eqIdx = line.indexOf("=");
    if (eqIdx <= 0) {
      throw new Error(`Malformed QA token line: "${line}"`);
    }
    const key = line.slice(0, eqIdx);
    const value = line.slice(eqIdx + 1);
    const spec = CLOSED_QA_TOKEN_SPEC_BY_KEY.get(key);
    if (!spec) {
      throw new Error(`Unknown QA token key "${key}" in "${line}"`);
    }
    if (spec.allowedValues) {
      if (!spec.allowedValues.includes(value)) {
        throw new Error(
          `QA token "${key}" emitted disallowed value "${value}" (expected ${spec.valueSpec}).`
        );
      }
    } else if (spec.pattern && !spec.pattern.test(value)) {
      throw new Error(
        `QA token "${key}" emitted value "${value}" that does not match ${spec.valueSpec}.`
      );
    }
  }
  return tokenText;
}

export const IDLE_CHECKPOINT_OFFSETS_SECONDS = Object.freeze([
  { name: "idle_10s", offset_s: 10 },
  { name: "idle_60s", offset_s: 60 },
  { name: "idle_5m", offset_s: 300 }
]);

export const DEFAULT_TREND_OPTIONS = Object.freeze({
  sustained_growth_mib_per_hour: PROVISIONAL_REFERENCE_TARGETS.sustained_growth_mib_per_hour,
  min_samples: 3,
  min_r_squared: 0.5,
  second_half_ratio: 0.5,
  plateau_recovery_ratio: 0.15
});

export const DEFAULT_CALIBRATION_OPTIONS = Object.freeze({
  min_runs: 3,
  headroom_ratio: 0.2,
  min_headroom_mib: 25,
  max_cv: 0.25
});

export const WORKLOAD_DEFINITIONS = Object.freeze({
  smoke: Object.freeze({
    id: "smoke",
    kind: "smoke",
    opt_in: false,
    description:
      "Short repeatable pure-idle smoke run (warm-up, 30s hands-off observation window, post-idle checkpoints)",
    default_warmup_seconds: 15,
    default_active_seconds: 30,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 10,
    requires_interactive_macos_session: false,
    deterministic_steps: Object.freeze([
      "settle_initial_window(1280x820)",
      "sample_checkpoint(after_warmup)",
      "observe_pure_idle_window(30s)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  idle: Object.freeze({
    id: "idle",
    kind: "focused",
    opt_in: false,
    description: "Hands-off steady-state idle baseline after warm-up",
    default_warmup_seconds: 300,
    default_active_seconds: 0,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 60,
    requires_interactive_macos_session: false,
    deterministic_steps: Object.freeze([
      "settle_initial_window(1280x820)",
      "warmup_hands_off(300s)",
      "sample_checkpoint(after_warmup)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)",
      "extended_idle_observation(1800s)"
    ])
  }),
  timeline_scroll: Object.freeze({
    id: "timeline_scroll",
    kind: "focused",
    opt_in: false,
    description: "Repeated virtualized timeline scrolling up and back to live edge",
    default_warmup_seconds: 60,
    default_active_seconds: 180,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "open_synthetic_room(3000_rows)",
      "sample_checkpoint(after_warmup)",
      "scroll_timeline_cycles(cycles=20, steps_per_cycle=25, step_px=240)",
      "return_to_live_edge()",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  room_switch: Object.freeze({
    id: "room_switch",
    kind: "focused",
    opt_in: false,
    description: "Repeated room switching across synthetic rooms and spaces",
    default_warmup_seconds: 60,
    default_active_seconds: 180,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "seed_synthetic_rooms(count=6)",
      "sample_checkpoint(after_warmup)",
      "switch_rooms_round_robin(cycles=25, dwell_ms=600)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  window_sidebar_resize: Object.freeze({
    id: "window_sidebar_resize",
    kind: "focused",
    opt_in: false,
    description: "Repeated main window and sidebar width/height resize cycles",
    default_warmup_seconds: 60,
    default_active_seconds: 120,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "set_window_size(1280x820)",
      "sample_checkpoint(after_warmup)",
      "resize_window_sequence(1280x820 -> 1440x900 -> 960x720 -> 1280x820, cycles=10)",
      "resize_sidebar_sequence(240px -> 360px -> 220px -> 280px, cycles=10)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  media: Object.freeze({
    id: "media",
    kind: "focused",
    opt_in: false,
    description: "Synthetic image/video/audio load, media gallery, and viewer cycling",
    default_warmup_seconds: 60,
    default_active_seconds: 180,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "open_synthetic_media_room(images=12, videos=2, audio=2)",
      "sample_checkpoint(after_warmup)",
      "open_media_gallery_and_cycle_viewer(cycles=8)",
      "close_media_viewer_and_gallery()",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  threads: Object.freeze({
    id: "threads",
    kind: "focused",
    opt_in: false,
    description: "Repeated thread pane open, scroll, switch, and close cycles",
    default_warmup_seconds: 60,
    default_active_seconds: 150,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "open_synthetic_threads_room(threads=8, replies_per_thread=40)",
      "sample_checkpoint(after_warmup)",
      "open_scroll_close_threads(cycles=12)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  search: Object.freeze({
    id: "search",
    kind: "focused",
    opt_in: false,
    description: "Repeated synthetic search query execution, result jump, and clear cycles",
    default_warmup_seconds: 60,
    default_active_seconds: 150,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "open_synthetic_indexed_rooms()",
      "sample_checkpoint(after_warmup)",
      "run_search_queries_and_navigate(queries=15, clear_between=true)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  minimize_restore: Object.freeze({
    id: "minimize_restore",
    kind: "focused",
    opt_in: false,
    description: "Repeated window minimize/hide and restore cycles",
    default_warmup_seconds: 60,
    default_active_seconds: 120,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 15,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "set_window_size(1280x820)",
      "sample_checkpoint(after_warmup)",
      "minimize_and_restore_window(cycles=10, hidden_dwell_s=5, visible_dwell_s=5)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  }),
  mixed_long_session: Object.freeze({
    id: "mixed_long_session",
    kind: "long_session",
    opt_in: true,
    min_duration_hours: 8,
    max_duration_hours: 24,
    default_duration_hours: 8,
    description:
      "Opt-in 8-24 hour mixed long-session soak rotating across interactive workloads and idle windows",
    default_warmup_seconds: 300,
    default_active_seconds: 8 * 3600,
    default_idle_checkpoints_seconds: Object.freeze([10, 60, 300]),
    default_interval_seconds: 60,
    requires_interactive_macos_session: true,
    deterministic_steps: Object.freeze([
      "settle_initial_window(1280x820)",
      "warmup_hands_off(300s)",
      "sample_checkpoint(after_warmup)",
      "rotate_workloads_for_duration(timeline_scroll, room_switch, window_sidebar_resize, media, threads, search, minimize_restore, idle_15m)",
      "sample_checkpoint(on_completion)",
      "idle_checkpoints(10s, 60s, 300s)"
    ])
  })
});

export function listWorkloads() {
  return Object.values(WORKLOAD_DEFINITIONS);
}

export function getWorkloadDefinition(id) {
  const def = WORKLOAD_DEFINITIONS[id];
  if (!def) {
    throw new Error(
      `Unknown workload "${id}". Valid workloads: ${Object.keys(WORKLOAD_DEFINITIONS).join(", ")}`
    );
  }
  return def;
}

const PROCESS_ROLES = ["native", "webcontent", "gpu", "networking"];

/**
 * Extract lifecycle annotations from a trace:
 * - Automatic `process_restart` annotations from per-role PID turnover across samples.
 * - Explicit external annotations (`cache_clear`, `process_restart`, etc.).
 */
export function extractAnnotations(samples = [], externalAnnotations = []) {
  const items = [];
  const seenRestartKeys = new Set();
  const lastPidsByRole = new Map();

  for (const sample of samples) {
    const elapsed = Number.isFinite(sample?.elapsed_s) ? sample.elapsed_s : 0;
    const timestamp = sample?.timestamp_utc ?? null;
    for (const role of PROCESS_ROLES) {
      const pids = Array.isArray(sample?.aggregate?.[role]?.pids)
        ? [...sample.aggregate[role].pids].filter((p) => Number.isInteger(p) && p > 0).sort((a, b) => a - b)
        : [];
      if (pids.length === 0) continue;
      const prev = lastPidsByRole.get(role);
      if (prev && prev.join(",") !== pids.join(",")) {
        const key = `${role}:${elapsed}:${pids.join(",")}`;
        seenRestartKeys.add(key);
        items.push({
          kind: "process_restart",
          source: "pid_turnover",
          role,
          elapsed_s: elapsed,
          timestamp_utc: timestamp,
          previous_pids: prev,
          current_pids: pids
        });
      }
      lastPidsByRole.set(role, pids);
    }
  }

  const extList = Array.isArray(externalAnnotations) ? externalAnnotations : [];
  for (const raw of extList) {
    if (!raw || typeof raw !== "object") continue;
    const kind = String(raw.kind ?? "").trim();
    if (!kind) continue;
    const elapsed = Number.isFinite(raw.elapsed_s) ? raw.elapsed_s : null;
    if (kind === "process_restart") {
      const role = String(raw.role ?? "unknown");
      const currentPids = Array.isArray(raw.current_pids) ? raw.current_pids : [];
      const key = `${role}:${elapsed}:${currentPids.join(",")}`;
      if (seenRestartKeys.has(key)) continue;
      seenRestartKeys.add(key);
      items.push({
        kind: "process_restart",
        source: String(raw.source ?? "external"),
        role,
        elapsed_s: elapsed,
        timestamp_utc: raw.timestamp_utc ?? null,
        previous_pids: Array.isArray(raw.previous_pids) ? raw.previous_pids : [],
        current_pids: currentPids
      });
    } else if (kind === "cache_clear") {
      items.push({
        kind: "cache_clear",
        source: String(raw.source ?? "webkit_memory_cache"),
        elapsed_s: elapsed,
        timestamp_utc: raw.timestamp_utc ?? null,
        outcome: String(raw.outcome ?? "completed"),
        scope: String(raw.scope ?? "WKWebsiteDataTypeMemoryCache"),
        observed_delta_bytes: finiteOrNull(raw.observed_delta_bytes)
      });
    } else {
      items.push({
        kind,
        source: String(raw.source ?? "external"),
        elapsed_s: elapsed,
        timestamp_utc: raw.timestamp_utc ?? null,
        detail: typeof raw.detail === "string" ? raw.detail : null
      });
    }
  }

  items.sort((a, b) => (a.elapsed_s ?? -1) - (b.elapsed_s ?? -1));

  const restartByRole = { native: 0, webcontent: 0, gpu: 0, networking: 0 };
  let cacheClearCount = 0;
  let restartCount = 0;
  for (const item of items) {
    if (item.kind === "cache_clear") cacheClearCount += 1;
    if (item.kind === "process_restart") {
      restartCount += 1;
      if (Object.hasOwn(restartByRole, item.role)) {
        restartByRole[item.role] += 1;
      }
    }
  }

  return {
    counts: {
      total: items.length,
      cache_clear: cacheClearCount,
      process_restart: restartCount,
      process_restart_by_role: restartByRole
    },
    items
  };
}

function finiteOrNull(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function normalizeDomAndResources(raw) {
  if (!raw || typeof raw !== "object") {
    return {
      status: "unavailable",
      dom_node_count: null,
      mounted_timeline_rows: null,
      live_listener_count: null,
      live_observer_targets: null,
      image_element_count: null,
      media_element_count: null,
      canvas_element_count: null,
      object_url_count: null,
      js_heap_used_bytes: null
    };
  }
  const normalized = {
    dom_node_count: finiteOrNull(raw.dom_node_count),
    mounted_timeline_rows: finiteOrNull(raw.mounted_timeline_rows),
    live_listener_count: finiteOrNull(raw.live_listener_count),
    live_observer_targets: finiteOrNull(raw.live_observer_targets),
    image_element_count: finiteOrNull(raw.image_element_count),
    media_element_count: finiteOrNull(raw.media_element_count),
    canvas_element_count: finiteOrNull(raw.canvas_element_count),
    object_url_count: finiteOrNull(raw.object_url_count),
    js_heap_used_bytes: finiteOrNull(raw.js_heap_used_bytes)
  };
  const hasAny = Object.values(normalized).some((v) => v !== null);
  return {
    status: raw.status === "unavailable" || !hasAny ? "unavailable" : "available",
    ...normalized
  };
}

function checkpointFromSample(sample) {
  if (!sample || !isSampleComplete(sample)) {
    return {
      status: "missing",
      reason: sample ? "sample_incomplete" : "not_recorded",
      elapsed_s: sample?.elapsed_s ?? null,
      native_footprint_bytes: null,
      native_resident_bytes: null,
      native_live_heap_bytes: null,
      native_empty_large_realloc_bytes: null,
      webcontent_footprint_bytes: null,
      webcontent_resident_bytes: null,
      webcontent_graphics_bytes: null,
      webcontent_iosurface_bytes: null,
      webcontent_non_graphics_bytes: null,
      gpu_and_networking_footprint_bytes: null,
      overall_footprint_bytes: null,
      overall_raw_sum_footprint_bytes: null,
      dom_and_resources: normalizeDomAndResources(null)
    };
  }
  const agg = sample.aggregate ?? {};
  return {
    status: "available",
    reason: null,
    elapsed_s: sample.elapsed_s,
    native_footprint_bytes: finiteOrNull(agg.native?.footprint_bytes),
    native_resident_bytes: finiteOrNull(agg.native?.resident_bytes),
    native_live_heap_bytes: finiteOrNull(agg.native?.live_heap_bytes),
    native_empty_large_realloc_bytes: finiteOrNull(
      agg.native?.empty_large_realloc_dirty_plus_swapped_bytes
    ),
    webcontent_footprint_bytes: finiteOrNull(agg.webcontent?.footprint_bytes),
    webcontent_resident_bytes: finiteOrNull(agg.webcontent?.resident_bytes),
    webcontent_graphics_bytes: finiteOrNull(agg.webcontent?.graphics_total_bytes),
    webcontent_iosurface_bytes: finiteOrNull(agg.webcontent?.iosurface_bytes),
    webcontent_non_graphics_bytes: finiteOrNull(agg.webcontent?.non_graphics_footprint_bytes),
    gpu_and_networking_footprint_bytes: finiteOrNull(agg.gpu_and_networking?.footprint_bytes),
    overall_footprint_bytes: finiteOrNull(agg.overall?.footprint_bytes),
    overall_raw_sum_footprint_bytes: finiteOrNull(agg.overall?.raw_sum_footprint_bytes),
    dom_and_resources: normalizeDomAndResources(sample.dom_and_resources)
  };
}

function findClosestSample(samples, targetElapsedS, toleranceS) {
  let best = null;
  let bestDist = Infinity;
  for (const s of samples) {
    if (!Number.isFinite(s?.elapsed_s)) continue;
    const dist = Math.abs(s.elapsed_s - targetElapsedS);
    if (dist <= toleranceS && dist < bestDist) {
      bestDist = dist;
      best = s;
    }
  }
  return best;
}

/**
 * Extract the 6 mandatory #2506 checkpoints:
 * after_warmup, peak, on_completion, idle_10s, idle_60s, idle_5m.
 */
export function extractCheckpoints(samples = [], protocol = {}) {
  const warmupS = finiteOrNull(protocol.warmup_seconds) ?? 0;
  const activeS = finiteOrNull(protocol.active_seconds) ?? 0;
  const intervalS = finiteOrNull(protocol.interval_seconds) ?? 15;
  const workloadEndS = warmupS + activeS;

  const byTag = new Map();
  for (const sample of samples) {
    if (typeof sample?.checkpoint === "string" && sample.checkpoint.trim()) {
      const tag = sample.checkpoint.trim();
      // Keep the latest recorded sample for a tag if repeated, preferring complete samples.
      const prev = byTag.get(tag);
      if (!prev || (!isSampleComplete(prev) && isSampleComplete(sample))) {
        byTag.set(tag, sample);
      }
    }
  }

  const completeSamples = samples.filter(isSampleComplete);

  const afterWarmupSample =
    byTag.get("after_warmup") ??
    findClosestSample(samples, warmupS, Math.max(5, intervalS)) ??
    samples.find((s) => s.phase !== "warmup") ??
    null;

  const onCompletionSample =
    byTag.get("on_completion") ??
    (activeS === 0
      ? afterWarmupSample
      : findClosestSample(samples, workloadEndS, Math.max(10, intervalS))) ??
    null;

  const idle10sSample =
    byTag.get("idle_10s") ?? findClosestSample(samples, workloadEndS + 10, 4) ?? null;
  const idle60sSample =
    byTag.get("idle_60s") ?? findClosestSample(samples, workloadEndS + 60, 15) ?? null;
  const idle5mSample =
    byTag.get("idle_5m") ??
    findClosestSample(samples, workloadEndS + 300, Math.max(30, intervalS)) ??
    null;

  let peakSample = null;
  for (const s of completeSamples) {
    const overall = s.aggregate?.overall?.footprint_bytes;
    if (!Number.isFinite(overall)) continue;
    if (!peakSample || overall > peakSample.aggregate.overall.footprint_bytes) {
      peakSample = s;
    }
  }

  const checkpoints = {
    after_warmup: checkpointFromSample(afterWarmupSample),
    peak: checkpointFromSample(peakSample),
    on_completion: checkpointFromSample(onCompletionSample),
    idle_10s: checkpointFromSample(idle10sSample),
    idle_60s: checkpointFromSample(idle60sSample),
    idle_5m: checkpointFromSample(idle5mSample)
  };

  // Enrich peak with max OS-reported peaks where available
  if (checkpoints.peak.status === "available") {
    const nativeOsPeaks = completeSamples
      .map((s) => finiteOrNull(s.aggregate?.native?.footprint_peak_bytes))
      .filter((v) => v !== null);
    const wcOsPeaks = completeSamples
      .map((s) => finiteOrNull(s.aggregate?.webcontent?.footprint_peak_bytes))
      .filter((v) => v !== null);
    checkpoints.peak.native_os_peak_bytes =
      nativeOsPeaks.length > 0 ? Math.max(...nativeOsPeaks) : null;
    checkpoints.peak.webcontent_os_peak_bytes =
      wcOsPeaks.length > 0 ? Math.max(...wcOsPeaks) : null;
  }

  const missingCheckpoints = REQUIRED_CHECKPOINTS.filter(
    (name) => checkpoints[name].status !== "available"
  );

  return {
    checkpoints,
    missing_checkpoints: missingCheckpoints,
    all_required_present: missingCheckpoints.length === 0
  };
}

function summarizeDomAndResources(samples, checkpoints) {
  const valid = samples
    .map((s) => normalizeDomAndResources(s?.dom_and_resources))
    .filter((d) => d.status === "available");

  if (valid.length === 0) {
    return {
      status: "unavailable",
      sample_count: 0,
      peak_dom_node_count: null,
      peak_mounted_timeline_rows: null,
      peak_live_listener_count: null,
      peak_live_observer_targets: null,
      peak_image_element_count: null,
      peak_media_element_count: null,
      peak_canvas_element_count: null,
      peak_object_url_count: null,
      peak_js_heap_used_bytes: null,
      idle_5m_dom_node_count: null,
      idle_5m_mounted_timeline_rows: null
    };
  }

  const maxField = (key) => {
    const vals = valid.map((d) => d[key]).filter((v) => v !== null);
    return vals.length > 0 ? Math.max(...vals) : null;
  };

  return {
    status: "available",
    sample_count: valid.length,
    peak_dom_node_count: maxField("dom_node_count"),
    peak_mounted_timeline_rows: maxField("mounted_timeline_rows"),
    peak_live_listener_count: maxField("live_listener_count"),
    peak_live_observer_targets: maxField("live_observer_targets"),
    peak_image_element_count: maxField("image_element_count"),
    peak_media_element_count: maxField("media_element_count"),
    peak_canvas_element_count: maxField("canvas_element_count"),
    peak_object_url_count: maxField("object_url_count"),
    peak_js_heap_used_bytes: maxField("js_heap_used_bytes"),
    idle_5m_dom_node_count: checkpoints?.idle_5m?.dom_and_resources?.dom_node_count ?? null,
    idle_5m_mounted_timeline_rows:
      checkpoints?.idle_5m?.dom_and_resources?.mounted_timeline_rows ?? null
  };
}

function computeOls(points) {
  if (points.length < 2) {
    return { slope_mib_per_hour: null, r_squared: null };
  }
  const n = points.length;
  const meanT = points.reduce((acc, p) => acc + p.t, 0) / n;
  const meanY = points.reduce((acc, p) => acc + p.y, 0) / n;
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
  const rSquared =
    syy > 0 ? roundTo(Math.min(1, Math.max(0, (sxy * sxy) / (sxx * syy))), 4) : null;
  return { slope_mib_per_hour: slopeMibPerHour, r_squared: rSquared };
}

function roundTo(num, decimals) {
  const factor = 10 ** decimals;
  return Math.round(num * factor) / factor;
}

/**
 * Classify a post-warm-up metric series as `plateau`, `sustained_growth`, or
 * `missing_data`. Evaluates growth rate independently of absolute MiB budget
 * so sustained leaks below budget are still flagged (#2503/#2506).
 */
export function classifyTrend(samples = [], accessor, options = {}) {
  const opts = { ...DEFAULT_TREND_OPTIONS, ...options };
  const points = [];

  for (const sample of samples) {
    if (!sample || sample.phase === "warmup" || sample.phase === "single_shot") continue;
    if (!isSampleComplete(sample)) continue;
    const value = accessor(sample);
    if (typeof value === "number" && Number.isFinite(value) && Number.isFinite(sample.elapsed_s)) {
      points.push({ t: sample.elapsed_s, y: value, checkpoint: sample.checkpoint ?? null });
    }
  }

  points.sort((a, b) => a.t - b.t);

  if (points.length < opts.min_samples) {
    return {
      classification: "missing_data",
      reason: `insufficient_samples (${points.length} < ${opts.min_samples})`,
      sample_count: points.length,
      window_seconds: 0,
      ols_mib_per_hour: null,
      r_squared: null,
      endpoint_mib_per_hour: null,
      first_half_mib_per_hour: null,
      second_half_mib_per_hour: null
    };
  }

  const first = points[0];
  const last = points[points.length - 1];
  const windowSeconds = last.t - first.t;
  if (windowSeconds <= 0) {
    return {
      classification: "missing_data",
      reason: "zero_time_span",
      sample_count: points.length,
      window_seconds: 0,
      ols_mib_per_hour: null,
      r_squared: null,
      endpoint_mib_per_hour: null,
      first_half_mib_per_hour: null,
      second_half_mib_per_hour: null
    };
  }

  const ols = computeOls(points);
  const endpointMibPerHour = roundTo(
    ((last.y - first.y) / MIB) / (windowSeconds / SECONDS_PER_HOUR),
    3
  );

  // Split points into two halves (sharing the midpoint when odd) to separate
  // an early one-time ramp that leveled off from sustained ongoing growth.
  const mid = Math.floor(points.length / 2);
  const firstHalfPts = points.slice(0, Math.max(2, mid + 1));
  const secondHalfPts = points.slice(Math.max(0, points.length - Math.max(2, points.length - mid)));
  const firstHalf = computeOls(firstHalfPts).slope_mib_per_hour;
  const secondHalf = computeOls(secondHalfPts).slope_mib_per_hour;

  const threshold = opts.sustained_growth_mib_per_hour;
  const halfThreshold = threshold * opts.second_half_ratio;

  const strongLinearGrowth =
    ols.slope_mib_per_hour !== null &&
    ols.slope_mib_per_hour >= threshold &&
    (ols.r_squared === null || ols.r_squared >= opts.min_r_squared) &&
    (secondHalf === null || secondHalf >= halfThreshold);

  const persistentTwoHalfGrowth =
    ols.slope_mib_per_hour !== null &&
    ols.slope_mib_per_hour >= threshold &&
    firstHalf !== null &&
    secondHalf !== null &&
    firstHalf >= halfThreshold &&
    secondHalf >= threshold &&
    endpointMibPerHour >= threshold * 0.8;

  if (strongLinearGrowth || persistentTwoHalfGrowth) {
    return {
      classification: "sustained_growth",
      reason: `ols=${ols.slope_mib_per_hour} MiB/h (threshold=${threshold} MiB/h, second_half=${secondHalf} MiB/h)`,
      sample_count: points.length,
      window_seconds: windowSeconds,
      ols_mib_per_hour: ols.slope_mib_per_hour,
      r_squared: ols.r_squared,
      endpoint_mib_per_hour: endpointMibPerHour,
      first_half_mib_per_hour: firstHalf,
      second_half_mib_per_hour: secondHalf
    };
  }

  return {
    classification: "plateau",
    reason:
      ols.slope_mib_per_hour !== null && ols.slope_mib_per_hour >= threshold && secondHalf !== null && secondHalf < halfThreshold
        ? `settled_in_second_half (second_half=${secondHalf} MiB/h < ${halfThreshold} MiB/h)`
        : `within_plateau_band (ols=${ols.slope_mib_per_hour} MiB/h < ${threshold} MiB/h)`,
    sample_count: points.length,
    window_seconds: windowSeconds,
    ols_mib_per_hour: ols.slope_mib_per_hour,
    r_squared: ols.r_squared,
    endpoint_mib_per_hour: endpointMibPerHour,
    first_half_mib_per_hour: firstHalf,
    second_half_mib_per_hour: secondHalf
  };
}

/**
 * Evaluate a trace analysis in `observe` (default, non-gating) or `gate` mode.
 */
export function evaluateThresholds(analysis, thresholdProfile = null, options = {}) {
  const mode = options.mode ?? "observe";
  const allowUncalibrated = Boolean(options.allowUncalibrated);
  const failures = [];
  const warnings = [];

  // Data completeness checks apply fail-closed in EVERY mode.
  const runStatus = analysis.metadata?.status;
  if (
    runStatus === "stopped_partial" ||
    runStatus === "interrupted_partial" ||
    runStatus === "failed"
  ) {
    failures.push({
      kind: "missing_data",
      metric: "run_status",
      detail: `run ended with incomplete status=${runStatus}${analysis.metadata?.stop_reason ? ` (${analysis.metadata.stop_reason})` : ""}`
    });
  }
  const counts = analysis.summary?.counts ?? {};
  if ((counts.failed_samples ?? 0) > 0) {
    failures.push({
      kind: "missing_data",
      metric: "samples",
      detail: `${counts.failed_samples} failed sample(s) recorded`
    });
  }
  if ((counts.partial_samples ?? 0) > 0) {
    failures.push({
      kind: "missing_data",
      metric: "samples",
      detail: `${counts.partial_samples} partial sample(s) recorded (${(analysis.summary?.incomplete_role_details ?? []).join("; ") || "incomplete"})`
    });
  }
  if (analysis.checkpoints_summary.missing_checkpoints.length > 0) {
    failures.push({
      kind: "missing_data",
      metric: "checkpoints",
      detail: `missing required checkpoint(s): ${analysis.checkpoints_summary.missing_checkpoints.join(", ")}`
    });
  }
  if (analysis.overall_trend === "missing_data") {
    failures.push({
      kind: "missing_data",
      metric: "overall_footprint_iosurface_once",
      detail: analysis.trends.overall_footprint_iosurface_once.reason
    });
  }

  // Informational comparison against provisional #2503 targets.
  const steadyCkpt =
    analysis.checkpoints.idle_5m.status === "available"
      ? analysis.checkpoints.idle_5m
      : analysis.checkpoints.on_completion;
  const informationalComparison = {
    native_mib: bytesToMiBOrNull(steadyCkpt.native_footprint_bytes),
    native_provisional_target_mib: PROVISIONAL_REFERENCE_TARGETS.native_mib,
    webcontent_mib: bytesToMiBOrNull(steadyCkpt.webcontent_footprint_bytes),
    webcontent_provisional_target_mib: PROVISIONAL_REFERENCE_TARGETS.webcontent_mib,
    gpu_and_networking_mib: bytesToMiBOrNull(steadyCkpt.gpu_and_networking_footprint_bytes),
    gpu_and_networking_provisional_target_mib: PROVISIONAL_REFERENCE_TARGETS.gpu_and_networking_mib,
    overall_mib: bytesToMiBOrNull(steadyCkpt.overall_footprint_bytes),
    overall_provisional_target_mib: PROVISIONAL_REFERENCE_TARGETS.overall_mib,
    overall_growth_mib_per_hour:
      analysis.trends.overall_footprint_iosurface_once.ols_mib_per_hour,
    sustained_growth_provisional_target_mib_per_hour:
      PROVISIONAL_REFERENCE_TARGETS.sustained_growth_mib_per_hour
  };

  if (analysis.overall_trend === "sustained_growth") {
    warnings.push(
      `Sustained post-warmup growth observed (${analysis.trends.overall_footprint_iosurface_once.ols_mib_per_hour} MiB/h); investigate even when below steady-state budget (#2503).`
    );
  }

  if (mode === "observe") {
    const hasMissingData = failures.length > 0;
    return {
      mode: "observe",
      verdict: hasMissingData ? "fail" : "observe_only",
      exit_code: hasMissingData ? 1 : 0,
      failures,
      warnings,
      informational_provisional_comparison: informationalComparison
    };
  }

  if (mode !== "gate") {
    throw new Error(`Unsupported evaluation mode "${mode}" (expected "observe" or "gate")`);
  }

  if (!thresholdProfile || typeof thresholdProfile !== "object") {
    throw new Error(
      "Gate mode requires a calibrated threshold profile (--thresholds=<calibrated.json>)"
    );
  }
  const profileWorkloads = Array.isArray(thresholdProfile.workloads)
    ? thresholdProfile.workloads.filter((w) => typeof w === "string" && w.length > 0)
    : [];

  if (!allowUncalibrated && thresholdProfile.calibrated !== true) {
    throw new Error(
      "Refusing to gate on an uncalibrated threshold profile. Calibrate across repeated runs first (--calibrate) or pass --allow-uncalibrated for synthetic testing."
    );
  }
  if (thresholdProfile.ready_for_gating !== true) {
    throw new Error(
      `Refusing to gate on a calibration profile without ready_for_gating=true (got ${String(thresholdProfile.ready_for_gating)}).`
    );
  }
  if (profileWorkloads.length === 0) {
    throw new Error(
      "Refusing to gate on a calibration profile with no recorded workloads."
    );
  }
  if (!profileWorkloads.includes(analysis.workload)) {
    throw new Error(
      `Refusing to gate workload "${analysis.workload}" against threshold profile calibrated for [${profileWorkloads.join(", ")}].`
    );
  }

  const limits =
    thresholdProfile.thresholds &&
    typeof thresholdProfile.thresholds === "object" &&
    !Array.isArray(thresholdProfile.thresholds)
      ? thresholdProfile.thresholds
      : null;
  if (!limits) {
    throw new Error(
      "Refusing to gate on a threshold profile without a thresholds object."
    );
  }
  const ceilingChecks = [
    ["native_footprint_mib", steadyCkpt.native_footprint_bytes],
    ["webcontent_footprint_mib", steadyCkpt.webcontent_footprint_bytes],
    ["gpu_and_networking_footprint_mib", steadyCkpt.gpu_and_networking_footprint_bytes],
    ["overall_footprint_iosurface_once_mib", steadyCkpt.overall_footprint_bytes]
  ];
  const hasFiniteCeiling = ceilingChecks.some(([key]) => {
    const val = finiteOrNull(limits[key]);
    return val !== null && val > 0;
  });
  if (!hasFiniteCeiling) {
    throw new Error(
      "Refusing to gate on a threshold profile with no finite positive footprint ceiling."
    );
  }
  for (const [key, observedBytes] of ceilingChecks) {
    const limitMiB = finiteOrNull(limits[key]);
    if (limitMiB === null) continue;
    const observedMiB = bytesToMiBOrNull(observedBytes);
    if (observedMiB === null) {
      failures.push({
        kind: "missing_data",
        metric: key,
        detail: `required gated metric ${key} is unavailable`
      });
      continue;
    }
    if (observedMiB > limitMiB) {
      failures.push({
        kind: "ceiling_breach",
        metric: key,
        observed_mib: observedMiB,
        threshold_mib: limitMiB,
        detail: `${key} measured ${observedMiB} MiB > calibrated ceiling ${limitMiB} MiB`
      });
    }
  }

  // Growth check runs independently of absolute ceilings.
  const growthLimit =
    finiteOrNull(limits.sustained_growth_mib_per_hour) ??
    DEFAULT_TREND_OPTIONS.sustained_growth_mib_per_hour;
  for (const seriesKey of [
    "overall_footprint_iosurface_once",
    "native_footprint",
    "webcontent_footprint"
  ]) {
    const trend = analysis.trends[seriesKey];
    if (!trend) continue;
    if (
      trend.classification === "sustained_growth" &&
      trend.ols_mib_per_hour !== null &&
      trend.ols_mib_per_hour >= growthLimit
    ) {
      failures.push({
        kind: "sustained_growth",
        metric: seriesKey,
        observed_mib_per_hour: trend.ols_mib_per_hour,
        threshold_mib_per_hour: growthLimit,
        detail: `${seriesKey} sustained growth ${trend.ols_mib_per_hour} MiB/h >= ${growthLimit} MiB/h`
      });
    }
  }

  return {
    mode: "gate",
    verdict: failures.length === 0 ? "pass" : "fail",
    exit_code: failures.length === 0 ? 0 : 1,
    failures,
    warnings,
    informational_provisional_comparison: informationalComparison
  };
}

function bytesToMiBOrNull(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return null;
  return roundTo(bytes / MIB, 2);
}

/**
 * Analyze a full memory trace record (from live capture or synthetic fixture).
 */
export function analyzeMemoryTrace(record, options = {}) {
  assertPrivateDataFree(record);
  const samples = Array.isArray(record?.samples) ? record.samples : [];
  const protocol = record?.protocol ?? record?.summary?.protocol ?? {
    warmup_seconds: 0,
    active_seconds: 0,
    idle_seconds: 300,
    interval_seconds: 15
  };
  const workload = record?.metadata?.workload ?? record?.workload ?? "smoke";
  const summary = computeRunSummary(samples, {
    warmup_seconds: protocol.warmup_seconds ?? 0,
    idle_seconds: protocol.idle_seconds ?? 300,
    interval_seconds: protocol.interval_seconds ?? 15
  });
  const checkpointExtract = extractCheckpoints(samples, protocol);
  const annotations = extractAnnotations(samples, record?.annotations ?? []);
  const domAndResources = summarizeDomAndResources(samples, checkpointExtract.checkpoints);

  const trendOpts = {
    ...DEFAULT_TREND_OPTIONS,
    ...(options.trendOptions ?? {})
  };
  const trends = {
    overall_footprint_iosurface_once: classifyTrend(
      samples,
      (s) => s.aggregate?.overall?.footprint_bytes ?? null,
      trendOpts
    ),
    native_footprint: classifyTrend(
      samples,
      (s) => s.aggregate?.native?.footprint_bytes ?? null,
      trendOpts
    ),
    webcontent_footprint: classifyTrend(
      samples,
      (s) => s.aggregate?.webcontent?.footprint_bytes ?? null,
      trendOpts
    ),
    webcontent_graphics: classifyTrend(
      samples,
      (s) => s.aggregate?.webcontent?.graphics_total_bytes ?? null,
      trendOpts
    ),
    gpu_and_networking_footprint: classifyTrend(
      samples,
      (s) => s.aggregate?.gpu_and_networking?.footprint_bytes ?? null,
      trendOpts
    )
  };

  const runStatus = record?.metadata?.status;
  const incompleteRunStatus =
    runStatus === "stopped_partial" ||
    runStatus === "interrupted_partial" ||
    runStatus === "failed";

  let overallTrend = trends.overall_footprint_iosurface_once.classification;
  if (
    incompleteRunStatus ||
    summary.counts.failed_samples > 0 ||
    summary.counts.partial_samples > 0 ||
    overallTrend === "missing_data"
  ) {
    overallTrend = "missing_data";
  } else if (
    trends.native_footprint.classification === "sustained_growth" ||
    trends.webcontent_footprint.classification === "sustained_growth"
  ) {
    overallTrend = "sustained_growth";
  }

  const partialAnalysis = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    workload,
    metadata: record?.metadata ?? {},
    protocol,
    summary,
    checkpoints: checkpointExtract.checkpoints,
    checkpoints_summary: {
      all_required_present: checkpointExtract.all_required_present,
      missing_checkpoints: checkpointExtract.missing_checkpoints
    },
    annotations,
    dom_and_resources: domAndResources,
    trends,
    overall_trend: overallTrend
  };

  const evaluation = evaluateThresholds(partialAnalysis, options.thresholds ?? null, {
    mode: options.mode ?? "observe",
    allowUncalibrated: Boolean(options.allowUncalibrated)
  });

  const fullAnalysis = {
    ...partialAnalysis,
    evaluation,
    cleanup_ok: options.cleanupOk !== false
  };
  fullAnalysis.tokens = formatQaTokens(fullAnalysis);
  assertPrivateDataFree(fullAnalysis);
  return fullAnalysis;
}

/**
 * Calibrate threshold ceilings from repeated completed runs before enabling gating.
 */
export function calibrateThresholdsFromRuns(runs, options = {}) {
  const opts = { ...DEFAULT_CALIBRATION_OPTIONS, ...options };
  if (!Array.isArray(runs) || runs.length < opts.min_runs) {
    throw new Error(
      `Calibration requires at least ${opts.min_runs} completed runs (received ${Array.isArray(runs) ? runs.length : 0}).`
    );
  }

  const analyses = runs.map((run, idx) => {
    const analysis = run?.checkpoints && run?.evaluation ? run : analyzeMemoryTrace(run);
    const status = analysis.metadata?.status;
    if (
      status === "stopped_partial" ||
      status === "interrupted_partial" ||
      status === "failed" ||
      analysis.overall_trend === "missing_data" ||
      !analysis.checkpoints_summary.all_required_present ||
      analysis.summary.counts.failed_samples > 0 ||
      analysis.summary.counts.partial_samples > 0
    ) {
      throw new Error(
        `Run #${idx + 1} is incomplete, partial, or missing required checkpoints and cannot be used for calibration.`
      );
    }
    return analysis;
  });

  const workloads = [
    ...new Set(analyses.map((a) => a.workload).filter((w) => typeof w === "string" && w.length > 0))
  ];
  if (workloads.length !== 1) {
    throw new Error(
      `Calibration requires all runs to share a single workload (received: ${workloads.length > 0 ? workloads.join(", ") : "none"}).`
    );
  }

  const metricSpecs = [
    ["native_footprint_mib", (a) => bytesToMiBOrNull(a.checkpoints.idle_5m.native_footprint_bytes)],
    [
      "webcontent_footprint_mib",
      (a) => bytesToMiBOrNull(a.checkpoints.idle_5m.webcontent_footprint_bytes)
    ],
    [
      "gpu_and_networking_footprint_mib",
      (a) => bytesToMiBOrNull(a.checkpoints.idle_5m.gpu_and_networking_footprint_bytes)
    ],
    [
      "overall_footprint_iosurface_once_mib",
      (a) => bytesToMiBOrNull(a.checkpoints.idle_5m.overall_footprint_bytes)
    ]
  ];

  const stats = {};
  const thresholds = {};
  const warnings = [];

  for (const [key, extractor] of metricSpecs) {
    const values = analyses.map(extractor);
    if (values.some((v) => v === null)) {
      throw new Error(`Calibration missing required metric ${key} in one or more runs.`);
    }
    const dist = summarizeDistribution(values);
    stats[key] = dist;
    thresholds[key] = Math.ceil(
      Math.max(dist.p95 * (1 + opts.headroom_ratio), dist.max + opts.min_headroom_mib)
    );
    if (dist.cv !== null && dist.cv > opts.max_cv) {
      warnings.push(
        `High run-to-run variance on ${key} (CV=${dist.cv} > ${opts.max_cv}); stabilize before gating.`
      );
    }
  }

  const growthRates = analyses
    .map((a) => a.trends.overall_footprint_iosurface_once.ols_mib_per_hour)
    .filter((v) => v !== null);
  const growthDist = summarizeDistribution(growthRates);
  stats.overall_growth_mib_per_hour = growthDist;
  const maxPositiveGrowth = Math.max(0, growthDist.max ?? 0);
  thresholds.sustained_growth_mib_per_hour =
    maxPositiveGrowth <= 1
      ? PROVISIONAL_REFERENCE_TARGETS.sustained_growth_mib_per_hour
      : roundTo(
          Math.max(
            PROVISIONAL_REFERENCE_TARGETS.sustained_growth_mib_per_hour,
            maxPositiveGrowth + 2
          ),
          2
        );

  const anySustainedGrowth = analyses.some((a) => a.overall_trend === "sustained_growth");
  if (anySustainedGrowth) {
    warnings.push(
      "One or more calibration runs exhibited sustained_growth; resolve leak before freezing gate thresholds."
    );
  }

  const gitShas = [...new Set(analyses.map((a) => a.metadata?.git_sha ?? "unknown"))];

  const profile = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    calibrated: true,
    ready_for_gating: warnings.length === 0,
    generated_utc: new Date().toISOString(),
    run_count: analyses.length,
    workloads,
    git_shas: gitShas,
    calibration_options: opts,
    stats,
    thresholds,
    warnings,
    provisional_reference_targets: PROVISIONAL_REFERENCE_TARGETS
  };
  assertPrivateDataFree(profile);
  return profile;
}

function summarizeDistribution(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const n = sorted.length;
  const mean = sorted.reduce((acc, v) => acc + v, 0) / n;
  const variance = sorted.reduce((acc, v) => acc + (v - mean) ** 2, 0) / n;
  const stddev = Math.sqrt(variance);
  const cv = mean > 0 ? roundTo(stddev / mean, 4) : 0;
  return {
    count: n,
    min: roundTo(sorted[0], 3),
    median: roundTo(percentile(sorted, 0.5), 3),
    p95: roundTo(percentile(sorted, 0.95), 3),
    max: roundTo(sorted[n - 1], 3),
    mean: roundTo(mean, 3),
    stddev: roundTo(stddev, 3),
    cv
  };
}

function percentile(sorted, q) {
  if (sorted.length === 0) return null;
  if (sorted.length === 1) return sorted[0];
  const idx = (sorted.length - 1) * q;
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return sorted[lo];
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo);
}

/**
 * Emit private-data-free closed QA token lines matching Koushi's QA contracts.
 */
export function formatQaTokens(analysis) {
  const mode = analysis.evaluation?.mode ?? "observe";
  const verdict = analysis.evaluation?.verdict ?? "observe_only";
  const checkpointsToken = analysis.checkpoints_summary?.all_required_present ? "ok" : "incomplete";
  const trendToken = analysis.overall_trend ?? "missing_data";
  const cacheClears = analysis.annotations?.counts?.cache_clear ?? 0;
  const restarts = analysis.annotations?.counts?.process_restart ?? 0;
  const cleanupToken = analysis.cleanup_ok === false ? "fail" : "ok";
  const regressionToken =
    verdict === "pass" ? "ok" : verdict === "observe_only" ? "observe_only" : "fail";

  return assertValidQaTokens(
    [
      `macos_memory_workload=${analysis.workload}`,
      `macos_memory_mode=${mode}`,
      `macos_memory_checkpoints=${checkpointsToken}`,
      `macos_memory_trend=${trendToken}`,
      `macos_memory_annotations=cache_clears:${cacheClears},process_restarts:${restarts}`,
      "macos_memory_privacy=ok",
      `macos_memory_cleanup=${cleanupToken}`,
      `macos_memory_regression=${regressionToken}`
    ].join("\n")
  );
}

function makeSyntheticTick({
  elapsedS,
  phase,
  checkpoint = null,
  nativeMiB,
  webcontentMiB,
  webcontentGraphicsMiB,
  iosurfaceMiB,
  gpuMiB,
  networkingMiB,
  liveHeapMiB,
  emptyLargeReallocMiB,
  nativePid = 1000,
  webcontentPid = 2000,
  gpuPid = 3000,
  networkingPid = 4000,
  includeDomAndResources = true,
  domNodeCount = 850,
  mountedRows = 42,
  partialMissingWebcontent = false
}) {
  const nativeBytes = Math.round(nativeMiB * MIB);
  const wcBytes = Math.round(webcontentMiB * MIB);
  const wcGraphicsBytes = Math.round(webcontentGraphicsMiB * MIB);
  const iosBytes = Math.round(iosurfaceMiB * MIB);
  const gpuBytes = Math.round(gpuMiB * MIB);
  const netBytes = Math.round(networkingMiB * MIB);
  const gpuNetBytes = gpuBytes + netBytes;
  const rawSum = nativeBytes + wcBytes + gpuNetBytes;
  const overlap = Math.min(iosBytes, gpuBytes);
  const overallBytes = rawSum - overlap;

  const baseTimestamp = Date.UTC(2026, 0, 1, 0, 0, 0) + elapsedS * 1000;

  return {
    timestamp_utc: new Date(baseTimestamp).toISOString(),
    elapsed_s: elapsedS,
    phase,
    checkpoint,
    status: partialMissingWebcontent ? "partial" : "available",
    status_detail: partialMissingWebcontent ? "partial (webcontent not attributed)" : "available",
    warnings: partialMissingWebcontent ? ["webcontent: not attributed"] : [],
    dom_and_resources: includeDomAndResources
      ? {
          status: "available",
          dom_node_count: domNodeCount,
          mounted_timeline_rows: mountedRows,
          live_listener_count: 14,
          live_observer_targets: 6,
          image_element_count: 4,
          media_element_count: 1,
          canvas_element_count: 0,
          object_url_count: 2,
          js_heap_used_bytes: Math.round(28 * MIB)
        }
      : { status: "unavailable" },
    aggregate: {
      status: partialMissingWebcontent ? "partial" : "available",
      status_detail: partialMissingWebcontent ? "partial (webcontent not attributed)" : "available",
      incomplete_roles: partialMissingWebcontent ? ["webcontent: not attributed"] : [],
      native: {
        status: "available",
        status_detail: "available",
        process_count: 1,
        measured_process_count: 1,
        pids: [nativePid],
        attributions: ["auto_single_match"],
        footprint_bytes: nativeBytes,
        footprint_peak_bytes: Math.round((nativeMiB + 20) * MIB),
        resident_bytes: Math.round((nativeMiB + 12) * MIB),
        dirty_bytes: Math.round(nativeBytes * 0.8),
        swapped_bytes: Math.round(nativeBytes * 0.2),
        dirty_plus_swapped_bytes: nativeBytes,
        live_heap_bytes: Math.round(liveHeapMiB * MIB),
        live_allocation_count: 185000,
        empty_large_realloc_dirty_bytes: Math.round(emptyLargeReallocMiB * 0.7 * MIB),
        empty_large_realloc_swapped_bytes: Math.round(emptyLargeReallocMiB * 0.3 * MIB),
        empty_large_realloc_dirty_plus_swapped_bytes: Math.round(emptyLargeReallocMiB * MIB),
        all_empty_malloc_dirty_plus_swapped_bytes: Math.round((emptyLargeReallocMiB + 6) * MIB)
      },
      webcontent: partialMissingWebcontent
        ? {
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
            dirty_plus_swapped_bytes: null,
            iosurface_bytes: null,
            other_graphics_bytes: null,
            graphics_total_bytes: null,
            non_graphics_footprint_bytes: null,
            webkit_malloc_bytes: null
          }
        : {
            status: "available",
            status_detail: "available",
            process_count: 1,
            measured_process_count: 1,
            pids: [webcontentPid],
            attributions: ["launchctl_procinfo"],
            footprint_bytes: wcBytes,
            footprint_peak_bytes: Math.round((webcontentMiB + 30) * MIB),
            resident_bytes: Math.round((webcontentMiB + 15) * MIB),
            dirty_bytes: Math.round(wcBytes * 0.85),
            swapped_bytes: Math.round(wcBytes * 0.15),
            dirty_plus_swapped_bytes: wcBytes,
            iosurface_bytes: iosBytes,
            other_graphics_bytes: Math.max(0, wcGraphicsBytes - iosBytes),
            graphics_total_bytes: wcGraphicsBytes,
            non_graphics_footprint_bytes: Math.max(0, wcBytes - wcGraphicsBytes),
            webkit_malloc_bytes: Math.round(45 * MIB)
          },
      gpu: {
        status: "available",
        status_detail: "available",
        process_count: 1,
        measured_process_count: 1,
        pids: [gpuPid],
        attributions: ["launchctl_procinfo"],
        footprint_bytes: gpuBytes,
        footprint_peak_bytes: Math.round((gpuMiB + 8) * MIB),
        resident_bytes: Math.round((gpuMiB + 4) * MIB),
        dirty_bytes: gpuBytes,
        swapped_bytes: 0,
        dirty_plus_swapped_bytes: gpuBytes,
        iosurface_bytes: Math.min(iosBytes, gpuBytes),
        other_graphics_bytes: 0,
        graphics_total_bytes: Math.min(iosBytes, gpuBytes),
        non_graphics_footprint_bytes: Math.max(0, gpuBytes - Math.min(iosBytes, gpuBytes)),
        webkit_malloc_bytes: 0
      },
      networking: {
        status: "available",
        status_detail: "available",
        process_count: 1,
        measured_process_count: 1,
        pids: [networkingPid],
        attributions: ["launchctl_procinfo"],
        footprint_bytes: netBytes,
        footprint_peak_bytes: Math.round((networkingMiB + 4) * MIB),
        resident_bytes: Math.round((networkingMiB + 2) * MIB),
        dirty_bytes: netBytes,
        swapped_bytes: 0,
        dirty_plus_swapped_bytes: netBytes
      },
      gpu_and_networking: {
        status: "available",
        status_detail: "available",
        process_count: 2,
        measured_process_count: 2,
        footprint_bytes: gpuNetBytes,
        non_iosurface_footprint_bytes: Math.max(0, gpuNetBytes - Math.min(iosBytes, gpuBytes)),
        iosurface_bytes: Math.min(iosBytes, gpuBytes)
      },
      overall: partialMissingWebcontent
        ? {
            status: "partial",
            status_detail: "partial (webcontent not attributed)",
            process_count: 3,
            measured_process_count: 3,
            footprint_bytes: null,
            raw_sum_footprint_bytes: null,
            iosurface_charged_once_bytes: null,
            iosurface_overlap_deducted_bytes: null,
            iosurface_dedup_method: "unavailable"
          }
        : {
            status: "available",
            status_detail: "available",
            process_count: 4,
            measured_process_count: 4,
            footprint_bytes: overallBytes,
            raw_sum_footprint_bytes: rawSum,
            iosurface_charged_once_bytes: iosBytes,
            iosurface_overlap_deducted_bytes: overlap,
            iosurface_dedup_method: "footprint_vm_object_dedup"
          }
    }
  };
}

/**
 * Generate deterministic synthetic memory traces to test:
 * - plateau
 * - sustained_growth (stays below provisional 800 MiB budget while growing > 5 MiB/h)
 * - sustained_growth_with_restart
 * - cache_clear_sawtooth (15m cache clears with flat long-term trend)
 * - threshold_breach (flat plateau above calibrated ceiling)
 * - missing_data_partial (unattributed WebContent partial tick)
 * - missing_data_checkpoints (missing idle_5m checkpoint)
 */
export function generateSyntheticTrace(kind, options = {}) {
  const workload = options.workload ?? "smoke";
  const includeDomAndResources = options.includeDomAndResources !== false;
  const offset = finiteOrNull(options.seedOffsetMiB) ?? 0;

  const warmupS = 300;
  const activeS = 300;
  const workloadEndS = warmupS + activeS;
  const protocol = {
    warmup_seconds: warmupS,
    active_seconds: activeS,
    idle_seconds: 1800,
    interval_seconds: 60
  };

  const samples = [];
  const annotations = [];

  if (kind === "cache_clear_sawtooth") {
    // 30-minute post-warmup run with two 15-minute #2479 cache clears and flat net trend.
    samples.push(
      makeSyntheticTick({
        elapsedS: 0,
        phase: "warmup",
        nativeMiB: 130 + offset,
        webcontentMiB: 180 + offset,
        webcontentGraphicsMiB: 75,
        iosurfaceMiB: 30,
        gpuMiB: 35,
        networkingMiB: 20,
        liveHeapMiB: 55,
        emptyLargeReallocMiB: 18,
        includeDomAndResources
      })
    );
    const points = [
      { t: 300, phase: "active", ckpt: "after_warmup", wcBump: 0 },
      { t: 450, phase: "active", ckpt: null, wcBump: 22 },
      { t: 600, phase: "active", ckpt: "on_completion", wcBump: 35 },
      { t: 610, phase: "idle", ckpt: "idle_10s", wcBump: 30 },
      { t: 660, phase: "idle", ckpt: "idle_60s", wcBump: 26 },
      { t: 900, phase: "idle", ckpt: "idle_5m", wcBump: 28 },
      // Cache clear 1 at 900s resets WebContent bump
      { t: 960, phase: "idle", ckpt: null, wcBump: 4 },
      { t: 1200, phase: "idle", ckpt: null, wcBump: 14 },
      { t: 1500, phase: "idle", ckpt: null, wcBump: 24 },
      { t: 1800, phase: "idle", ckpt: null, wcBump: 29 },
      // Cache clear 2 at 1800s resets WebContent bump again
      { t: 1860, phase: "idle", ckpt: null, wcBump: 3 },
      { t: 2100, phase: "idle", ckpt: null, wcBump: 12 },
      { t: 2400, phase: "idle", ckpt: null, wcBump: 18 }
    ];
    for (const pt of points) {
      samples.push(
        makeSyntheticTick({
          elapsedS: pt.t,
          phase: pt.phase,
          checkpoint: pt.ckpt,
          nativeMiB: 140 + offset,
          webcontentMiB: 195 + offset + pt.wcBump,
          webcontentGraphicsMiB: 85 + Math.round(pt.wcBump * 0.4),
          iosurfaceMiB: 30,
          gpuMiB: 40,
          networkingMiB: 20,
          liveHeapMiB: 58,
          emptyLargeReallocMiB: 20,
          includeDomAndResources
        })
      );
    }
    annotations.push(
      {
        kind: "cache_clear",
        elapsed_s: 900,
        timestamp_utc: new Date(Date.UTC(2026, 0, 1, 0, 15, 0)).toISOString(),
        outcome: "completed",
        scope: "WKWebsiteDataTypeMemoryCache",
        observed_delta_bytes: 24 * MIB
      },
      {
        kind: "cache_clear",
        elapsed_s: 1800,
        timestamp_utc: new Date(Date.UTC(2026, 0, 1, 0, 30, 0)).toISOString(),
        outcome: "completed",
        scope: "WKWebsiteDataTypeMemoryCache",
        observed_delta_bytes: 26 * MIB
      }
    );
  } else {
    // Standard timeline: warmup -> after_warmup(300) -> active(420, 540, 600=on_completion) ->
    // idle_10s(610), idle_60s(660), idle_5m(900), plus steady idle ticks through 2400s.
    const schedule = [
      { t: 0, phase: "warmup", ckpt: null },
      { t: 150, phase: "warmup", ckpt: null },
      { t: 300, phase: "active", ckpt: "after_warmup" },
      { t: 420, phase: "active", ckpt: null },
      { t: 540, phase: "active", ckpt: null },
      { t: 600, phase: "active", ckpt: "on_completion" },
      { t: 610, phase: "idle", ckpt: "idle_10s" },
      { t: 660, phase: "idle", ckpt: "idle_60s" },
      { t: 900, phase: "idle", ckpt: "idle_5m" },
      { t: 1200, phase: "idle", ckpt: null },
      { t: 1500, phase: "idle", ckpt: null },
      { t: 1800, phase: "idle", ckpt: null },
      { t: 2100, phase: "idle", ckpt: null },
      { t: 2400, phase: "idle", ckpt: null }
    ];

    for (const pt of schedule) {
      if (kind === "missing_data_checkpoints" && pt.ckpt === "idle_5m") {
        continue;
      }
      const hoursSinceWarmup = Math.max(0, (pt.t - warmupS) / SECONDS_PER_HOUR);
      let nativeMiB = 140 + offset;
      let wcMiB = 200 + offset;
      let wcGraphicsMiB = 90;
      let gpuMiB = 42;
      let netMiB = 18;
      let wcPid = 2000;
      let partialMissingWc = false;

      if (kind === "plateau" || kind === "missing_data_checkpoints") {
        // Transient active peak, then settles back to plateau across idle checkpoints.
        const activeBump =
          pt.t === 540 ? 45 : pt.t === 600 ? 35 : pt.t === 610 ? 22 : pt.t === 660 ? 10 : 0;
        wcMiB += activeBump;
        wcGraphicsMiB += Math.round(activeBump * 0.6);
      } else if (kind === "threshold_breach") {
        // Flat plateau, but well above calibrated & provisional ceilings.
        nativeMiB = 420 + offset;
        wcMiB = 560 + offset;
        wcGraphicsMiB = 240;
        gpuMiB = 70;
        netMiB = 30;
      } else if (kind === "sustained_growth" || kind === "sustained_growth_with_restart") {
        // Sustained +40 MiB/h WebContent + +15 MiB/h native growth, starting low so
        // total stays WELL BELOW the 800 MiB provisional budget!
        nativeMiB = 120 + offset + hoursSinceWarmup * 15;
        wcMiB = 180 + offset + hoursSinceWarmup * 40;
        wcGraphicsMiB = 80 + hoursSinceWarmup * 30;
        if (kind === "sustained_growth_with_restart" && pt.t >= 1500) {
          wcPid = 2099;
        }
      } else if (kind === "missing_data_partial") {
        if (pt.t === 900 || pt.t === 1500) {
          partialMissingWc = true;
        }
      } else {
        throw new Error(`Unknown synthetic trace kind "${kind}"`);
      }

      samples.push(
        makeSyntheticTick({
          elapsedS: pt.t,
          phase: pt.phase,
          checkpoint: pt.ckpt,
          nativeMiB,
          webcontentMiB: wcMiB,
          webcontentGraphicsMiB: wcGraphicsMiB,
          iosurfaceMiB: 28,
          gpuMiB,
          networkingMiB: netMiB,
          liveHeapMiB: 55 + (kind.startsWith("sustained_growth") ? hoursSinceWarmup * 8 : 0),
          emptyLargeReallocMiB: 18,
          webcontentPid: wcPid,
          includeDomAndResources,
          partialMissingWebcontent: partialMissingWc
        })
      );
    }

    annotations.push({
      kind: "cache_clear",
      elapsed_s: 1200,
      timestamp_utc: new Date(Date.UTC(2026, 0, 1, 0, 20, 0)).toISOString(),
      outcome: "completed",
      scope: "WKWebsiteDataTypeMemoryCache",
      observed_delta_bytes: 8 * MIB
    });
  }

  return {
    schema_version: REGRESSION_SCHEMA_VERSION,
    metadata: {
      status: "completed",
      captured_utc: "2026-01-01T00:40:00.000Z",
      git_sha: "synthetic0000",
      app_version: "0.0.0-synthetic",
      os: "synthetic",
      arch: "synthetic",
      os_version: "synthetic",
      workload,
      fixture: `synthetic-${kind}`,
      server: "dummy",
      webkit_memory_cache_clear_15m: "enabled",
      window_size: "1280x820",
      display_scale: 2
    },
    protocol: {
      ...protocol,
      workload_end_seconds: workloadEndS
    },
    annotations,
    samples
  };
}

/**
 * Run the built-in deterministic synthetic trace verification suite covering
 * plateau, cache-clear sawtooth, sustained growth (below budget), process
 * restart annotation, threshold ceiling breach, missing data, and calibration.
 */
export function runSyntheticVerificationSuite() {
  const cases = [];
  const recordCase = (name, passed, detail) => {
    cases.push({ name, passed: Boolean(passed), detail });
  };

  // 1. Calibrate from 3 repeated plateau runs
  const calibrated = calibrateThresholdsFromRuns([
    generateSyntheticTrace("plateau", { seedOffsetMiB: 0 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 3 }),
    generateSyntheticTrace("plateau", { seedOffsetMiB: 6 })
  ]);
  recordCase(
    "calibration_repeated_runs",
    calibrated.calibrated === true && calibrated.ready_for_gating === true && calibrated.run_count === 3,
    `run_count=${calibrated.run_count}, overall_ceiling_mib=${calibrated.thresholds.overall_footprint_iosurface_once_mib}`
  );

  // 2. Plateau passes calibrated gate
  const plateau = analyzeMemoryTrace(generateSyntheticTrace("plateau"), {
    mode: "gate",
    thresholds: calibrated
  });
  recordCase(
    "plateau_passes_gate",
    plateau.overall_trend === "plateau" && plateau.evaluation.verdict === "pass",
    `trend=${plateau.overall_trend}, verdict=${plateau.evaluation.verdict}`
  );

  // 3. Cache-clear sawtooth classified as plateau with annotations
  const sawtooth = analyzeMemoryTrace(generateSyntheticTrace("cache_clear_sawtooth"), {
    mode: "gate",
    thresholds: calibrated
  });
  recordCase(
    "cache_clear_sawtooth_plateau",
    sawtooth.overall_trend === "plateau" &&
      sawtooth.annotations.counts.cache_clear >= 2 &&
      sawtooth.evaluation.verdict === "pass",
    `trend=${sawtooth.overall_trend}, cache_clears=${sawtooth.annotations.counts.cache_clear}`
  );

  // 4. Sustained growth below budget detected and fails gate
  const growth = analyzeMemoryTrace(generateSyntheticTrace("sustained_growth"), {
    mode: "gate",
    thresholds: calibrated
  });
  recordCase(
    "sustained_growth_below_budget_fails_gate",
    growth.overall_trend === "sustained_growth" &&
      growth.checkpoints.idle_5m.overall_footprint_bytes < 800 * MIB &&
      growth.evaluation.verdict === "fail" &&
      growth.evaluation.failures.some((f) => f.kind === "sustained_growth"),
    `trend=${growth.overall_trend}, ols=${growth.trends.overall_footprint_iosurface_once.ols_mib_per_hour} MiB/h`
  );

  // 5. Process restart annotation detected alongside sustained growth
  const growthRestart = analyzeMemoryTrace(generateSyntheticTrace("sustained_growth_with_restart"), {
    mode: "observe"
  });
  recordCase(
    "process_restart_annotated",
    growthRestart.annotations.counts.process_restart >= 1 &&
      growthRestart.annotations.counts.process_restart_by_role.webcontent >= 1,
    `process_restarts=${growthRestart.annotations.counts.process_restart}`
  );

  // 6. Threshold ceiling breach fails gate even on flat plateau
  const breach = analyzeMemoryTrace(generateSyntheticTrace("threshold_breach"), {
    mode: "gate",
    thresholds: calibrated
  });
  recordCase(
    "threshold_ceiling_breach_fails_gate",
    breach.overall_trend === "plateau" &&
      breach.evaluation.verdict === "fail" &&
      breach.evaluation.failures.some((f) => f.kind === "ceiling_breach"),
    `trend=${breach.overall_trend}, failures=${breach.evaluation.failures.length}`
  );

  // 7. Missing data (partial / missing WebContent) fails closed
  const missingPartial = analyzeMemoryTrace(generateSyntheticTrace("missing_data_partial"));
  recordCase(
    "missing_data_partial_fails_closed",
    missingPartial.overall_trend === "missing_data" && missingPartial.evaluation.exit_code === 1,
    `trend=${missingPartial.overall_trend}, exit_code=${missingPartial.evaluation.exit_code}`
  );

  // 8. Missing checkpoint (idle_5m) fails closed
  const missingCkpt = analyzeMemoryTrace(generateSyntheticTrace("missing_data_checkpoints"));
  recordCase(
    "missing_checkpoint_fails_closed",
    missingCkpt.checkpoints_summary.missing_checkpoints.includes("idle_5m") &&
      missingCkpt.evaluation.exit_code === 1,
    `missing=${missingCkpt.checkpoints_summary.missing_checkpoints.join(",")}`
  );

  const ok = cases.every((c) => c.passed);
  const suite = {
    schema_version: REGRESSION_SCHEMA_VERSION,
    ok,
    mode: "synthetic_verify",
    cases,
    tokens: assertValidQaTokens(
      [
        "macos_memory_mode=synthetic_verify",
        `macos_memory_synthetic_cases=${cases.filter((c) => c.passed).length}/${cases.length}`,
        "macos_memory_privacy=ok",
        `macos_memory_synthetic_verify=${ok ? "ok" : "fail"}`
      ].join("\n")
    )
  };
  assertPrivateDataFree(suite);
  return suite;
}

export function formatRegressionMarkdown(analysis) {
  assertPrivateDataFree(analysis);
  const meta = analysis.metadata ?? {};
  const evalRes = analysis.evaluation ?? {};
  const lines = [
    REGRESSION_GENERATED_MD_MARKER,
    "# macOS Desktop Memory Regression Report",
    "",
    `- **Schema version:** ${analysis.schema_version ?? REGRESSION_SCHEMA_VERSION}`,
    `- **Workload:** \`${analysis.workload}\``,
    `- **Mode / Verdict:** \`${evalRes.mode ?? "observe"}\` / \`${evalRes.verdict ?? "observe_only"}\``,
    `- **Overall trend:** \`${analysis.overall_trend}\``,
    `- **Revision:** \`${meta.git_sha ?? "unknown"}\` (version \`${meta.app_version ?? "unknown"}\`)`,
    `- **Platform:** \`${meta.os ?? "unknown"}\` / \`${meta.arch ?? "unknown"}\` (OS \`${meta.os_version ?? "unavailable"}\`)`,
    `- **Fixture / server:** \`${meta.fixture ?? "unknown"}\` / \`${meta.server ?? "unknown"}\``,
    `- **WebKit 15-minute memory cache clear (#2479):** \`${meta.webkit_memory_cache_clear_15m ?? "unknown"}\``,
    `- **Window size / display scale:** \`${meta.window_size ?? "unknown"}\` / \`${meta.display_scale ?? "unavailable"}\``,
    `- **Lifecycle annotations:** cache clears = ${analysis.annotations?.counts?.cache_clear ?? 0}, process restarts = ${analysis.annotations?.counts?.process_restart ?? 0}`,
    `- **DOM & resource telemetry:** \`${analysis.dom_and_resources?.status ?? "unavailable"}\``,
    "",
    "## Checkpoints",
    "",
    "| Checkpoint | Elapsed | Native footprint (RSS) | Native live heap | WebContent footprint (graphics) | GPU + Networking | Overall (IOSurface once) | DOM nodes / rows |",
    "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
  ];

  for (const name of REQUIRED_CHECKPOINTS) {
    const ck = analysis.checkpoints?.[name];
    if (!ck || ck.status !== "available") {
      lines.push(`| \`${name}\` | missing | unavailable | unavailable | unavailable | unavailable | unavailable | unavailable |`);
      continue;
    }
    const nativeCell =
      ck.native_resident_bytes !== null
        ? `${formatBytesMiB(ck.native_footprint_bytes)} (${formatBytesMiB(ck.native_resident_bytes)})`
        : formatBytesMiB(ck.native_footprint_bytes);
    const wcCell =
      ck.webcontent_graphics_bytes !== null
        ? `${formatBytesMiB(ck.webcontent_footprint_bytes)} (${formatBytesMiB(ck.webcontent_graphics_bytes)})`
        : formatBytesMiB(ck.webcontent_footprint_bytes);
    const domCell =
      ck.dom_and_resources?.status === "available"
        ? `${ck.dom_and_resources.dom_node_count ?? "n/a"} / ${ck.dom_and_resources.mounted_timeline_rows ?? "n/a"}`
        : "unavailable";
    lines.push(
      `| \`${name}\` | ${ck.elapsed_s}s | ${nativeCell} | ${formatBytesMiB(ck.native_live_heap_bytes)} | ${wcCell} | ${formatBytesMiB(ck.gpu_and_networking_footprint_bytes)} | ${formatBytesMiB(ck.overall_footprint_bytes)} | ${domCell} |`
    );
  }

  lines.push(
    "",
    "## Trend Classification (Post-Warm-Up)",
    "",
    "| Series | Classification | OLS slope (R²) | 1st half | 2nd half | Endpoint delta |",
    "| --- | --- | ---: | ---: | ---: | ---: |"
  );
  for (const [label, key] of [
    ["Overall (IOSurface once)", "overall_footprint_iosurface_once"],
    ["Native footprint", "native_footprint"],
    ["WebContent footprint", "webcontent_footprint"],
    ["WebContent graphics", "webcontent_graphics"],
    ["GPU + Networking", "gpu_and_networking_footprint"]
  ]) {
    const t = analysis.trends?.[key] ?? {};
    const olsCell =
      t.ols_mib_per_hour !== null && t.ols_mib_per_hour !== undefined
        ? `${formatSlope(t.ols_mib_per_hour)}${t.r_squared !== null && t.r_squared !== undefined ? ` (R²=${t.r_squared.toFixed(2)})` : ""}`
        : "unavailable";
    lines.push(
      `| ${label} | \`${t.classification ?? "missing_data"}\` | ${olsCell} | ${formatSlope(t.first_half_mib_per_hour)} | ${formatSlope(t.second_half_mib_per_hour)} | ${formatSlope(t.endpoint_mib_per_hour)} |`
    );
  }

  if ((analysis.annotations?.items?.length ?? 0) > 0) {
    lines.push("", "## Lifecycle Annotations", "");
    for (const ann of analysis.annotations.items) {
      if (ann.kind === "cache_clear") {
        lines.push(
          `- \`t=${ann.elapsed_s ?? "?"}s\` **cache_clear** (\`${ann.scope}\`, outcome=\`${ann.outcome}\`, delta=${formatBytesMiB(ann.observed_delta_bytes)})`
        );
      } else if (ann.kind === "process_restart") {
        lines.push(
          `- \`t=${ann.elapsed_s ?? "?"}s\` **process_restart** (role=\`${ann.role}\`, pids \`[${ann.previous_pids.join(",")}]\` -> \`[${ann.current_pids.join(",")}]\`)`
        );
      } else {
        lines.push(`- \`t=${ann.elapsed_s ?? "?"}s\` **${ann.kind}**`);
      }
    }
  }

  if ((evalRes.failures?.length ?? 0) > 0) {
    lines.push("", "## Failures", "");
    for (const failure of evalRes.failures) {
      lines.push(`- \`${failure.kind}\` (\`${failure.metric}\`): ${failure.detail}`);
    }
  }

  if ((evalRes.warnings?.length ?? 0) > 0) {
    lines.push("", "## Warnings", "");
    for (const warning of evalRes.warnings) {
      lines.push(`- ${warning}`);
    }
  }

  lines.push("", "## QA Evidence Tokens", "", "```text", analysis.tokens ?? formatQaTokens(analysis), "```", "");
  const md = lines.join("\n");
  assertPrivateDataFree(md);
  return md;
}

export function formatCalibrationMarkdown(profile) {
  assertPrivateDataFree(profile);
  const lines = [
    REGRESSION_GENERATED_MD_MARKER,
    "# macOS Desktop Memory Calibration Profile",
    "",
    `- **Schema version:** ${profile.schema_version}`,
    `- **Runs aggregated:** ${profile.run_count}`,
    `- **Ready for gating:** \`${profile.ready_for_gating}\``,
    `- **Workloads:** ${(profile.workloads ?? []).map((w) => `\`${w}\``).join(", ")}`,
    `- **Git SHAs:** ${(profile.git_shas ?? []).map((s) => `\`${s}\``).join(", ")}`,
    "",
    "| Metric | Cross-run median | Cross-run p95 | Cross-run max | CV | Calibrated ceiling |",
    "| --- | ---: | ---: | ---: | ---: | ---: |"
  ];

  for (const [label, key, unit] of [
    ["Native footprint (idle_5m)", "native_footprint_mib", "MiB"],
    ["WebContent footprint (idle_5m)", "webcontent_footprint_mib", "MiB"],
    ["GPU + Networking (idle_5m)", "gpu_and_networking_footprint_mib", "MiB"],
    ["Overall IOSurface-once (idle_5m)", "overall_footprint_iosurface_once_mib", "MiB"]
  ]) {
    const s = profile.stats?.[key] ?? {};
    const limit = profile.thresholds?.[key];
    lines.push(
      `| ${label} | ${s.median ?? "n/a"} ${unit} | ${s.p95 ?? "n/a"} ${unit} | ${s.max ?? "n/a"} ${unit} | ${s.cv ?? "n/a"} | ${limit ?? "n/a"} ${unit} |`
    );
  }
  const growth = profile.stats?.overall_growth_mib_per_hour ?? {};
  lines.push(
    `| Sustained growth (OLS) | ${growth.median ?? "n/a"} MiB/h | ${growth.p95 ?? "n/a"} MiB/h | ${growth.max ?? "n/a"} MiB/h | ${growth.cv ?? "n/a"} | ${profile.thresholds?.sustained_growth_mib_per_hour ?? "n/a"} MiB/h |`
  );

  if ((profile.warnings?.length ?? 0) > 0) {
    lines.push("", "## Calibration Warnings", "");
    for (const w of profile.warnings) lines.push(`- ${w}`);
  }
  lines.push("");
  const md = lines.join("\n");
  assertPrivateDataFree(md);
  return md;
}

export function formatSyntheticVerificationMarkdown(suite) {
  assertPrivateDataFree(suite);
  const lines = [
    REGRESSION_GENERATED_MD_MARKER,
    "# macOS Memory Regression Synthetic Trace Verification",
    "",
    `- **Status:** \`${suite.ok ? "ok" : "fail"}\``,
    `- **Cases passed:** ${suite.cases.filter((c) => c.passed).length}/${suite.cases.length}`,
    "",
    "| Case | Passed | Detail |",
    "| --- | --- | --- |"
  ];
  for (const c of suite.cases) {
    lines.push(`| \`${c.name}\` | \`${c.passed ? "ok" : "fail"}\` | ${c.detail} |`);
  }
  lines.push("", "## QA Evidence Tokens", "", "```text", suite.tokens, "```", "");
  const md = lines.join("\n");
  assertPrivateDataFree(md);
  return md;
}
