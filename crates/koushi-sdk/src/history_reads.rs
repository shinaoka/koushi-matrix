//! Attribution of reads of the persisted history (#2918).
//!
//! The SDK's event store counts each read once, for the innermost origin of the
//! task that asked for it. This module names Koushi's origins to the SDK, and
//! feeds what the store reports into the fixed history ledger.

use std::{future::Future, sync::Once, time::Instant};

use koushi_diagnostics::{
    HistoryMetric, HistoryOrigin, HistoryStoreOperation, HistoryStoreRead, HistoryWorkSample,
    record_history_metric, record_history_store_read, record_history_work,
};
use matrix_sdk_base::event_cache::store::read_attribution::{
    PersistedReadOperation, PersistedReadOrigin, PersistedReadRecord, set_persisted_read_observer,
    with_read_origin,
};

pub(crate) fn persisted_read_origin(origin: HistoryOrigin) -> PersistedReadOrigin {
    match origin {
        HistoryOrigin::Pagination => PersistedReadOrigin::Pagination,
        HistoryOrigin::GapRepair => PersistedReadOrigin::GapRepair,
        HistoryOrigin::Hydration => PersistedReadOrigin::Hydration,
        HistoryOrigin::Sync => PersistedReadOrigin::Sync,
        HistoryOrigin::Crawler => PersistedReadOrigin::Crawler,
        HistoryOrigin::LiveIndexing => PersistedReadOrigin::LiveIndexing,
        HistoryOrigin::Maintenance => PersistedReadOrigin::Maintenance,
        HistoryOrigin::Receipts => PersistedReadOrigin::Receipts,
        HistoryOrigin::LateDecryption => PersistedReadOrigin::LateDecryption,
        HistoryOrigin::RoomProjection => PersistedReadOrigin::RoomProjection,
        HistoryOrigin::LatestEvent => PersistedReadOrigin::LatestEvent,
        HistoryOrigin::Unknown => PersistedReadOrigin::Unknown,
    }
}

fn history_origin(origin: PersistedReadOrigin) -> HistoryOrigin {
    HistoryOrigin::ALL
        .into_iter()
        .find(|candidate| persisted_read_origin(*candidate) == origin)
        .unwrap_or(HistoryOrigin::Unknown)
}

fn store_operation(operation: PersistedReadOperation) -> HistoryStoreOperation {
    match operation {
        PersistedReadOperation::TailChunk => HistoryStoreOperation::Tail,
        PersistedReadOperation::PreviousChunk => HistoryStoreOperation::Previous,
        PersistedReadOperation::PartialChunk => HistoryStoreOperation::Partial,
        PersistedReadOperation::AllChunks => HistoryStoreOperation::AllChunks,
        PersistedReadOperation::Topology => HistoryStoreOperation::Topology,
        PersistedReadOperation::Event => HistoryStoreOperation::Point,
        PersistedReadOperation::Relations => HistoryStoreOperation::Relations,
        PersistedReadOperation::RoomEvents => HistoryStoreOperation::RoomEvents,
        PersistedReadOperation::SearchBacklog => HistoryStoreOperation::SearchBacklog,
        PersistedReadOperation::Metadata => HistoryStoreOperation::Metadata,
    }
}

fn record_persisted_read(record: &PersistedReadRecord) {
    record_history_store_read(
        history_origin(record.context.origin),
        HistoryStoreRead {
            operation: store_operation(record.operation),
            nested: record.context.caller.is_some(),
            body_opens: record.work.body_opens,
            rows: record.work.rows,
            bytes: record.work.bytes,
            repeated_chunks: record.work.repeated_chunks,
            changed_chunks: record.work.changed_chunks,
            elapsed_micros: micros(record.work.elapsed),
        },
    );
}

/// Feed the reads of every event store of this process into the ledger.
pub(crate) fn observe_persisted_reads() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| set_persisted_read_observer(record_persisted_read));
}

/// Count the persisted reads of `future` for `origin`.
///
/// The future is boxed: those that read history are large, and a wrapper would
/// add their size to every caller's (#1554).
pub fn attribute_history_reads<F: Future>(
    origin: HistoryOrigin,
    future: F,
) -> impl Future<Output = F::Output> {
    observe_persisted_reads();
    with_read_origin(persisted_read_origin(origin), Box::pin(future))
}

/// [`attribute_history_reads`], and record how long `future` took and how many
/// events it gave.
pub fn measure_history_reads<F: Future>(
    origin: HistoryOrigin,
    future: F,
    event_rows: impl FnOnce(&F::Output) -> u64,
) -> impl Future<Output = F::Output> {
    let future = attribute_history_reads(origin, future);
    async move {
        let started = Instant::now();
        let output = future.await;
        record_history_work(
            origin,
            HistoryWorkSample {
                elapsed_micros: micros(started.elapsed()),
                ..HistoryWorkSample::default()
            },
        );
        record_history_metric(origin, HistoryMetric::EventCacheRows, event_rows(&output));
        output
    }
}

pub(crate) fn micros(duration: std::time::Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_origin_of_the_sdk_has_its_own_row() {
        for origin in PersistedReadOrigin::ALL {
            assert_eq!(persisted_read_origin(history_origin(origin)), origin);
        }
        assert_eq!(PersistedReadOrigin::COUNT, HistoryOrigin::ALL.len());
    }
}
