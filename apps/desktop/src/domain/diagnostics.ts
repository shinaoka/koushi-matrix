// The desktop package version is the release version: the release version
// check keeps it equal to tauri.conf.json and Cargo.toml (the About menu's
// source), so the renderer can name its build without a new IPC call (#1487).
import { version as koushiVersion } from "../../package.json";
import type { AppStoreDeltaStats } from "./appStore";
import type { CapturedJsError } from "./jsErrorLog";
import type { TimelineTransportStats } from "./timelineTransportStats";
import type { DesktopSnapshot, SearchCrawlerRoomState, SyncState } from "./types";
import {
  qaDomDiagnosticTokens,
  qaSearchCrawlerDiagnosticTokens,
  qaTimelineDiagnosticTokens,
  qaUiLatencyDiagnosticTokens,
  timelineMatchesActiveRoom,
  type QaDomDiagnostics,
  type QaTimelineDiagnostics
} from "./qaTitle";
import type { RightPanelMode } from "./rightPanel";
import type { QaSendSmokeStatus } from "./qaSendSmoke";
import type { UiLatencyDiagnostics } from "./uiLatency";
import type { RendererMemoryDiagnostics } from "./rendererMemoryDiagnostics";
import { avatarImageDiagnostics } from "./avatarImageDiagnostics";

export interface DiagnosticLogEntry {
  timestampMs: number;
  source: string;
  message: string;
}

export interface DiagnosticLogSnapshot {
  entries: DiagnosticLogEntry[];
  droppedEntries: number;
  slidingSync?: SlidingSyncDiagnostics;
  navigation?: { records: readonly unknown[]; evicted_records: number; reset_count: number };
}

export interface SlidingSyncDiagnostics {
  discoveryState:
    | "not_started"
    | "probing"
    | "supported"
    | "unsupported"
    | "unreachable"
    | "invalid_response";
  advertised: boolean;
  discoverySource: "unknown" | "versions";
  lastProbeAgeBucket: "never" | "<1m" | "1-5m" | "5-30m" | "30m-2h" | ">=2h";
  lastHttpStatusClass: "unknown" | "success" | "client_error" | "server_error" | "other";
  requestSchema: "element_x_all_rooms";
  engine: "SyncService";
  sdkSlidingSyncVersion: "unknown" | "none" | "native";
  roomListSharePos: boolean;
  encryptionSharePos: boolean;
  encryptionConnectionProfile: "sdk_default_encryption";
  encryptionExtensionProfile: "e2ee_to_device";
  provisionalEncryptionStarted: boolean;
  provisionalFirstResponseSeen: boolean;
  provisionalStoppedBeforeFirstResponse: boolean;
  provisionalToNormalHandoffBucket:
    | "never"
    | "under100_milliseconds"
    | "under_one_second"
    | "one_second_or_more";
  lifecycle: "stopped" | "starting" | "running" | "reconnecting" | "failed";
  connectivityProven: boolean;
  serverReachable: boolean;
  committedGeneration: number;
  lastSuccessAgeBucket: "never" | "<1m" | "1-5m" | "5-30m" | "30m-2h" | ">=2h";
  consecutiveFailureCount: number;
  lastFailureOrigin: "none" | "room_list" | "encryption" | "supervisor";
  lastFailureKind:
    | "none"
    | "sync_failed_http"
    | "sync_failed_auth"
    | "sync_failed_store"
    | "sync_failed_protocol"
    | "sync_failed_internal";
  lastFailureStage:
    | "none"
    | "room_list_sliding_sync"
    | "room_list_event_cache"
    | "room_list_projection"
    | "encryption_sliding_sync"
    | "encryption_lock"
    | "encryption_client"
    | "supervisor";
  lastFailureVariant:
    | "none"
    | "http"
    | "timeout"
    | "authentication_required"
    | "insufficient_data"
    | "state_store"
    | "event_cache_store"
    | "media_store"
    | "crypto_store"
    | "no_olm_machine"
    | "olm"
    | "megolm"
    | "cross_process_lock"
    | "serialization"
    | "identifier"
    | "url"
    | "io"
    | "wrong_room_state"
    | "concurrent_request_failed"
    | "unknown"
    | "event_cache_room_not_found"
    | "event_cache_storage"
    | "event_cache_lock"
    | "event_cache_client_dropped"
    | "event_cache_state_conflict"
    | "event_cache_linked_chunk"
    | "event_cache_invalid_event"
    | "event_cache_other"
    | "sliding_sync_bad_response"
    | "sliding_sync_response_task_panicked"
    | "sliding_sync_response_task_cancelled"
    | "sliding_sync_upload_task_failed"
    | "sliding_sync_other"
    | "room_list_unknown_list"
    | "room_list_room_not_found"
    | "supervisor"
    | "other";
  lastHttpErrorSource:
    | "none"
    | "transport"
    | "server_response"
    | "response_decode"
    | "request_build"
    | "token_refresh"
    | "cached"
    | "tls"
    | "not_http";
  lastHttpStatus:
    | "none"
    | "bad_request"
    | "unauthorized"
    | "forbidden"
    | "not_found"
    | "rate_limited"
    | "client_error"
    | "server_error"
    | "other";
  lastMatrixErrorKind:
    | "none"
    | "unknown"
    | "bad_json"
    | "invalid_param"
    | "missing_param"
    | "not_json"
    | "not_found"
    | "unauthorized"
    | "missing_token"
    | "unknown_token"
    | "forbidden"
    | "unknown_pos"
    | "unrecognized"
    | "limit_exceeded"
    | "other";
  lastFailureRetryability: "none" | "transient" | "permanent" | "unknown";
  roomListTaskRunning: boolean;
  encryptionTaskRunning: boolean;
  posPresent: boolean;
  directAccountDataSource: "unavailable" | "local_store" | "sliding_sync_event";
  directMappedRoomCount: number;
  directTargetCount: number;
  projectedDmCount: number;
  explicitDmCount: number;
  fallbackDmCount: number;
  directNonDmCount: number;
  directInvalidEntryCount: number;
  directEventWakeCount: number;
  directEventAppliedCount: number;
  directEventStreamRunning: boolean;
}

export const DEFAULT_SLIDING_SYNC_DIAGNOSTICS: SlidingSyncDiagnostics = {
  discoveryState: "not_started",
  advertised: false,
  discoverySource: "unknown",
  lastProbeAgeBucket: "never",
  lastHttpStatusClass: "unknown",
  requestSchema: "element_x_all_rooms",
  engine: "SyncService",
  sdkSlidingSyncVersion: "unknown",
  roomListSharePos: true,
  encryptionSharePos: false,
  encryptionConnectionProfile: "sdk_default_encryption",
  encryptionExtensionProfile: "e2ee_to_device",
  provisionalEncryptionStarted: false,
  provisionalFirstResponseSeen: false,
  provisionalStoppedBeforeFirstResponse: false,
  provisionalToNormalHandoffBucket: "never",
  lifecycle: "stopped",
  connectivityProven: false,
  serverReachable: false,
  committedGeneration: 0,
  lastSuccessAgeBucket: "never",
  consecutiveFailureCount: 0,
  lastFailureOrigin: "none",
  lastFailureKind: "none",
  lastFailureStage: "none",
  lastFailureVariant: "none",
  lastHttpErrorSource: "none",
  lastHttpStatus: "none",
  lastMatrixErrorKind: "none",
  lastFailureRetryability: "none",
  roomListTaskRunning: false,
  encryptionTaskRunning: false,
  posPresent: false,
  directAccountDataSource: "unavailable",
  directMappedRoomCount: 0,
  directTargetCount: 0,
  projectedDmCount: 0,
  explicitDmCount: 0,
  fallbackDmCount: 0,
  directNonDmCount: 0,
  directInvalidEntryCount: 0,
  directEventWakeCount: 0,
  directEventAppliedCount: 0,
  directEventStreamRunning: false
};

export const DEFAULT_DIAGNOSTIC_LOG_LIMIT = 10_000;
export const DEFAULT_DIAGNOSTIC_PREVIEW_LIMIT = 100_000;

export function diagnosticReportPreview(
  report: string,
  limit = DEFAULT_DIAGNOSTIC_PREVIEW_LIMIT
): string {
  const normalizedLimit = Math.max(1, Math.trunc(limit));
  if (report.length <= normalizedLimit) {
    return report;
  }
  const heading = report.split("\n", 1)[0] || "Koushi diagnostics";
  const marker = `\npreview_truncated=true omitted_characters=${report.length - normalizedLimit}\n`;
  return `${heading}${marker}${report.slice(-normalizedLimit)}`;
}

export function schemaMismatchDiagnosticEntry(timestampMs: number): DiagnosticLogEntry {
  return { timestampMs, source: "snapshot", message: "schema_mismatch" };
}

export interface SecurityDiagnostics {
  secureContext: boolean;
  locationProtocol: string;
  locationOrigin: string;
  avatarImageSchemes: Record<string, number>;
  avatarBrokenImages: number;
}

/**
 * Renderer context sampled once when a diagnostic export is requested (#1344).
 * Primitive counts and dimensions only: no URL, DOM text, room id, or account
 * content, and no retained DOM reference.
 */
export interface RendererContextDiagnostics {
  viewportWidth: number;
  viewportHeight: number;
  devicePixelRatio: number;
  visibility: string;
  mountedImages: number;
  mountedTimelineRows: number;
  jsHeapUsedBytes: number | null;
  jsHeapTotalBytes: number | null;
  memoryDetails?: RendererMemoryDiagnostics;
}

export function createDiagnosticLogBuffer(
  limit = DEFAULT_DIAGNOSTIC_LOG_LIMIT
): {
  append(entry: DiagnosticLogEntry): void;
  snapshot(): Pick<DiagnosticLogSnapshot, "entries" | "droppedEntries">;
} {
  const normalizedLimit = Math.max(1, Math.trunc(limit));
  const entries = new Array<DiagnosticLogEntry>(normalizedLimit);
  let start = 0;
  let size = 0;
  let droppedEntries = 0;
  return {
    append(entry) {
      if (size < normalizedLimit) {
        entries[(start + size) % normalizedLimit] = entry;
        size += 1;
        return;
      }
      entries[start] = entry;
      start = (start + 1) % normalizedLimit;
      droppedEntries += 1;
    },
    snapshot() {
      return {
        entries: Array.from({ length: size }, (_, index) => entries[(start + index) % normalizedLimit]),
        droppedEntries
      };
    }
  };
}

export interface DiagnosticReportInput {
  snapshot: DesktopSnapshot;
  panelMode: RightPanelMode;
  sendStatus: QaSendSmokeStatus;
  timelineDiagnostics: QaTimelineDiagnostics;
  domDiagnostics: QaDomDiagnostics;
  uiLatencyDiagnostics: UiLatencyDiagnostics;
  stateDeltaStats?: AppStoreDeltaStats;
  timelineTransportStats?: TimelineTransportStats;
  jsErrors?: readonly CapturedJsError[];
  logEntries?: readonly DiagnosticLogEntry[];
  securityDiagnostics?: SecurityDiagnostics;
  rendererContextDiagnostics?: RendererContextDiagnostics;
  droppedLogEntries?: number;
  slidingSyncDiagnostics?: SlidingSyncDiagnostics;
  navigationDiagnostics?: DiagnosticLogSnapshot["navigation"];
}

export function diagnosticReport({
  snapshot,
  panelMode,
  sendStatus,
  timelineDiagnostics,
  domDiagnostics,
  uiLatencyDiagnostics,
  stateDeltaStats,
  timelineTransportStats,
  jsErrors,
  logEntries = [],
  securityDiagnostics,
  rendererContextDiagnostics,
  droppedLogEntries,
  slidingSyncDiagnostics,
  navigationDiagnostics
}: DiagnosticReportInput): string {
  const crawler = summarizeCrawler(snapshot.state.domain.search_crawler.rooms);
  const roomClassification = summarizeRoomClassification(snapshot);
  const diagnosticLog = formatDiagnosticLog(logEntries);
  const securityDiagnosticLog = formatSecurityDiagnostics(securityDiagnostics);
  const ownAvatar = snapshot.state.domain.profile.own.avatar;
  const avatarImages = avatarImageDiagnostics();
  const lines = [
    "Koushi diagnostics",
    `Koushi version: ${koushiVersion}`,
    `Generated at: ${new Date().toISOString()}`,
    `Session: ${snapshot.state.domain.session.kind}`,
    `Sync: ${syncStateLabel(snapshot.state.domain.sync)}`,
    `Own avatar (renderer snapshot): avatar_present=${Boolean(ownAvatar)} thumbnail=${ownAvatar?.thumbnail.kind ?? "absent"} failure=${ownAvatar?.thumbnail.kind === "failed" ? ownAvatar.thumbnail.failureKind : "none"}`,
    `Avatar image events: loads=${avatarImages.loads} errors=${avatarImages.errors} scope=entity_avatar_hook_page_lifetime_events_not_unique_images_or_own_avatar_only`,
    `Rooms: ${snapshot.state.domain.rooms.length}`,
    `Spaces: ${snapshot.state.domain.spaces.length}`,
    `Room classification: domain_dms=${roomClassification.domainDms} sidebar_dms=${roomClassification.sidebarDms} room_list_items=${roomClassification.roomListItems} room_list_dm_items=${roomClassification.roomListDmItems} active_filter=${roomClassification.activeFilter}`,
    `Active room selected: ${Boolean(snapshot.state.ui.navigation.active_room_id)}`,
    `Timeline room open: ${Boolean(snapshot.state.ui.timeline.room_id)}`,
    `Timeline matches active room: ${timelineMatchesActiveRoom(snapshot)}`,
    `Timeline subscribed: ${snapshot.state.ui.timeline.is_subscribed}`,
    `Timeline visible items: ${timelineDiagnostics.visibleItems}`,
    `Timeline downloaded event items: ${timelineDiagnostics.downloadedItems}`,
    `Timeline backfill: ${timelineDiagnostics.backfill}`,
    `Timeline avatars (item counts, not downloads; pending includes unrequested): mxc=${timelineDiagnostics.avatarMxcItems} ready=${timelineDiagnostics.avatarReadyItems} pending=${timelineDiagnostics.avatarPendingItems} failed=${timelineDiagnostics.avatarFailedItems} missing=${timelineDiagnostics.avatarMissingItems} rendered=${timelineDiagnostics.avatarRenderedImages} broken=${timelineDiagnostics.avatarBrokenImages}`,
    ...(crawler.running + crawler.queued > 0
      ? [
          `Potential UI load: search crawler running=${crawler.running} queued=${crawler.queued}; worker=1`
        ]
      : []),
    ...(uiLatencyDiagnostics.maxFrameGapMs >= 100
      ? [`Potential UI lag: max frame gap ${uiLatencyDiagnostics.maxFrameGapMs} ms`]
      : []),
    `UI frame gap: last=${uiLatencyDiagnostics.lastFrameGapMs}ms avg=${uiLatencyDiagnostics.averageFrameGapMs}ms max=${uiLatencyDiagnostics.maxFrameGapMs}ms longFrames=${uiLatencyDiagnostics.longFrameCount} samples=${uiLatencyDiagnostics.samples}`,
    ...(stateDeltaStats
      ? [
          `State transport: delta_applied=${stateDeltaStats.applied} stale_ignored=${stateDeltaStats.staleIgnored} gap_refresh=${stateDeltaStats.gapRefreshRequested}`
        ]
      : []),
    ...(timelineTransportStats
      ? [
          `Timeline transport: received=${timelineTransportStats.received} key_dropped=${timelineTransportStats.keyMismatchDropped} mismatch_groups=${formatCountGroups(timelineTransportStats.keyMismatchGroups)} initial_applied=${timelineTransportStats.initialItemsApplied} last_initial_items=${timelineTransportStats.lastInitialItemsCount} resync=${timelineTransportStats.resync}`
        ]
      : []),
    `Search crawler running=${crawler.running} queued=${crawler.queued} waiting=${crawler.waiting}: processed=${crawler.processed} indexed=${crawler.indexed}`,
    `Search crawler completed=${crawler.completed} failed=${crawler.failed}`,
    `Right panel: ${panelMode}`,
    `Thread panel: ${threadPanelSummary(snapshot.state.ui.thread)}`,
    `Threads list: ${threadsListSummary(snapshot.state.ui.threads_list)}`,
    `QA send: ${sendStatus}`,
    `Errors: ${snapshot.state.ui.errors.length}`,
    `Latest error code: ${snapshot.state.ui.errors.at(-1)?.code ?? "none"}`,
    ...(jsErrors
      ? [
          `JS errors: ${jsErrors.length}`,
          ...jsErrors
            .slice(-5)
            .map(
              (error) =>
                `[js-error] channel=${error.channel} kind=${error.kind} age_bucket=${error.ageBucket} fingerprint=${error.fingerprint}`
            )
        ]
      : []),
    ...securityDiagnosticLog,
    ...formatSlidingSyncDiagnostics(slidingSyncDiagnostics),
    ...(navigationDiagnostics ? [`Navigation ledger: ${JSON.stringify(navigationDiagnostics)}`] : []),
    `Diagnostic records dropped: ${normalizeDroppedLogEntries(droppedLogEntries)}`,
    ...diagnosticLog,
    // The preview keeps the tail. Keep the bounded memory sample after the log.
    ...formatRendererContextDiagnostics(rendererContextDiagnostics),
    `timeline_matches_active=${timelineMatchesActiveRoom(snapshot)}`,
    ...qaSearchCrawlerDiagnosticTokens(snapshot),
    ...qaTimelineDiagnosticTokens(timelineDiagnostics),
    ...qaDomDiagnosticTokens(domDiagnostics),
    ...qaUiLatencyDiagnosticTokens(uiLatencyDiagnostics),
    ...(stateDeltaStats
      ? [
          `state_delta_applied=${stateDeltaStats.applied}`,
          `state_delta_stale_ignored=${stateDeltaStats.staleIgnored}`,
          `state_delta_gap_refresh=${stateDeltaStats.gapRefreshRequested}`
        ]
      : []),
    ...(timelineTransportStats
      ? [
          `timeline_evt_received=${timelineTransportStats.received}`,
          `timeline_evt_key_dropped=${timelineTransportStats.keyMismatchDropped}`,
          `timeline_evt_key_mismatch_groups=${formatCountGroups(timelineTransportStats.keyMismatchGroups)}`,
          `timeline_initial_applied=${timelineTransportStats.initialItemsApplied}`,
          `timeline_last_initial_items=${timelineTransportStats.lastInitialItemsCount}`,
          `timeline_resync=${timelineTransportStats.resync}`
        ]
      : []),
    ...(jsErrors ? [`js_error_count=${jsErrors.length}`] : [])
  ];
  return lines.join("\n");
}

function formatSlidingSyncDiagnostics(sync: SlidingSyncDiagnostics | undefined): string[] {
  if (!sync) {
    return [];
  }
  return [
    "Sliding Sync:",
    `sliding_sync.discovery_state=${sync.discoveryState}`,
    `sliding_sync.advertised=${sync.advertised}`,
    `sliding_sync.discovery_source=${sync.discoverySource}`,
    `sliding_sync.last_probe_age_bucket=${sync.lastProbeAgeBucket}`,
    `sliding_sync.last_http_status_class=${sync.lastHttpStatusClass}`,
    `sliding_sync.request_schema=${sync.requestSchema}`,
    `sync.engine=${sync.engine}`,
    `sync.sdk_sliding_sync_version=${sync.sdkSlidingSyncVersion}`,
    `sync.room_list_share_pos=${sync.roomListSharePos}`,
    `sync.encryption_share_pos=${sync.encryptionSharePos}`,
    `sync.encryption_connection_profile=${sync.encryptionConnectionProfile}`,
    `sync.encryption_extension_profile=${sync.encryptionExtensionProfile}`,
    `sync.provisional_encryption_started=${sync.provisionalEncryptionStarted}`,
    `sync.provisional_first_response_seen=${sync.provisionalFirstResponseSeen}`,
    `sync.provisional_stopped_before_first_response=${sync.provisionalStoppedBeforeFirstResponse}`,
    `sync.provisional_to_normal_handoff_bucket=${sync.provisionalToNormalHandoffBucket}`,
    `sync.lifecycle=${sync.lifecycle}`,
    `sync.connectivity_proven=${sync.connectivityProven}`,
    `sync.server_reachable=${sync.serverReachable}`,
    `sync.committed_generation=${Math.max(0, Math.trunc(sync.committedGeneration))}`,
    `sync.last_success_age_bucket=${sync.lastSuccessAgeBucket}`,
    `sync.consecutive_failure_count=${Math.max(0, Math.trunc(sync.consecutiveFailureCount))}`,
    `sync.last_failure_origin=${sync.lastFailureOrigin}`,
    `sync.last_failure_kind=${sync.lastFailureKind}`,
    `sync.last_failure_stage=${sync.lastFailureStage}`,
    `sync.last_failure_variant=${sync.lastFailureVariant}`,
    `sync.last_http_error_source=${sync.lastHttpErrorSource}`,
    `sync.last_http_status=${sync.lastHttpStatus}`,
    `sync.last_matrix_error_kind=${sync.lastMatrixErrorKind}`,
    `sync.last_failure_retryability=${sync.lastFailureRetryability}`,
    `sync.room_list_task_running=${sync.roomListTaskRunning}`,
    `sync.encryption_task_running=${sync.encryptionTaskRunning}`,
    `sync.pos_present=${sync.posPresent}`,
    `direct_classification.source=${sync.directAccountDataSource}`,
    `direct_classification.mapped_room_count=${normalizedCount(sync.directMappedRoomCount)}`,
    `direct_classification.target_count=${normalizedCount(sync.directTargetCount)}`,
    `direct_classification.projected_dm_count=${normalizedCount(sync.projectedDmCount)}`,
    `direct_classification.explicit_dm_count=${normalizedCount(sync.explicitDmCount)}`,
    `direct_classification.fallback_dm_count=${normalizedCount(sync.fallbackDmCount)}`,
    `direct_classification.non_dm_count=${normalizedCount(sync.directNonDmCount)}`,
    `direct_classification.invalid_entry_count=${normalizedCount(sync.directInvalidEntryCount)}`,
    `direct_classification.event_wake_count=${normalizedCount(sync.directEventWakeCount)}`,
    `direct_classification.event_applied_count=${normalizedCount(sync.directEventAppliedCount)}`,
    `direct_classification.event_stream_running=${sync.directEventStreamRunning}`
  ];
}

function normalizedCount(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.trunc(value)) : 0;
}

function formatCountGroups(groups: Record<string, number>): string {
  const entries = Object.entries(groups).sort(([left], [right]) => left.localeCompare(right));
  return entries.length === 0
    ? "none"
    : entries.map(([key, count]) => `${safeLogToken(key)}:${normalizedCount(count)}`).join(",");
}

function formatSecurityDiagnostics(security: SecurityDiagnostics | undefined): string[] {
  if (!security) {
    return [];
  }

  return [
    "Security diagnostics:",
    `security.secure_context=${security.secureContext}`,
    `security.location_protocol=${safeLogToken(security.locationProtocol)}`,
    `security.location_origin=${safeDiagnosticOrigin(security.locationOrigin)}`,
    `security.avatar_src_schemes=${formatSchemeCounts(security.avatarImageSchemes)}`,
    `security.avatar_broken_images=${Math.max(0, Math.trunc(security.avatarBrokenImages))}`
  ];
}

function formatRendererContextDiagnostics(
  context: RendererContextDiagnostics | undefined
): string[] {
  if (!context) {
    return [];
  }

  // The JS heap figures cover engine-managed JavaScript only, are reported by
  // the engine itself rather than measured here, and are not WebContent/GPU
  // footprint; they never add to the native process measurements.
  const jsHeapAvailable = context.jsHeapUsedBytes !== null;
  const jsHeapSource = jsHeapAvailable ? "performance_memory" : "unavailable";
  return [
    "Renderer context (sampled when the export was requested):",
    `renderer.viewport_width_px=${normalizedCount(context.viewportWidth)}`,
    `renderer.viewport_height_px=${normalizedCount(context.viewportHeight)}`,
    `renderer.device_pixel_ratio=${normalizedRatio(context.devicePixelRatio)}`,
    `renderer.visibility=${safeLogToken(context.visibility)}`,
    `renderer.mounted_images=${normalizedCount(context.mountedImages)}`,
    `renderer.mounted_timeline_rows=${normalizedCount(context.mountedTimelineRows)}`,
    `renderer.js_heap_source=${jsHeapSource}`,
    `renderer.js_heap_status=${jsHeapAvailable ? "available" : "unavailable"}`,
    `renderer.js_heap_accuracy=${jsHeapAvailable ? "engine_reported_approximate" : "unavailable"}`,
    `renderer.js_heap_used_bytes=${formatOptionalBytes(context.jsHeapUsedBytes)}`,
    `renderer.js_heap_total_bytes=${formatOptionalBytes(context.jsHeapTotalBytes)}`,
    "renderer.js_heap_scope=javascript_heap_only_excludes_webkit_gpu_and_native",
    ...formatRendererMemoryDetails(context.memoryDetails)
  ];
}

function formatRendererMemoryDetails(details: RendererMemoryDiagnostics | undefined): string[] {
  if (!details) return [];
  return [
    `renderer.dom_nodes=${normalizedCount(details.domNodes)}`,
    `renderer.dom_elements=${normalizedCount(details.domElements)}`,
    `renderer.dom_text_utf16_bytes_estimate=${normalizedCount(details.domTextUtf16BytesEstimate)}`,
    "renderer.dom_scope=attached_document_excludes_detached_nodes_and_shadow_roots",
    `renderer.image_natural_rgba_bytes_estimate=${normalizedCount(details.imageNaturalRgbaBytesEstimate)}`,
    `renderer.unique_image_natural_rgba_bytes_estimate=${normalizedCount(details.uniqueImageNaturalRgbaBytesEstimate)}`,
    `renderer.unique_image_sources=${normalizedCount(details.uniqueImageSources)}`,
    `renderer.images_with_natural_size=${normalizedCount(details.imagesWithNaturalSize)}`,
    `renderer.pending_images=${normalizedCount(details.pendingImages)}`,
    `renderer.broken_images=${normalizedCount(details.brokenImages)}`,
    "renderer.image_memory_scope=document_images_natural_size_rgba8_reference_not_measured_decoded_memory",
    `renderer.canvases=${normalizedCount(details.canvases)}`,
    `renderer.canvas_rgba_bytes_estimate=${normalizedCount(details.canvasRgbaBytesEstimate)}`,
    "renderer.canvas_memory_scope=backing_dimensions_rgba8_reference_not_measured_gpu_memory",
    `renderer.object_urls=${normalizedCount(details.objectUrls)}`,
    `renderer.object_url_blob_bytes=${normalizedCount(details.objectUrlBlobBytes)}`,
    "renderer.object_url_scope=logical_blob_sizes_not_resident_memory",
    `renderer.timeline_store_keys=${formatOptionalBytes(details.timelineStoreKeys)}`,
    `renderer.timeline_store_items=${formatOptionalBytes(details.timelineStoreItems)}`,
    `renderer.timeline_store_text_utf16_bytes_estimate=${formatOptionalBytes(details.timelineStoreTextUtf16BytesEstimate)}`,
    "renderer.timeline_store_scope=renderer_store_only",
    "renderer.text_memory_scope=per_reference_utf16_representation_not_unique_heap",
    "renderer.webkit_process_footprint_bytes=unavailable",
    "renderer.gpu_memory_bytes=unavailable",
    "renderer.scroller_scope=recent_dom_lifetimes_not_native_buffers",
    ...details.scrollers.map((s) => [
      "renderer.scroller", `id=${normalizedCount(s.id)}`, `mounted_ms=${normalizedCount(s.mountedMs)}`,
      `unmounted_ms=${s.unmountedMs === null ? "active" : normalizedCount(s.unmountedMs)}`,
      `state=${safeLogToken(s.state)}`, `width=${normalizedCount(s.width)}`, `height=${normalizedCount(s.height)}`,
      `max_scroll_height=${normalizedCount(s.maxScrollHeight)}`, `scroll_events=${normalizedCount(s.scrollEvents)}`,
      `last_scroll_ms=${s.lastScrollMs === null ? "none" : normalizedCount(s.lastScrollMs)}`,
      `resizes=${normalizedCount(s.resizes)}`, `hides=${normalizedCount(s.hides)}`
    ].join(" "))
  ];
}

function formatOptionalBytes(value: number | null): string {
  return value === null ? "unavailable" : String(normalizedCount(value));
}

function normalizedRatio(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 0;
}

function normalizeDroppedLogEntries(value: number | undefined): number {
  return Number.isFinite(value) ? Math.max(0, Math.trunc(value ?? 0)) : 0;
}

function threadPanelSummary(thread: DiagnosticReportInput["snapshot"]["state"]["ui"]["thread"]): string {
  if (thread.kind === "failed") {
    return `failed kind=${thread.failure_kind}`;
  }
  if (thread.kind !== "open") {
    return thread.kind;
  }
  return `open subscribed=${Boolean(thread.is_subscribed)}`;
}

function threadsListSummary(
  threadsList: DiagnosticReportInput["snapshot"]["state"]["ui"]["threads_list"]
): string {
  if (threadsList.kind !== "open") {
    return threadsList.kind;
  }
  return `open items=${threadsList.items.length} paginating=${threadsList.is_paginating} end=${threadsList.end_reached}`;
}

function summarizeRoomClassification(snapshot: DesktopSnapshot) {
  const dmRoomIds = new Set(
    snapshot.state.domain.rooms.filter((room) => room.is_dm).map((room) => room.room_id)
  );
  const roomListItems = snapshot.state.ui.room_list.items;
  return {
    domainDms: dmRoomIds.size,
    sidebarDms: snapshot.sidebar.global_dms.length,
    roomListItems: roomListItems?.length ?? 0,
    roomListDmItems:
      roomListItems?.filter(
        (item) =>
          (item.kind === "room" && dmRoomIds.has(item.room_id)) ||
          (item.kind === "invite" &&
            snapshot.state.domain.invites.some(
              (invite) => invite.room_id === item.room_id && invite.is_dm
            ))
      ).length ?? 0,
    activeFilter: safeLogToken(snapshot.state.ui.room_list.active_filter.kind)
  };
}

function formatDiagnosticLog(entries: readonly DiagnosticLogEntry[]): string[] {
  if (entries.length === 0) {
    return [];
  }
  return [
    "Diagnostic log:",
    ...[...entries]
      .sort((left, right) => left.timestampMs - right.timestampMs)
      .map((entry) => {
        const timestamp = new Date(entry.timestampMs);
        const timestampText = Number.isFinite(timestamp.getTime())
          ? timestamp.toISOString()
          : "invalid-time";
        return `[${timestampText}] ${safeLogToken(entry.source)} ${safeDiagnosticMessage(entry.message)}`;
      })
  ];
}

function safeLogToken(value: string): string {
  return value.replace(/[^a-z0-9_.:-]+/gi, "_").slice(0, 48) || "log";
}

function safeDiagnosticMessage(value: string): string {
  return value
    .replace(/![^\s]+/g, "<room>")
    .replace(/@[^\s]+/g, "<user>")
    .replace(/\$[^\s]+/g, "<event>");
}

function safeDiagnosticOrigin(value: string): string {
  try {
    const url = new URL(value);
    return `${safeLogToken(url.protocol)}//${safeLogToken(url.host)}`;
  } catch {
    return safeLogToken(value);
  }
}

function formatSchemeCounts(counts: Record<string, number>): string {
  const entries = Object.entries(counts)
    .map(([scheme, count]) => [safeLogToken(scheme), Math.max(0, Math.trunc(count))] as const)
    .filter(([, count]) => count > 0)
    .sort(([left], [right]) => left.localeCompare(right));
  return entries.length > 0
    ? entries.map(([scheme, count]) => `${scheme}:${count}`).join(",")
    : "none";
}

function summarizeCrawler(rooms: Record<string, SearchCrawlerRoomState>) {
  return Object.values(rooms).reduce(
    (summary, roomState) => {
      if (roomState.kind === "running") {
        summary.running += 1;
        summary.processed += roomState.processed;
        summary.indexed += roomState.indexed;
      } else if (roomState.kind === "queued") {
        summary.queued += 1;
      } else if (roomState.kind === "waitingForLiveSearch") {
        summary.waiting += 1;
        summary.processed += roomState.processed;
      } else if (roomState.kind === "completed") {
        summary.completed += 1;
        summary.indexed += roomState.indexed;
      } else if (roomState.kind === "failed") {
        summary.failed += 1;
      }
      return summary;
    },
    { running: 0, queued: 0, waiting: 0, completed: 0, failed: 0, processed: 0, indexed: 0 }
  );
}

function syncStateLabel(sync: SyncState): string {
  if (typeof sync === "string") {
    return sync;
  }
  if ("failed" in sync) {
    return "failed";
  }
  return "reconnecting";
}
