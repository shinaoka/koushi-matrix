use super::*;
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, events::receipt::Receipt, user_id};

fn endpoint(event: &str, timestamp: u32) -> Option<ReceiptEndpoint> {
    Some(ReceiptEndpoint {
        event_id: event.to_owned(),
        receipts: ReadReceiptSnapshot::from([(
            user_id!("@reader:example.org").to_owned(),
            Receipt::new(MilliSecondsSinceUnixEpoch(timestamp.into())),
        )]),
    })
}

#[test]
fn reader_initials_use_the_shared_single_grapheme_rule() {
    // #1055: the Element/Compound rule (#414) shared with the desktop
    // `avatarInitial` helper; keep these cases in sync with
    // apps/desktop/src/app/avatarInitial.test.ts.
    for (label, expected) in [
        ("Current alias", "C"),
        ("Firstname Lastname", "F"),
        ("alice", "A"),
        ("Émile Zola", "É"),
        ("e\u{301}mile", "E\u{301}"),
        ("😀 Smile", "😀"),
        ("👩\u{200d}👩\u{200d}👧 Family", "👩\u{200d}👩\u{200d}👧"),
        ("日本語", "日"),
        ("日a本b", "日"),
        ("علي", "ع"),
        ("@alice:example.invalid", "A"),
        ("#general:example.invalid", "G"),
        ("+community:example.invalid", "C"),
        ("  Padded Name", "P"),
        ("", "?"),
        ("   ", "?"),
    ] {
        assert_eq!(reader_initials(label), expected);
    }
}

#[tokio::test]
async fn source_removal_waits_for_commit_and_invalidates_upgraded_witness() {
    let key = koushi_protocol::TimelineKey::room(
        koushi_protocol::AccountKey("account".into()),
        "!r:example.org",
    );
    let gate = Arc::new(super::super::navigation::TimelineActorGenerationGate::default());
    let generation = gate.activate_after_quiescence(&key).await.generation;
    let index = ReceiptReaderIndex::new(ReadReceiptSnapshot::default());
    let mut raw = RawReceiptWindow {
        total_count: 0,
        start: 0,
        receipts: vec![],
        profiles: vec![],
        owner: None,
        epoch: index.window_epoch(),
    };
    raw.bind_owner(&gate, &serde_json::from_value(serde_json::json!({"key": key, "projection_request_id": {"connection_id":"1", "sequence":"1"}, "generation":"1", "event_id":"$event"})).unwrap(), generation, "");
    let window = raw.into_resolved(koushi_state::CatalogLocale::En);
    let upgraded = window.epoch.upgrade().unwrap();
    let (attempted_tx, attempted_rx) = std::sync::mpsc::channel();
    let (finished_tx, finished_rx) = std::sync::mpsc::channel();
    std::thread::scope(|threads| {
        assert_eq!(
            window.commit_if_current(|| {
                threads.spawn(move || {
                    attempted_tx.send(()).unwrap();
                    drop(index);
                    finished_tx.send(()).unwrap();
                });
                attempted_rx
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .unwrap();
                assert!(matches!(
                    finished_rx.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Empty)
                ));
                42
            }),
            Some(42)
        );
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
    });
    assert!(!upgraded.lock().unwrap().valid);
    assert!(
        window
            .commit_if_current(|| panic!("retired source committed"))
            .is_none()
    );
}

#[tokio::test]
async fn raw_window_does_not_keep_replaced_actor_authority() {
    let key = koushi_protocol::TimelineKey::room(
        koushi_protocol::AccountKey("account".into()),
        "!room:example.org",
    );
    let gate = Arc::new(super::super::navigation::TimelineActorGenerationGate::default());
    let generation = gate.activate_after_quiescence(&key).await.generation;
    let mut window = RawReceiptWindow {
        total_count: 0,
        start: 0,
        receipts: Vec::new(),
        profiles: Vec::new(),
        owner: None,
        epoch: std::sync::Weak::new(),
    };
    let epoch = Arc::new(std::sync::Mutex::new(ReceiptEpoch {
        valid: true,
        revision: Some(1),
    }));
    window.epoch = Arc::downgrade(&epoch);
    window.bind_owner(&gate, &serde_json::from_value(serde_json::json!({"key": key, "projection_request_id": {"connection_id":"1", "sequence":"1"}, "generation":"1", "event_id":"$event"})).unwrap(), generation, "");
    assert!(window.acquire_source().is_some());
    assert_eq!(window.commit_if_current(|| 42), Some(42));
    epoch.lock().unwrap().valid = false;
    assert!(
        window
            .commit_if_current(|| panic!("invalid epoch committed"))
            .is_none()
    );
    epoch.lock().unwrap().valid = true;
    gate.invalidate_and_quiesce(&key).await;
    assert!(window.acquire_source().is_none());
    assert!(
        window
            .commit_if_current(|| panic!("retired actor committed"))
            .is_none()
    );
}

#[test]
fn window_read_rejects_stale_sources_and_missing_events() {
    use koushi_protocol::view::{ReaderWindowLimit, ReceiptSourceRef, TimelineViewSource};
    use koushi_protocol::{
        AccountKey, RequestId, RuntimeConnectionId, TimelineGeneration, TimelineKey,
    };
    let current = TimelineViewSource {
        key: TimelineKey::room(AccountKey("account".into()), "!room:example.org"),
        projection_request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 2,
        },
        generation: TimelineGeneration(3),
    };
    let mut source = ReceiptSourceRef {
        timeline: current.clone(),
        event_id: "$a".into(),
    };
    let mut mirror = ReceiptEndpointMirror::from_entries([endpoint("$a", 1)].into());
    let limit = ReaderWindowLimit::try_from(1).unwrap();
    let window = mirror
        .read_window(&source, &current, 0, limit, None)
        .unwrap();
    assert_eq!(window.total_count, 1);
    assert_eq!(window.receipts.len(), 1);
    source.timeline.generation = TimelineGeneration(2);
    assert!(
        mirror
            .read_window(&source, &current, 0, limit, None)
            .is_none()
    );
    source.timeline = current.clone();
    source.timeline.projection_request_id.sequence += 1;
    assert!(
        mirror
            .read_window(&source, &current, 0, limit, None)
            .is_none()
    );
    source.timeline = current.clone();
    source.timeline.key.kind = koushi_protocol::TimelineKind::Thread {
        room_id: "!room:example.org".into(),
        root_event_id: "$root".into(),
    };
    assert!(
        mirror
            .read_window(&source, &current, 0, limit, None)
            .is_none()
    );
    source.timeline = current.clone();
    source.event_id = "$absent".into();
    assert!(
        mirror
            .read_window(&source, &current, 0, limit, None)
            .is_none()
    );
    source.event_id = "$a".into();
    let _upgraded_old_epoch = window.epoch.upgrade().unwrap();
    mirror.apply_endpoint_batch([VectorDiff::Set {
        index: 0,
        value: Some(ReceiptEndpoint {
            event_id: "$a".into(),
            receipts: ReadReceiptSnapshot::default(),
        }),
    }]);
    assert!(!window.source_is_current());
    let empty = mirror
        .read_window(&source, &current, 0, limit, None)
        .unwrap();
    assert_eq!(empty.total_count, 0);
    assert!(empty.receipts.is_empty());
    assert!(empty.source_is_current());
    let _upgraded_removed_epoch = empty.epoch.upgrade().unwrap();
    mirror.apply_endpoint_batch([VectorDiff::Remove { index: 0 }]);
    assert!(!empty.source_is_current());
    assert!(
        mirror
            .read_window(&source, &current, 0, limit, None)
            .is_none()
    );
}

#[test]
fn repeated_sets_and_remove_reinsert_produce_net_endpoints() {
    let mut mirror =
        ReceiptEndpointMirror::from_entries([endpoint("$a", 1), None, endpoint("$b", 2)].into());
    let changes = mirror.apply_endpoint_batch([
        VectorDiff::Set {
            index: 0,
            value: endpoint("$a", 3),
        },
        VectorDiff::Set {
            index: 0,
            value: endpoint("$a", 4),
        },
        VectorDiff::Remove { index: 2 },
        VectorDiff::PushBack {
            value: endpoint("$b", 5),
        },
        VectorDiff::PushBack {
            value: endpoint("$temporary", 6),
        },
        VectorDiff::PopBack,
    ]);
    assert_eq!(changes.len(), 2);
    let reader = user_id!("@reader:example.org");
    for (event, old, new) in [("$a", 1_u32, 4_u32), ("$b", 2, 5)] {
        let change = &changes[event];
        assert_eq!(
            change.before.as_ref().unwrap().get(reader).unwrap().ts,
            Some(MilliSecondsSinceUnixEpoch(old.into()))
        );
        assert_eq!(
            change.after.as_ref().unwrap().get(reader).unwrap().ts,
            Some(MilliSecondsSinceUnixEpoch(new.into()))
        );
    }
    assert_eq!(mirror.entries.len(), 3);
    assert!(mirror.entries[1].is_none());
    assert!(
        mirror
            .apply_endpoint_batch([VectorDiff::Set {
                index: 0,
                value: endpoint("$a", 4)
            },])
            .is_empty()
    );
    let latest = mirror.entries[0]
        .as_ref()
        .unwrap()
        .receipts
        .get(reader)
        .unwrap();
    let indexed = mirror
        .readers("$a")
        .unwrap()
        .window(0, 1, None)
        .next()
        .unwrap()
        .1;
    assert!(
        std::ptr::eq(latest, indexed),
        "logical no-op still adopts the latest shared endpoint for the next diff"
    );
}

#[test]
fn reset_captures_removed_added_and_surviving_events() {
    let mut mirror =
        ReceiptEndpointMirror::from_entries([endpoint("$a", 1), endpoint("$b", 2)].into());
    let changes = mirror.apply_endpoint_batch([VectorDiff::Reset {
        values: [None, endpoint("$b", 3), endpoint("$c", 4)].into(),
    }]);
    assert_eq!(changes.len(), 3);
    assert!(changes["$a"].before.is_some());
    assert!(changes["$a"].after.is_none());
    assert!(changes["$b"].before.is_some());
    assert!(changes["$b"].after.is_some());
    assert!(changes["$c"].before.is_none());
    assert!(changes["$c"].after.is_some());
    assert_eq!(mirror.entries.len(), 3);
    assert!(mirror.readers("$a").is_none());
    assert_eq!(mirror.readers("$b").unwrap().total(None), 1);
    let removals = mirror.apply_endpoint_batch([
        VectorDiff::PushFront {
            value: endpoint("$temporary", 5),
        },
        VectorDiff::Insert {
            index: 2,
            value: None,
        },
        VectorDiff::Append {
            values: [endpoint("$appended", 6)].into(),
        },
        VectorDiff::PopFront,
        VectorDiff::Truncate { length: 3 },
        VectorDiff::Clear,
    ]);
    assert_eq!(removals.len(), 2);
    assert!(removals["$b"].after.is_none());
    assert!(removals["$c"].after.is_none());
    assert!(mirror.entries.is_empty());
    assert!(mirror.readers.is_empty());
}

fn reader_endpoint(event: &str, readers: &[(&str, u32)]) -> Option<ReceiptEndpoint> {
    Some(ReceiptEndpoint {
        event_id: event.to_owned(),
        receipts: ReadReceiptSnapshot::from_iter(readers.iter().map(|(user, timestamp)| {
            (
                matrix_sdk::ruma::UserId::parse(*user).unwrap(),
                Receipt::new(MilliSecondsSinceUnixEpoch((*timestamp).into())),
            )
        })),
    })
}

fn row_fixture() -> (
    koushi_protocol::view::TimelineViewSource,
    koushi_protocol::view::ReceiptSourceRef,
) {
    use koushi_protocol::view::{ReceiptSourceRef, TimelineViewSource};
    use koushi_protocol::{
        AccountKey, RequestId, RuntimeConnectionId, TimelineGeneration, TimelineKey,
    };
    let current = TimelineViewSource {
        key: TimelineKey::room(AccountKey("account".into()), "!room:example.org"),
        projection_request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 2,
        },
        generation: TimelineGeneration(3),
    };
    let source = ReceiptSourceRef {
        timeline: current.clone(),
        event_id: "$root".into(),
    };
    (current, source)
}

#[test]
fn row_window_epoch_survives_unrelated_changes_and_dies_with_its_endpoints() {
    use koushi_protocol::view::ReaderWindowLimit;
    let (current, source) = row_fixture();
    let limit = ReaderWindowLimit::try_from(16).unwrap();
    let mut mirror = ReceiptEndpointMirror::from_entries(
        [
            reader_endpoint("$root", &[("@a:example.org", 10)]),
            reader_endpoint("$reply", &[("@b:example.org", 20)]),
            reader_endpoint("$other", &[("@c:example.org", 30)]),
        ]
        .into(),
    );
    let window = |mirror: &ReceiptEndpointMirror| {
        mirror
            .read_row_window(
                &source,
                &["$reply".to_owned()],
                &current,
                0,
                limit,
                None,
                &Default::default(),
            )
            .unwrap()
    };
    let open = window(&mirror);
    assert!(open.source_is_current());
    // A new message and another endpoint's change leave the open row alone.
    mirror.apply_endpoint_batch([VectorDiff::PushBack {
        value: reader_endpoint("$new", &[]),
    }]);
    mirror.apply_endpoint_batch([VectorDiff::Set {
        index: 2,
        value: reader_endpoint("$other", &[("@c:example.org", 31)]),
    }]);
    assert!(
        open.source_is_current(),
        "unrelated changes must not kill it"
    );
    // The row's own endpoint, then its partner, retire the window.
    mirror.apply_endpoint_batch([VectorDiff::Set {
        index: 0,
        value: reader_endpoint("$root", &[("@a:example.org", 11)]),
    }]);
    assert!(!open.source_is_current());
    let again = window(&mirror);
    assert!(again.source_is_current());
    mirror.apply_endpoint_batch([VectorDiff::Set {
        index: 1,
        value: reader_endpoint("$reply", &[("@b:example.org", 21)]),
    }]);
    assert!(!again.source_is_current());
}

#[test]
fn row_window_merges_both_endpoints_in_order_and_pages_them() {
    use koushi_protocol::view::ReaderWindowLimit;
    let (current, source) = row_fixture();
    let mirror = ReceiptEndpointMirror::from_entries(
        [
            reader_endpoint("$root", &[("@a:example.org", 10), ("@s:example.org", 50)]),
            reader_endpoint("$reply", &[("@b:example.org", 20), ("@s:example.org", 40)]),
        ]
        .into(),
    );
    let page = |start, limit: u16| {
        let window = mirror
            .read_row_window(
                &source,
                &["$reply".to_owned()],
                &current,
                start,
                ReaderWindowLimit::try_from(limit).unwrap(),
                None,
                &Default::default(),
            )
            .unwrap();
        (
            window.total_count,
            window
                .receipts
                .into_iter()
                .map(|receipt| receipt.user_id)
                .collect::<Vec<_>>(),
        )
    };
    // "@s" appears once, with its newest receipt.
    assert_eq!(
        page(0, 16),
        (
            3,
            vec![
                "@s:example.org".into(),
                "@b:example.org".into(),
                "@a:example.org".into()
            ]
        )
    );
    assert_eq!(page(1, 1), (3, vec!["@b:example.org".into()]));
    assert_eq!(page(2, 5), (3, vec!["@a:example.org".into()]));
}

#[test]
fn row_window_follows_a_partner_that_changes_after_a_new_reply() {
    use koushi_protocol::view::ReaderWindowLimit;
    let (current, source) = row_fixture();
    let limit = ReaderWindowLimit::try_from(16).unwrap();
    let mut mirror = ReceiptEndpointMirror::from_entries(
        [
            reader_endpoint("$root", &[("@a:example.org", 10)]),
            reader_endpoint("$reply", &[("@b:example.org", 20)]),
        ]
        .into(),
    );
    let users = |mirror: &ReceiptEndpointMirror, partner: &str| {
        let window = mirror
            .read_row_window(
                &source,
                &[partner.to_owned()],
                &current,
                0,
                limit,
                None,
                &Default::default(),
            )
            .unwrap();
        (
            window.total_count,
            window
                .receipts
                .iter()
                .map(|receipt| receipt.user_id.clone())
                .collect::<Vec<_>>(),
            window,
        )
    };
    let (_, before, old_window) = users(&mirror, "$reply");
    assert_eq!(before, ["@b:example.org", "@a:example.org"]);
    // A new reply is inserted: no receipt on any existing endpoint changes, the
    // row's partner does. The insertion is itself an endpoint change.
    let changes = mirror.apply_endpoint_batch([VectorDiff::PushBack {
        value: reader_endpoint("$newer", &[("@d:example.org", 40)]),
    }]);
    assert!(changes.contains_key("$newer"));
    assert!(
        old_window.source_is_current(),
        "the old pair is untouched by the insertion"
    );
    let (total, after, new_window) = users(&mirror, "$newer");
    assert_eq!(
        (total, after),
        (2, vec!["@d:example.org".into(), "@a:example.org".into()])
    );
    // The new pair has its own epoch, retired by its own partner only.
    mirror.apply_endpoint_batch([VectorDiff::Set {
        index: 2,
        value: reader_endpoint("$newer", &[("@d:example.org", 41)]),
    }]);
    assert!(!new_window.source_is_current());
    assert!(old_window.source_is_current());
}

/// #2267: a drawn row stands for the run of hidden rows re-keyed onto it, so the
/// reader list it opens is the union of every one of those endpoints, one line
/// per user with that user's newest receipt.
#[test]
fn row_window_unions_a_drawn_row_with_the_hidden_rows_it_stands_for() {
    use koushi_protocol::view::ReaderWindowLimit;
    let (current, source) = row_fixture();
    let mirror = ReceiptEndpointMirror::from_entries(
        [
            reader_endpoint("$root", &[("@a:example.org", 10)]),
            reader_endpoint("$hidden_one", &[("@b:example.org", 20)]),
            reader_endpoint(
                "$hidden_two",
                &[("@b:example.org", 30), ("@c:example.org", 25)],
            ),
        ]
        .into(),
    );
    let window = mirror
        .read_row_window(
            &source,
            &["$hidden_one".to_owned(), "$hidden_two".to_owned()],
            &current,
            0,
            ReaderWindowLimit::try_from(16).unwrap(),
            None,
            &Default::default(),
        )
        .expect("the drawn row's endpoints exist");
    assert_eq!(window.total_count, 3);
    assert_eq!(
        window
            .receipts
            .into_iter()
            .map(|receipt| receipt.user_id)
            .collect::<Vec<_>>(),
        vec!["@b:example.org", "@c:example.org", "@a:example.org"],
        "@b appears once, with the newer receipt from the second hidden row"
    );
}

#[test]
fn read_row_window_omits_ignored_readers() {
    use koushi_protocol::view::ReaderWindowLimit;
    let (current, source) = row_fixture();
    let mirror = ReceiptEndpointMirror::from_entries(
        [
            reader_endpoint("$root", &[("@a:example.org", 10), ("@bad:example.org", 40)]),
            reader_endpoint(
                "$reply",
                &[("@bad:example.org", 50), ("@c:example.org", 30)],
            ),
        ]
        .into(),
    );
    let limit = ReaderWindowLimit::try_from(16).unwrap();
    let ignored = std::collections::BTreeSet::from(["@bad:example.org".to_owned()]);
    for partners in [Vec::new(), vec!["$reply".to_owned()]] {
        let window = mirror
            .read_row_window(&source, &partners, &current, 0, limit, None, &ignored)
            .unwrap();
        assert!(
            window
                .receipts
                .iter()
                .all(|receipt| receipt.user_id != "@bad:example.org")
        );
        assert_eq!(window.total_count, window.receipts.len() as u64);
        assert_eq!(window.total_count, if partners.is_empty() { 1 } else { 2 });
    }
}

fn snapshot(users: &[(&str, u32)]) -> ReadReceiptSnapshot {
    users
        .iter()
        .map(|(user, timestamp)| {
            (
                user.parse().expect("synthetic user id"),
                Receipt::new(MilliSecondsSinceUnixEpoch((*timestamp).into())),
            )
        })
        .collect()
}

fn endpoint_with_users(event: &str, users: &[(&str, u32)]) -> Option<ReceiptEndpoint> {
    Some(ReceiptEndpoint {
        event_id: event.to_owned(),
        receipts: snapshot(users),
    })
}

#[test]
fn compact_summary_reads_only_the_requested_readers_for_one_endpoint() {
    let users = (0..1_000)
        .map(|index| {
            (
                format!("@reader-{index:04}:example.org"),
                2_000 - index as u32,
            )
        })
        .collect::<Vec<_>>();
    let borrowed = users
        .iter()
        .map(|(user, timestamp)| (user.as_str(), *timestamp))
        .collect::<Vec<_>>();
    let mirror =
        ReceiptEndpointMirror::from_entries([endpoint_with_users("$single", &borrowed)].into());
    let _ = take_compact_receipt_work();
    let (readers, total) =
        mirror.compact_row_summary(&["$single".to_owned()], None, &BTreeSet::new(), 3);
    assert_eq!(total, 1_000);
    assert_eq!(
        readers
            .iter()
            .map(|reader| reader.user_id.as_str())
            .collect::<Vec<_>>(),
        [
            "@reader-0000:example.org",
            "@reader-0001:example.org",
            "@reader-0002:example.org"
        ]
    );
    let (visits, full_windows) = take_compact_receipt_work();
    assert_eq!(
        visits, 3,
        "single endpoint must not materialize all readers"
    );
    assert_eq!(full_windows, 0);

    // An ignored reader costs one more visit, and one that never read none.
    let ignored: BTreeSet<String> = [
        "@reader-0001:example.org".to_owned(),
        "@reader-0900:example.org".to_owned(),
        "@absent:example.org".to_owned(),
    ]
    .into();
    let own = user_id!("@reader-0002:example.org");
    let (readers, total) =
        mirror.compact_row_summary(&["$single".to_owned()], Some(own), &ignored, 3);
    assert_eq!(total, 997);
    assert_eq!(
        readers
            .iter()
            .map(|reader| reader.user_id.as_str())
            .collect::<Vec<_>>(),
        [
            "@reader-0000:example.org",
            "@reader-0003:example.org",
            "@reader-0004:example.org"
        ]
    );
    let (visits, full_windows) = take_compact_receipt_work();
    assert_eq!(visits, 4);
    assert_eq!(full_windows, 0);
}

#[test]
fn compact_summary_filters_own_and_ignored_with_stable_ties() {
    let mirror = ReceiptEndpointMirror::from_entries(
        [endpoint_with_users(
            "$single",
            &[
                ("@own:example.org", 50),
                ("@b:example.org", 40),
                ("@a:example.org", 40),
                ("@ignored:example.org", 45),
                ("@c:example.org", 30),
            ],
        )]
        .into(),
    );
    let own = user_id!("@own:example.org");
    let ignored: BTreeSet<String> = ["@ignored:example.org".to_owned()].into();
    let (readers, total) =
        mirror.compact_row_summary(&["$single".to_owned()], Some(own), &ignored, 3);
    assert_eq!(total, 3);
    assert_eq!(
        readers
            .iter()
            .map(|reader| reader.user_id.as_str())
            .collect::<Vec<_>>(),
        ["@a:example.org", "@b:example.org", "@c:example.org"]
    );
}

#[test]
fn compact_summary_merges_hidden_partners_exactly_and_matches_paged_reads() {
    use koushi_protocol::view::{ReaderWindowLimit, ReceiptSourceRef, TimelineViewSource};
    use koushi_protocol::{
        AccountKey, RequestId, RuntimeConnectionId, TimelineGeneration, TimelineKey,
    };
    let mirror = ReceiptEndpointMirror::from_entries(
        [
            endpoint_with_users(
                "$visible",
                &[
                    ("@a:example.org", 10),
                    ("@b:example.org", 20),
                    ("@own:example.org", 99),
                ],
            ),
            endpoint_with_users(
                "$hidden-1",
                &[
                    ("@a:example.org", 30),
                    ("@c:example.org", 25),
                    ("@ignored:example.org", 80),
                ],
            ),
            endpoint_with_users(
                "$hidden-2",
                &[("@a:example.org", 30), ("@d:example.org", 30)],
            ),
        ]
        .into(),
    );
    let own = user_id!("@own:example.org");
    let ignored: BTreeSet<String> = ["@ignored:example.org".to_owned()].into();
    let sources = [
        "$visible".to_owned(),
        "$hidden-1".to_owned(),
        "$hidden-2".to_owned(),
    ];
    let _ = take_compact_receipt_work();
    let (readers, total) = mirror.compact_row_summary(&sources, Some(own), &ignored, 3);
    assert_eq!(total, 4, "own and ignored are excluded, duplicates merged");
    assert_eq!(
        readers
            .iter()
            .map(|reader| (reader.user_id.as_str(), reader.timestamp_ms))
            .collect::<Vec<_>>(),
        [
            ("@a:example.org", Some(30)),
            ("@d:example.org", Some(30)),
            ("@c:example.org", Some(25)),
        ],
        "newest timestamp wins per user, then user id; hidden partner newest @a is kept"
    );
    let (visits, full_windows) = take_compact_receipt_work();
    assert_eq!(
        visits, 7,
        "one pass over the involved endpoints, no repeated scans"
    );
    assert_eq!(full_windows, 0);

    let current = TimelineViewSource {
        key: TimelineKey::room(AccountKey("account".into()), "!room:example.org"),
        projection_request_id: RequestId {
            connection_id: RuntimeConnectionId(1),
            sequence: 1,
        },
        generation: TimelineGeneration(1),
    };
    let source = ReceiptSourceRef {
        timeline: current.clone(),
        event_id: "$visible".into(),
    };
    let limit = ReaderWindowLimit::try_from(2).unwrap();
    let first = mirror
        .read_row_window(
            &source,
            &sources[1..],
            &current,
            0,
            limit,
            Some(own),
            &ignored,
        )
        .expect("row window");
    assert_eq!(first.total_count, 4);
    assert_eq!(
        first
            .receipts
            .iter()
            .map(|receipt| receipt.user_id.as_str())
            .collect::<Vec<_>>(),
        ["@a:example.org", "@d:example.org"]
    );
    let second = mirror
        .read_row_window(
            &source,
            &sources[1..],
            &current,
            2,
            limit,
            Some(own),
            &ignored,
        )
        .expect("second page");
    assert_eq!(
        second
            .receipts
            .iter()
            .map(|receipt| receipt.user_id.as_str())
            .collect::<Vec<_>>(),
        ["@c:example.org", "@b:example.org"]
    );

    let mut mirror = mirror;
    mirror.apply_endpoint_batch([
        VectorDiff::Set {
            index: 0,
            value: endpoint_with_users("$visible", &[("@a:example.org", 10)]),
        },
        VectorDiff::Set {
            index: 1,
            value: endpoint_with_users("$hidden-1", &[]),
        },
        VectorDiff::Set {
            index: 2,
            value: endpoint_with_users("$hidden-2", &[]),
        },
    ]);
    let (readers, total) = mirror.compact_row_summary(&sources, Some(own), &ignored, 3);
    assert_eq!(total, 1);
    assert_eq!(readers[0].user_id, "@a:example.org");
    mirror.apply_endpoint_batch([
        VectorDiff::Remove { index: 2 },
        VectorDiff::Remove { index: 1 },
        VectorDiff::Remove { index: 0 },
    ]);
    let (readers, total) = mirror.compact_row_summary(&sources, Some(own), &ignored, 3);
    assert_eq!(total, 0);
    assert!(readers.is_empty());
}
