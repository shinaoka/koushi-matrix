use super::*;
use koushi_protocol::event::CoreEvent;
use koushi_protocol::state_update::StateDelta;
use koushi_state::shared_counters::{
    deep_clones, delta_entries_visited, draft_clones, draft_entries_visited,
    reset as reset_state_copy_counters,
};
use koushi_state::{
    RoomListFilter, RoomListSort, RoomLiveSignals, RoomTagInfo, RoomTags, ThreadRootAttention,
    compute_room_list_projection,
};
use std::collections::HashMap;

const ROOM_COUNT: usize = 180;
const THREAD_COUNT: usize = 180;

fn fixture_room(index: usize) -> RoomSummary {
    RoomSummary {
        display_name_placeholder: None,
        display_label_placeholder: None,
        room_id: format!("!room-{index}:example.invalid"),
        display_name: format!("Synthetic room {index}"),
        display_label: format!("Synthetic room {index}"),
        original_display_label: format!("Synthetic room {index}"),
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count: u64::from((index % 4) as u32),
        notification_count: 0,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(index as u64),
        conversation_activity: None,
        latest_event: None,
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 2,
    }
}

fn thread_attention(index: usize) -> ThreadRootAttention {
    ThreadRootAttention {
        unread: (index % 3) as u32 + 1,
        highlight: 0,
    }
}

fn root_id(index: usize) -> String {
    format!("$root-{index}:example.invalid")
}

fn drain_deltas(events: &mut broadcast::Receiver<CoreEvent>) -> Vec<StateDelta> {
    let mut deltas = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::StateDelta(delta) = event {
            deltas.push(delta);
        }
    }
    deltas
}

async fn commit(
    actor: &mut AppActor,
    events: &mut broadcast::Receiver<CoreEvent>,
    actions: Vec<AppAction>,
) -> Vec<StateDelta> {
    actor
        .commit_action_batch(actions, ActionBatchOrigin::TestInjected)
        .await;
    drain_deltas(events)
}

fn fixture_state() -> AppState {
    let session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@synthetic:example.invalid".to_owned(),
        device_id: "SYNTHETIC".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let rooms: Vec<RoomSummary> = (0..ROOM_COUNT).map(fixture_room).collect();
    let mut state = AppState {
        session: SessionState::Ready(session),
        room_list: compute_room_list_projection(
            RoomListFilter::Rooms,
            RoomListSort::Activity,
            None,
            &[],
            &rooms,
            &HashMap::new(),
            &[],
        ),
        ..AppState::default()
    };
    state.rooms = rooms.into();
    for index in 0..THREAD_COUNT {
        let room_id = format!("!room-{index}:example.invalid");
        let root = root_id(index);
        state
            .thread_unread
            .insert((room_id.clone(), root.clone()), thread_attention(index));
        state.thread_root_projections.observe(
            room_id.clone(),
            root,
            format!("$activity-{index}:example.invalid"),
            Some(index as u64),
        );
        state
            .live_signals
            .rooms
            .insert(room_id, RoomLiveSignals::default());
    }
    state.thread_unread.compact();
    state.thread_root_projections.compact();
    state.live_signals.rooms.compact();
    for index in 0..ROOM_COUNT {
        let room_id = format!("!room-{index}:example.invalid");
        if index % 3 == 0 {
            state.composer_drafts.set_room_draft(room_id, "");
        } else {
            state
                .composer_drafts
                .set_room_draft(room_id, format!("synthetic draft {index}"));
        }
    }
    for index in 0..THREAD_COUNT / 2 {
        let room_id = format!("!room-{index}:example.invalid");
        state.composer_drafts.set_thread_draft(
            room_id,
            root_id(index),
            format!("synthetic thread draft {index}"),
        );
    }
    state
}

#[tokio::test]
async fn small_batches_do_not_copy_or_scan_the_large_state_collections() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let state = fixture_state();
    let (mut actor, _command_tx, _action_tx, _account_rx, mut events, _snapshot_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);

    // Prime the post-commit account loads before counting steady-state work.
    let _ = commit(&mut actor, &mut events, Vec::new()).await;
    reset_state_copy_counters();

    // 1. Repeated no-op batches: the snapshot and generation stay exact and no
    // wrapper entry is copied or visited.
    let before_noop = actor.state.clone();
    reset_state_copy_counters();
    let generation_before = actor.state_generation;
    for _ in 0..12 {
        let actions: Vec<AppAction> = (0..16)
            .map(|index| AppAction::ThreadUnreadObserved {
                room_id: format!("!room-{index}:example.invalid"),
                root_event_id: root_id(index),
                unread: thread_attention(index).unread,
                highlight: thread_attention(index).highlight,
            })
            .collect();
        assert!(commit(&mut actor, &mut events, actions).await.is_empty());
    }
    let noop_draft_clones = draft_clones();
    let noop_draft_entries_visited = draft_entries_visited();
    assert_eq!(actor.state, before_noop);
    assert_eq!(actor.state_generation, generation_before);
    assert_eq!(actor.snapshot_tx.borrow().state, before_noop);
    assert_eq!(deep_clones(), 0, "no-op batches must not deep-copy state");
    assert_eq!(
        delta_entries_visited(),
        0,
        "no-op batches must not scan changed-slice entries"
    );
    assert_eq!(
        noop_draft_clones, 0,
        "identical unread batches must not clone the draft store"
    );
    assert_eq!(
        noop_draft_entries_visited, 0,
        "identical unread batches must not walk draft entries"
    );

    // 2. One unrelated field: only the room-list filter moves.
    reset_state_copy_counters();
    let before_unrelated = actor.state.clone();
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::RoomListFilterSelected {
            filter: RoomListFilter::People,
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1, "one published delta for the filter change");
    let delta = &deltas[0];
    assert_eq!(delta.generation, generation_before + 1);
    assert_eq!(
        delta
            .changed
            .room_list
            .as_ref()
            .map(|projection| projection.active_filter),
        Some(RoomListFilter::People)
    );
    assert!(delta.changed.rooms_by_id.is_none());
    assert!(delta.changed.live_signals_rooms.is_none());
    assert!(delta.changed.live_signals_receipts_by_room_event.is_none());
    let after_unrelated = actor.state.clone();
    assert_eq!(before_unrelated.rooms, after_unrelated.rooms);
    assert_eq!(
        before_unrelated.thread_unread,
        after_unrelated.thread_unread
    );
    assert_eq!(
        deep_clones(),
        0,
        "an unrelated field must not copy rooms/threads"
    );
    assert!(
        delta_entries_visited() <= 8,
        "delta comparison visited {} entries for one unrelated field",
        delta_entries_visited()
    );

    // 3. One touched room: only that room is cloned and published by ID.
    reset_state_copy_counters();
    let touched_room_id = "!room-37:example.invalid";
    let before_room = actor.state.clone();
    let generation_before_room = actor.state_generation;
    let new_tags = RoomTags {
        favourite: Some(RoomTagInfo {
            order: Some("1".to_owned()),
        }),
        low_priority: None,
    };
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::RoomTagsUpdated {
            room_id: touched_room_id.to_owned(),
            tags: new_tags.clone(),
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1, "one published delta for the room change");
    let delta = &deltas[0];
    assert_eq!(delta.generation, generation_before_room + 1);
    assert!(delta.changed.rooms.is_none(), "must publish rooms_by_id");
    let rooms_by_id = delta
        .changed
        .rooms_by_id
        .as_ref()
        .expect("room replacement");
    assert_eq!(rooms_by_id.len(), 1);
    assert_eq!(
        rooms_by_id
            .get(touched_room_id)
            .and_then(|room| room.as_ref())
            .map(|room| &room.tags),
        Some(&new_tags)
    );
    assert!(delta.changed.live_signals_rooms.is_none());
    let after_room = actor.state.clone();
    assert_eq!(
        before_room
            .rooms
            .iter()
            .find(|room| room.room_id == touched_room_id)
            .map(|room| &room.tags),
        Some(&RoomTags::default()),
        "the before snapshot stays immutable"
    );
    for (index, (before, after)) in before_room
        .rooms
        .iter()
        .zip(after_room.rooms.iter())
        .enumerate()
    {
        if index == 37 {
            assert_eq!(after.tags, new_tags);
        } else {
            assert_eq!(before, after, "unrelated room {index} changed");
        }
    }
    assert_eq!(
        actor
            .snapshot_tx
            .borrow()
            .state
            .rooms
            .get(37)
            .map(|room| &room.tags),
        Some(&new_tags)
    );
    assert!(
        deep_clones() <= 4,
        "one touched room copied {} entries",
        deep_clones()
    );
    assert!(
        delta_entries_visited() <= 16,
        "one touched room visited {} delta entries",
        delta_entries_visited()
    );

    // 4. One touched thread root: a same-generation snapshot-only refresh with
    // no published delta and bounded copies.
    reset_state_copy_counters();
    let before_thread = actor.state.clone();
    let generation_before_thread = actor.state_generation;
    let touched_root = "$new-root:example.invalid";
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::ThreadRootProjectionObserved {
            room_id: touched_room_id.to_owned(),
            root_event_id: touched_root.to_owned(),
            activity_event_id: "$new-activity:example.invalid".to_owned(),
            activity_timestamp_ms: Some(999),
        }],
    )
    .await;
    assert!(
        deltas.is_empty(),
        "thread-root projections are snapshot-only"
    );
    assert_eq!(actor.state_generation, generation_before_thread);
    assert!(
        before_thread
            .thread_root_projections
            .get(touched_room_id, touched_root)
            .is_none()
    );
    assert!(
        actor
            .state
            .thread_root_projections
            .get(touched_room_id, touched_root)
            .is_some()
    );
    assert_eq!(
        actor
            .snapshot_tx
            .borrow()
            .state
            .thread_root_projections
            .get(touched_room_id, touched_root),
        actor
            .state
            .thread_root_projections
            .get(touched_room_id, touched_root)
    );
    assert!(
        deep_clones() <= 4,
        "one touched thread root copied {} entries",
        deep_clones()
    );
    assert!(
        delta_entries_visited() <= 16,
        "one touched thread root visited {} delta entries",
        delta_entries_visited()
    );

    // 5. Post-commit load: the account-settings load changes one unrelated
    // field without copying the room/thread collections.
    reset_state_copy_counters();
    actor.state.settings.values.room_list_sort = match actor.state.settings.values.room_list_sort {
        RoomListSort::RecentFirst => RoomListSort::Activity,
        _ => RoomListSort::RecentFirst,
    };
    actor.publish_state_change();
    let _ = drain_deltas(&mut events);
    actor.account_settings_loaded_for = None;
    let before_load = actor.state.clone();
    let deltas = commit(&mut actor, &mut events, Vec::new()).await;
    assert_eq!(deltas.len(), 1, "post-commit load publishes one delta");
    assert!(deltas[0].changed.settings.is_some());
    assert!(deltas[0].changed.rooms_by_id.is_none());
    assert_ne!(actor.state.settings, before_load.settings);
    assert_eq!(actor.state.rooms, before_load.rooms);
    assert_eq!(actor.state.thread_unread, before_load.thread_unread);
    assert_eq!(deep_clones(), 0);
    assert!(
        delta_entries_visited() <= 8,
        "post-commit load visited {} delta entries",
        delta_entries_visited()
    );

    // 6. Room switch: navigation moves to another existing room without copying
    // the room collection.
    reset_state_copy_counters();
    let switched_room = "!room-5:example.invalid";
    let before_switch = actor.state.clone();
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::SelectRoom {
            room_id: switched_room.to_owned(),
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1, "room switch publishes one delta");
    assert_eq!(
        deltas[0]
            .changed
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.active_room_id.as_deref()),
        Some(switched_room)
    );
    assert_eq!(
        actor.state.navigation.active_room_id.as_deref(),
        Some(switched_room)
    );
    assert_eq!(actor.state.rooms, before_switch.rooms);
    assert_eq!(deep_clones(), 0);
    assert!(
        delta_entries_visited() <= 8,
        "room switch visited {} delta entries",
        delta_entries_visited()
    );

    // 7. Account switch: the old snapshot stays populated while the live state
    // clears the collections and publishes their removals.
    reset_state_copy_counters();
    let before_account_switch = actor.state.clone();
    let replacement_session = SessionInfo {
        homeserver: "https://example.invalid".to_owned(),
        user_id: "@other:example.invalid".to_owned(),
        device_id: "OTHER".to_owned(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::SwitchAccountRequested {
            info: replacement_session.clone(),
        }],
    )
    .await;
    assert!(
        !deltas.is_empty(),
        "account switch publishes its cleared slices"
    );
    let rooms_removed =
        deltas.iter().any(|delta| {
            delta.changed.rooms_by_id.as_ref().is_some_and(|rooms| {
                rooms.len() == ROOM_COUNT && rooms.values().all(Option::is_none)
            }) || delta.changed.rooms.as_ref().is_some_and(Vec::is_empty)
        });
    assert!(
        rooms_removed,
        "account switch must publish the room removals"
    );
    assert_eq!(actor.state.rooms.len(), 0);
    assert!(actor.state.thread_unread.is_empty());
    assert!(actor.state.live_signals.rooms.is_empty());
    assert_eq!(before_account_switch.rooms.len(), ROOM_COUNT);
    assert_eq!(
        actor.state.session,
        SessionState::SwitchingAccount {
            info: replacement_session
        }
    );
    assert!(
        deep_clones() <= 4,
        "account switch deep-copied {} entries",
        deep_clones()
    );
}

#[tokio::test]
async fn profile_and_avatar_updates_do_not_materialize_live_signal_rooms() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let mut state = fixture_state();
    let target_room = "!room-0:example.invalid";
    let reader_id = "@reader:example.invalid";
    let avatar_uri = "mxc://example.invalid/avatar";
    state.live_signals.rooms.insert(
        target_room.to_owned(),
        RoomLiveSignals {
            receipts_by_event: [(
                "$event:example.invalid".to_owned(),
                koushi_state::LiveEventReceiptSummary {
                    readers: vec![koushi_state::LiveReadReceipt {
                        user_id: reader_id.to_owned(),
                        display_name: Some("Reader".to_owned()),
                        original_display_label: "Reader".to_owned(),
                        avatar: Some(koushi_state::AvatarImage {
                            mxc_uri: avatar_uri.to_owned(),
                            thumbnail: koushi_state::AvatarThumbnailState::NotRequested,
                        }),
                        timestamp_ms: Some(1),
                    }],
                    total_count: 1,
                    overflow_count: 0,
                },
            )]
            .into_iter()
            .collect(),
            typing_users: vec![koushi_state::LiveTypingUser {
                user_id: reader_id.to_owned(),
                display_label: Some("reader".to_owned()),
            }],
            ..RoomLiveSignals::default()
        },
    );
    state.live_signals.rooms.compact();
    let (mut actor, _command_tx, _action_tx, _account_rx, mut events, _snapshot_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), state);
    let _ = commit(&mut actor, &mut events, Vec::new()).await;

    // A profile update with no live-signal display changes must not copy any
    // of the populated room-signal entries.
    reset_state_copy_counters();
    let before_profile = actor.state.clone();
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::UserProfilesUpdated {
            profiles: vec![koushi_state::UserProfile {
                user_id: "@new:example.invalid".to_owned(),
                display_name: Some("New User".to_owned()),
                display_label: "New User".to_owned(),
                original_display_label: "New User".to_owned(),
                mention_search_terms: Vec::new(),
                avatar: None,
            }],
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1);
    assert!(deltas[0].changed.live_signals_rooms.is_none());
    assert_eq!(
        actor.state.live_signals.rooms,
        before_profile.live_signals.rooms
    );
    assert_eq!(
        deep_clones(),
        0,
        "profile refresh copied live-signal rooms without changes"
    );

    // An avatar thumbnail update reaches only the one room whose reader owns
    // the MXC, not every populated room.
    reset_state_copy_counters();
    let ready = koushi_state::AvatarThumbnailState::Ready {
        source_ref: "avatar/synthetic".to_owned(),
        width: Some(18),
        height: Some(18),
        mime_type: Some("image/png".to_owned()),
    };
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::AvatarThumbnailUpdated {
            mxc_uri: avatar_uri.to_owned(),
            thumbnail: ready.clone(),
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1);
    assert_eq!(
        actor
            .state
            .live_signals
            .rooms
            .get(target_room)
            .and_then(|room| room.receipts_by_event.get("$event:example.invalid"))
            .and_then(|summary| summary.readers.first())
            .and_then(|reader| reader.avatar.as_ref())
            .map(|avatar| &avatar.thumbnail),
        Some(&ready)
    );
    assert!(
        deep_clones() <= 4,
        "avatar update copied {} live-signal entries",
        deep_clones()
    );
    assert_eq!(
        actor
            .state
            .live_signals
            .rooms
            .get("!room-1:example.invalid")
            .map(|room| room.receipt_event_count()),
        Some(0)
    );
}

fn synthetic_profile(index: usize) -> koushi_state::UserProfile {
    koushi_state::UserProfile {
        user_id: format!("@user-{index}:example.invalid"),
        display_name: Some(format!("Synthetic user {index}")),
        display_label: format!("Synthetic user {index}"),
        original_display_label: format!("Synthetic user {index}"),
        mention_search_terms: Vec::new(),
        avatar: None,
    }
}

/// The collections keyed by room or user that sit outside the room list
/// itself. A populated account holds one entry per joined room in most of them.
fn populate_keyed_collections(state: &mut AppState, population: usize) {
    for index in 0..population {
        let room_id = format!("!room-{index}:example.invalid");
        let profile = synthetic_profile(index);
        state.room_activity.rooms.insert(
            room_id.clone(),
            koushi_state::RoomActivityRecord {
                timestamp_ms: index as u64,
                source: koushi_state::ConversationActivitySource::Message,
            },
        );
        state
            .profile
            .users
            .insert(profile.user_id.clone(), profile.clone());
        state
            .profile
            .room_users
            .entry(room_id.clone())
            .or_default()
            .insert(profile.user_id.clone(), profile);
        state.search_crawler.rooms.insert(
            room_id.clone(),
            koushi_state::SearchCrawlerRoomState::Completed { indexed: 1 },
        );
        state
            .room_interactions
            .insert(room_id.clone(), Default::default());
        state
            .room_preferences
            .rooms
            .insert(room_id.clone(), Default::default());
        state
            .room_notification_settings
            .insert(room_id, Default::default());
    }
}

/// Installs the populated collections as a settled account: labels and search
/// terms derived by the reducer, overlays folded and the snapshot published.
async fn settle_keyed_collections(
    actor: &mut AppActor,
    events: &mut broadcast::Receiver<CoreEvent>,
    population: usize,
) {
    populate_keyed_collections(&mut actor.state, population);
    let _ = commit(
        actor,
        events,
        vec![AppAction::UserProfilesUpdated {
            profiles: vec![synthetic_profile(0)],
        }],
    )
    .await;
    let state = &mut actor.state;
    state.room_activity.rooms.compact();
    state.profile.users.compact();
    state.profile.room_users.compact();
    state.search_crawler.rooms.compact();
    state.room_interactions.compact();
    state.room_preferences.rooms.compact();
    // Folding changes no value, so nothing would publish the new storage.
    actor.publish_snapshot_refresh_without_delta();
    let _ = drain_deltas(events);
}

/// Names the keyed collections whose entry for `index` has different storage in
/// the two states, which means the collection was deep-copied between them.
fn copied_keyed_collections(left: &AppState, right: &AppState, index: usize) -> Vec<&'static str> {
    let room = format!("!room-{index}:example.invalid");
    let user = format!("@user-{index}:example.invalid");
    let mut copied = Vec::new();
    macro_rules! check {
        ($name:literal, $state:ident => $entry:expr) => {{
            let entry = |$state: &AppState| -> *const () {
                std::ptr::from_ref($entry.expect("populated entry")).cast()
            };
            if entry(left) != entry(right) {
                copied.push($name);
            }
        }};
    }
    check!("room_activity", state => state.room_activity.rooms.get(&room));
    check!("profile.users", state => state.profile.users.get(&user));
    check!("profile.room_users", state => state
        .profile
        .room_users
        .get(&room)
        .and_then(|users| users.get(&user)));
    check!("search_crawler", state => state.search_crawler.rooms.get(&room));
    check!("room_interactions", state => state.room_interactions.get(&room));
    check!("room_preferences", state => state.room_preferences.rooms.get(&room));
    check!("room_notification_settings", state => state.room_notification_settings.get(&room));
    copied
}

#[tokio::test]
async fn small_batches_share_every_room_and_user_keyed_collection() {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _command_tx, _action_tx, _account_rx, mut events, _snapshot_rx, ..) =
        app_actor_event_navigation_fixture(data_dir.path(), fixture_state());
    // The first commit runs the account loads, which replace some collections.
    let _ = commit(&mut actor, &mut events, Vec::new()).await;
    settle_keyed_collections(&mut actor, &mut events, ROOM_COUNT).await;

    let untouched = 90;
    assert_eq!(
        copied_keyed_collections(&actor.state, &actor.snapshot_tx.borrow().state, untouched),
        Vec::<&str>::new(),
        "publishing a snapshot must share the unchanged collections"
    );

    // A no-op batch keeps the published storage.
    let generation = actor.state_generation;
    let before = actor.state.clone();
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::ThreadUnreadObserved {
            room_id: "!room-1:example.invalid".to_owned(),
            root_event_id: root_id(1),
            unread: thread_attention(1).unread,
            highlight: thread_attention(1).highlight,
        }],
    )
    .await;
    assert!(deltas.is_empty());
    assert_eq!(actor.state_generation, generation);
    assert_eq!(
        copied_keyed_collections(&before, &actor.state, untouched),
        Vec::<&str>::new()
    );

    // One crawler progress update publishes that room alone.
    let crawled = "!room-7:example.invalid";
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::HistoryCrawlProgress {
            room_id: crawled.to_owned(),
            processed: 4,
            indexed: 3,
            timestamp_ms: 1,
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].generation, generation + 1);
    let crawler_rooms = deltas[0]
        .changed
        .search_crawler_rooms_by_id
        .as_ref()
        .expect("crawler replacement");
    assert_eq!(crawler_rooms.keys().collect::<Vec<_>>(), [crawled]);
    assert!(deltas[0].changed.profile_users_by_id.is_none());
    assert!(deltas[0].changed.room_interactions_by_id.is_none());
    assert_eq!(
        copied_keyed_collections(&before, &actor.snapshot_tx.borrow().state, untouched),
        Vec::<&str>::new(),
        "one crawler update must not copy other rooms or users"
    );

    // One renamed user publishes that user alone.
    let mut renamed = synthetic_profile(11);
    renamed.display_name = Some("Renamed".to_owned());
    let deltas = commit(
        &mut actor,
        &mut events,
        vec![AppAction::UserProfilesUpdated {
            profiles: vec![renamed.clone()],
        }],
    )
    .await;
    assert_eq!(deltas.len(), 1);
    let users = deltas[0]
        .changed
        .profile_users_by_id
        .as_ref()
        .expect("user replacement");
    assert_eq!(users.keys().collect::<Vec<_>>(), [&renamed.user_id]);
    assert!(deltas[0].changed.profile_room_users_by_room.is_none());
    assert_eq!(
        copied_keyed_collections(&before, &actor.snapshot_tx.borrow().state, untouched),
        Vec::<&str>::new(),
        "one profile update must not copy other rooms or users"
    );
}

fn process_cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
        return 0.0;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After `comm`, field 1 is state; utime/stime are fields 14 and 15.
    let utime = fields
        .get(11)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let stime = fields
        .get(12)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    (utime + stime) as f64 / 100.0
}

#[tokio::test]
#[ignore = "state copy benchmark"]
async fn state_copy_benchmark() {
    use std::time::Instant;

    let populations: Vec<usize> = std::env::var("STATE_COPY_BENCH_POPULATIONS")
        .unwrap_or_else(|_| "64,256,1024".to_owned())
        .split(',')
        .filter_map(|value| value.trim().parse().ok())
        .collect();
    for population in populations {
        let data_dir = tempfile::tempdir().expect("runtime data directory");
        let session = SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: "@synthetic:example.invalid".to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        };
        let rooms: Vec<RoomSummary> = (0..population).map(fixture_room).collect();
        let mut state = AppState {
            session: SessionState::Ready(session),
            room_list: compute_room_list_projection(
                RoomListFilter::Rooms,
                RoomListSort::Activity,
                None,
                &[],
                &rooms,
                &HashMap::new(),
                &[],
            ),
            ..AppState::default()
        };
        state.rooms = rooms.into();
        for index in 0..population {
            let room_id = format!("!room-{index}:example.invalid");
            let root = root_id(index);
            state
                .thread_unread
                .insert((room_id.clone(), root.clone()), thread_attention(index));
            state.thread_root_projections.observe(
                room_id.clone(),
                root,
                format!("$activity-{index}:example.invalid"),
                Some(index as u64),
            );
            state
                .live_signals
                .rooms
                .insert(room_id, RoomLiveSignals::default());
        }
        state.thread_unread.compact();
        state.thread_root_projections.compact();
        state.live_signals.rooms.compact();
        let (mut actor, _command_tx, _action_tx, _account_rx, mut events, _snapshot_rx, ..) =
            app_actor_event_navigation_fixture(data_dir.path(), state);
        let _ = commit(&mut actor, &mut events, Vec::new()).await;
        settle_keyed_collections(&mut actor, &mut events, population).await;
        reset_state_copy_counters();
        let cpu_start = process_cpu_seconds();
        let started = Instant::now();
        const BATCHES: usize = 60;
        let mut kind_ms = [0.0_f64; 3];
        for batch in 0..BATCHES {
            let actions = match batch % 3 {
                0 => (0..8)
                    .map(|offset| {
                        let index = (batch + offset) % population;
                        AppAction::ThreadUnreadObserved {
                            room_id: format!("!room-{index}:example.invalid"),
                            root_event_id: root_id(index),
                            unread: thread_attention(index).unread,
                            highlight: thread_attention(index).highlight,
                        }
                    })
                    .collect(),
                1 => {
                    let index = batch % population;
                    let order = if (batch / 3) % 2 == 0 { "1" } else { "2" };
                    vec![AppAction::RoomTagsUpdated {
                        room_id: format!("!room-{index}:example.invalid"),
                        tags: RoomTags {
                            favourite: Some(RoomTagInfo {
                                order: Some(order.to_owned()),
                            }),
                            low_priority: None,
                        },
                    }]
                }
                _ => {
                    let index = batch % population;
                    vec![AppAction::ThreadRootProjectionObserved {
                        room_id: format!("!room-{index}:example.invalid"),
                        root_event_id: root_id(index),
                        activity_event_id: format!("$bench-{batch}:example.invalid"),
                        activity_timestamp_ms: Some(1_000_000 + batch as u64),
                    }]
                }
            };
            let batch_started = Instant::now();
            let _ = commit(&mut actor, &mut events, actions).await;
            kind_ms[batch % 3] += batch_started.elapsed().as_secs_f64() * 1_000.0;
        }
        let wall_ms = started.elapsed().as_secs_f64() * 1_000.0;
        let cpu_ms = (process_cpu_seconds() - cpu_start) * 1_000.0;
        eprintln!(
            "state_copy_benchmark population={population} batches={BATCHES} wall_ms={wall_ms:.2} cpu_ms={cpu_ms:.2} per_batch_ms={:.3} noop_ms={:.3} room_ms={:.3} thread_ms={:.3} deep_clones={} delta_entries_visited={}",
            wall_ms / BATCHES as f64,
            kind_ms[0] / 20.0,
            kind_ms[1] / 20.0,
            kind_ms[2] / 20.0,
            deep_clones(),
            delta_entries_visited()
        );
    }
}
