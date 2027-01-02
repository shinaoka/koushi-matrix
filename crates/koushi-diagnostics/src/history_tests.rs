use super::*;
use std::collections::HashSet;

#[test]
fn origins_and_metrics_are_closed_and_unique() {
    let origins = HistoryOrigin::ALL
        .into_iter()
        .map(HistoryOrigin::token)
        .collect::<HashSet<_>>();
    assert_eq!(origins.len(), HistoryOrigin::ALL.len());
    let metrics = HistoryMetric::ALL
        .into_iter()
        .map(HistoryMetric::token)
        .collect::<HashSet<_>>();
    assert_eq!(metrics.len(), HistoryMetric::ALL.len());
    for (index, origin) in HistoryOrigin::ALL.into_iter().enumerate() {
        assert_eq!(origin.index(), index);
    }
    for (index, metric) in HistoryMetric::ALL.into_iter().enumerate() {
        assert_eq!(metric.index(), index);
    }
}

#[test]
fn ledger_aggregates_by_origin_and_exports_only_nonzero_metrics() {
    let ledger = HistoryCounterLedger::new();
    ledger.record_work(
        HistoryOrigin::Crawler,
        HistoryWorkSample {
            statement_work: 3,
            metadata_rows: 2,
            chain_hops: 4,
            lock_wait_micros: 11,
            elapsed_micros: 250,
            ..HistoryWorkSample::default()
        },
    );
    ledger.record_store_read(
        HistoryOrigin::Crawler,
        HistoryStoreRead {
            operation: HistoryStoreOperation::Tail,
            nested: false,
            body_opens: 1,
            rows: 7,
            bytes: 1_024,
            repeated_chunks: 1,
            changed_chunks: 0,
            elapsed_micros: 20,
        },
    );
    assert_eq!(
        ledger.value(HistoryOrigin::Crawler, HistoryMetric::StoreTailReads),
        1
    );
    assert_eq!(
        ledger.value(HistoryOrigin::Crawler, HistoryMetric::StoreRepeatedChunks),
        1
    );
    ledger.increment(HistoryOrigin::Crawler, HistoryMetric::CrawlerAttempts);
    ledger.increment(HistoryOrigin::Pagination, HistoryMetric::ElapsedMicros);

    let snapshot = ledger.snapshot();
    assert_eq!(snapshot.len(), 2);
    let crawler = snapshot
        .iter()
        .find(|(origin, _)| *origin == HistoryOrigin::Crawler)
        .expect("crawler row");
    assert!(
        crawler
            .1
            .iter()
            .any(|(metric, value)| { *metric == HistoryMetric::SqliteRows && *value == 7 })
    );
    assert!(
        crawler
            .1
            .iter()
            .any(|(metric, value)| { *metric == HistoryMetric::CrawlerAttempts && *value == 1 })
    );
    assert!(
        !crawler
            .1
            .iter()
            .any(|(metric, _)| { *metric == HistoryMetric::CrawlerCommits })
    );
    let pagination = snapshot
        .iter()
        .find(|(origin, _)| *origin == HistoryOrigin::Pagination)
        .expect("pagination row");
    assert_eq!(pagination.1.len(), 1);
    ledger.reset();
    assert!(ledger.snapshot().is_empty());
}

#[test]
fn global_export_is_bounded_private_free_and_uses_existing_snapshot() {
    let _guard = test_support::lock();
    reset_history_metrics();
    record_history_metric(HistoryOrigin::GapRepair, HistoryMetric::SqliteRows, 3);
    record_history_metric(HistoryOrigin::GapRepair, HistoryMetric::ElapsedMicros, 42);
    increment_history_metric(
        HistoryOrigin::LateDecryption,
        HistoryMetric::LateDecryptionSdkIndexEvents,
    );

    let snapshot = snapshot();
    let history = snapshot
        .records
        .iter()
        .filter(|record| record.event.source == "core.history_origin")
        .collect::<Vec<_>>();
    assert_eq!(history.len(), 2);
    assert!(history.len() <= HistoryOrigin::ALL.len());
    assert!(history.iter().any(|record| {
        record.event.fields.iter().any(|field| {
            field.key == "origin" && field.value == DiagnosticValue::Token("gap_repair")
        }) && record
            .event
            .fields
            .iter()
            .any(|field| field.key == "sqlite_rows" && field.value == DiagnosticValue::Count(3))
    }));
    let rendered = format!("{history:?}");
    for forbidden in ["!", "@", "$", "/", "room_id", "event_id", "fingerprint"] {
        assert!(
            !rendered.contains(forbidden),
            "{forbidden} leaked into history diagnostics: {rendered}"
        );
    }
    reset_history_metrics();
}
