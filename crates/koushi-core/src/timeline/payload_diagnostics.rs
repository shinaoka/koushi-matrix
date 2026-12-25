//! Per-room payload counters for the memory baseline of #2701 (item 2, stage 1).
//!
//! One loaded message is held three times: in the SDK event cache's in-memory
//! chunks, in the SDK UI timeline, and in Core's canonical rows. The counters
//! report the three layers of each resident room side by side.
//!
//! Observation only. The manager hands out cheap handles, and the exporter's
//! own future reads the SDK layers, so a slow SDK lock can delay neither the
//! manager nor an actor. Nothing is loaded, evicted or trimmed, and no payload
//! is copied: the cache is visited by reference and the UI timeline shares its
//! rows.

use std::{sync::Arc, time::Duration};

use koushi_sdk::MatrixClientSession;
use matrix_sdk::{Room, cross_process_lock::CrossProcessLockConfig};
use matrix_sdk_ui::Timeline;

use super::manager::TimelineResidencyDiagnostics;
use crate::executor;

/// Budget for the SDK reads of one sample, below the exporter's own reply
/// timeout: a stalled lock costs the payload rows, never the residency counts.
const PAYLOAD_SAMPLE_TIMEOUT: Duration = Duration::from_millis(1_000);

/// Events of one SDK layer and the bytes of event JSON they hold. Heap the
/// layer keeps beside the JSON (parsed content, ids, indexes) is not included.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EventPayload {
    pub events: u64,
    pub json_bytes: u64,
}

impl EventPayload {
    fn add(&mut self, json_bytes: usize) {
        self.events += 1;
        self.json_bytes = self.json_bytes.saturating_add(json_bytes as u64);
    }
}

/// The in-memory chunks of a room in the SDK event cache.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CachedChunksPayload {
    pub chunks: u64,
    pub payload: EventPayload,
}

/// Core's canonical rows of a room. They hold projected text, not event JSON.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoreProjectionPayload {
    /// Rows backed by an event id.
    pub events: u64,
    /// Lower bounds: see `TimelineResidencyDiagnostics`.
    pub struct_bytes: u64,
    pub text_bytes: u64,
}

/// The three payload layers of one resident room. Carries no identifier.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RoomPayloadDiagnostics {
    /// `None` when the read failed, timed out, or could have changed what it
    /// measures: with a store shared between processes, taking the cache lock
    /// may reload the cache.
    pub cached_chunks: Option<CachedChunksPayload>,
    /// `None` when the actor holds no SDK timeline or the read timed out.
    pub sdk_timeline: Option<EventPayload>,
    pub core_projection: CoreProjectionPayload,
}

/// Handles to one resident room, taken by the manager without awaiting.
pub(crate) struct RoomPayloadProbe {
    pub(super) room: Room,
    pub(super) timeline: Option<Arc<Timeline>>,
    pub(super) session: Arc<MatrixClientSession>,
    pub(super) core_projection: CoreProjectionPayload,
}

/// What the manager answers to a residency query: its own counts, and the
/// handles the exporter resolves into per-room payloads.
pub(crate) struct TimelineResidencySample {
    pub(super) diagnostics: TimelineResidencyDiagnostics,
    pub(super) probes: Vec<RoomPayloadProbe>,
}

impl TimelineResidencySample {
    /// Read the SDK layers. Rooms are sampled one after another; those left
    /// when the budget runs out report their Core counts only.
    pub(crate) async fn resolve(self) -> TimelineResidencyDiagnostics {
        let Self {
            mut diagnostics,
            probes,
        } = self;
        let mut rooms = probes
            .iter()
            .map(|probe| RoomPayloadDiagnostics {
                core_projection: probe.core_projection,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let _ = executor::timeout(PAYLOAD_SAMPLE_TIMEOUT, async {
            for (probe, room) in probes.iter().zip(&mut rooms) {
                if let Some(timeline) = &probe.timeline {
                    room.sdk_timeline = Some(sdk_timeline_payload(timeline).await);
                }
                // Boxed: the SDK's cache lookup is a large future, and every
                // caller up to the exporter would hold it by value.
                room.cached_chunks =
                    Box::pin(cached_chunks_payload(&probe.session, &probe.room)).await;
            }
        })
        .await;
        diagnostics.room_payloads = rooms;
        diagnostics
    }
}

async fn sdk_timeline_payload(timeline: &Timeline) -> EventPayload {
    let mut payload = EventPayload::default();
    for item in timeline.items().await.iter() {
        let Some(event) = item.as_event() else {
            continue;
        };
        payload.add(
            [event.original_json(), event.latest_edit_json()]
                .into_iter()
                .flatten()
                .map(|raw| raw.json().get().len())
                .sum(),
        );
    }
    payload
}

async fn cached_chunks_payload(
    session: &MatrixClientSession,
    room: &Room,
) -> Option<CachedChunksPayload> {
    let client = session.client();
    if !matches!(
        client.cross_process_lock_config(),
        CrossProcessLockConfig::SingleProcess
    ) {
        return None;
    }
    let (cache, _drop_handles) = client.event_cache()?.room(room.room_id()).await.ok()?;
    let mut payload = EventPayload::default();
    // The predicate never matches, so it visits every in-memory event.
    cache
        .rfind_map_event_in_memory_by(|event| {
            payload.add(event.raw().json().get().len());
            None::<()>
        })
        .await
        .ok()?;
    Some(CachedChunksPayload {
        // One line per in-memory chunk; the SDK has no per-room chunk count.
        chunks: cache.debug_string().await.len() as u64,
        payload,
    })
}
