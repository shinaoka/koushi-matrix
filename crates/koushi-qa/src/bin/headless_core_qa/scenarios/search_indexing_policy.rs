//! `search_indexing_policy` (#2780): excluding a room from local message
//! indexing stops everything search does with it and nothing else.
//!
//! Topology: sender B fills two private rooms, one to be excluded and one as the
//! control, before reader A joins them. A's sync therefore holds only their
//! newest messages, so indexing their history needs `/messages` requests. A is
//! behind the QA proxy, which counts those requests per room. A excludes one
//! room inside the crawler's startup delay, before any crawl can start. B's own
//! crawler is paused: both runtimes share this process and its diagnostics, so
//! B crawling the room it did not exclude would be counted as A's.
//!
//! Every claim about the excluded room is made after the same step has been
//! observed to work in the control room, so an idle crawler cannot pass.
//!
//! Proofs (token-only, private-data-free):
//! - `indexing_policy_crawl=ok`: the control room's history was fetched and is
//!   found; the excluded room caused no crawl, no request and no result.
//! - `indexing_policy_live=ok`: the same for a message that arrives live.
//! - `indexing_policy_timeline=ok`: the excluded room opens, pages to its first
//!   message and shows all of them; neither that nor searching the room makes a
//!   crawl, a search-triggered request or a result.
//! - `indexing_policy_restart=ok`: the exclusion holds in the next session, also
//!   for a message received while the app was stopped.
//! - `indexing_policy_reenable=ok`: once enabled, everything missed is found.

use super::cleanup::cleanup_logged_in_runtime;
use super::diagnostics::QaTcpProxy;
use super::event_wait::{
    stop_sync_for_qa, subscribe_timeline_for_qa, wait_for_bodies_and_pagination_settle,
    wait_for_invite_in_snapshot, wait_for_ready_snapshot, wait_for_session_restored,
    wait_for_sync_running_after_reconnect, wait_for_sync_started,
};
use super::fixtures::{accept_invite_for_qa, create_room_for_qa, invite_user_for_qa};
use super::participants::{
    QaParticipantLoginGate, QaParticipantLoginOutcome, login_synced_participant_for_qa,
    qa_data_dir, start_qa_runtime,
};
use super::registry::{EVENT_TIMEOUT, QaConfig};
use super::scenario_anchored_history::pause_search_crawler_for_qa;
use super::scenario_search_catchup::{
    CRAWL_AFTER_START_TIMEOUT, LIVE_CATCHUP_TIMEOUT, latest_result_count, select_room,
    send_text_and_wait_event, wait_for_crawler_completed, wait_for_listed_room,
    wait_until_searchable,
};
use super::{
    AccountCommand, AccountKey, CoreCommand, CoreConnection, Duration, PaginationDirection,
    SearchCommand, SearchScope, SyncCommand, TimelineCommand, TimelineKey, TimelineKind,
};
use koushi_core::runtime::CoreRuntime;
use koushi_protocol::command::AppCommand;
use koushi_state::LocalIndexingOverride;

const LABEL: &str = "search_indexing_policy";
/// More than one sync response holds for a room that is not open.
const SEED_MESSAGES: usize = 40;

/// One of the two rooms, as the reader and the sender know it.
struct Room {
    room_id: String,
    /// The word every message of the room contains, so one query finds them all
    /// and none of the other room.
    word: &'static str,
    sender_key: TimelineKey,
    event_ids: Vec<String>,
    bodies: Vec<String>,
}

impl Room {
    async fn create(
        sender: &mut CoreConnection,
        account: &AccountKey,
        name: &str,
        word: &'static str,
    ) -> Result<Self, String> {
        let room_id = create_room_for_qa(sender, name, false, LABEL).await?;
        let sender_key = TimelineKey {
            account_key: account.clone(),
            kind: TimelineKind::Room {
                room_id: room_id.clone(),
            },
        };
        subscribe_timeline_for_qa(sender, &sender_key, "indexing policy subscribe sender").await?;
        let mut room = Self {
            room_id,
            word,
            sender_key,
            event_ids: Vec::new(),
            bodies: Vec::new(),
        };
        for _ in 0..SEED_MESSAGES {
            room.post(sender).await?;
        }
        Ok(room)
    }

    async fn post(&mut self, sender: &mut CoreConnection) -> Result<(), String> {
        let index = self.bodies.len();
        let body = format!("{} synthetic message {index:03}", self.word);
        let event_id = send_text_and_wait_event(
            sender,
            &self.sender_key,
            &format!("indexing-policy-{}-{index}", self.word),
            &body,
            "indexing policy post",
        )
        .await?;
        self.event_ids.push(event_id);
        self.bodies.push(body);
        Ok(())
    }

    fn newest(&self) -> Vec<String> {
        self.event_ids.last().cloned().into_iter().collect()
    }

    /// The oldest and the newest messages. A result page is bounded, so asking
    /// for every message at once would test the page size.
    fn ends(&self) -> Vec<String> {
        [self.event_ids.first(), self.event_ids.last()]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

/// What search did with the excluded room since `since_ms`.
struct ExcludedRoom<'a> {
    room: &'a Room,
    proxy: &'a QaTcpProxy,
    since_ms: u64,
}

impl<'a> ExcludedRoom<'a> {
    fn watch(room: &'a Room, proxy: &'a QaTcpProxy, since_ms: u64) -> Self {
        Self {
            room,
            proxy,
            since_ms,
        }
    }

    fn requests(&self) -> Result<usize, String> {
        self.proxy.room_messages_forwarded_for(&self.room.room_id)
    }

    /// No crawl was queued, no result exists, and asking for one in the room
    /// itself or in all rooms sends no `/messages` request for it.
    async fn require_untouched(
        &self,
        reader: &mut CoreConnection,
        stage: &str,
    ) -> Result<(), String> {
        let before = self.requests()?;
        for scope in [
            SearchScope::AllRooms,
            SearchScope::CurrentRoom {
                room_id: self.room.room_id.clone(),
            },
        ] {
            let request_id = reader.next_request_id();
            reader
                .command(CoreCommand::Search(SearchCommand::Query {
                    request_id,
                    query: self.room.word.to_owned(),
                    scope,
                    room_filter: koushi_state::SearchRoomFilter::AllRooms,
                }))
                .await
                .map_err(|_| format!("{LABEL}: {stage}: submit query failed"))?;
            let found =
                latest_result_count(reader, request_id, &self.room.event_ids, stage).await?;
            if found != 0 {
                return Err(format!(
                    "{LABEL}: {stage}: {found} results from the excluded room"
                ));
            }
        }
        let crawls = super::scenario_search::crawls_enqueued_for_room_since(
            self.since_ms,
            &self.room.room_id,
        );
        let requests = self.requests()? - before;
        if crawls != 0 || requests != 0 {
            return Err(format!(
                "{LABEL}: {stage}: the excluded room had crawls={crawls} \
                 search_requests={requests}"
            ));
        }
        Ok(())
    }
}

pub(super) async fn run_search_indexing_policy_scenario(config: &QaConfig) -> Result<(), String> {
    let QaParticipantLoginOutcome {
        runtime: sender_runtime,
        conn: mut sender,
        account_key: sender_account,
        ..
    } = login_synced_participant_for_qa(
        &config.homeserver,
        qa_data_dir("indexing-policy-b"),
        &config.user_b,
        &config.password_b,
        "Koushi Indexing Policy QA B",
        "indexing policy login B",
        "indexing policy gate B",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;
    let outcome = run_with_sender(config, &mut sender, &sender_account).await;
    let cleanup = cleanup_logged_in_runtime(
        sender,
        sender_runtime,
        sender_account,
        "indexing policy cleanup B",
    )
    .await;
    outcome?;
    cleanup?;
    println!("search_indexing_policy=ok");
    Ok(())
}

async fn run_with_sender(
    config: &QaConfig,
    sender: &mut CoreConnection,
    sender_account: &AccountKey,
) -> Result<(), String> {
    pause_search_crawler_for_qa(sender, LABEL).await?;
    let mut excluded = Room::create(
        sender,
        sender_account,
        "Synthetic Excluded Room",
        "excludedneedle",
    )
    .await?;
    let mut control = Room::create(
        sender,
        sender_account,
        "Synthetic Control Room",
        "controlneedle",
    )
    .await?;

    let proxy = QaTcpProxy::start(&config.homeserver)
        .map_err(|_| format!("{LABEL}: proxy setup failed"))?;
    let data_dir = qa_data_dir("indexing-policy-a");
    let QaParticipantLoginOutcome {
        runtime,
        conn: mut reader,
        account_key,
        ..
    } = login_synced_participant_for_qa(
        &proxy.homeserver_url(),
        data_dir.clone(),
        &config.user_a,
        &config.password_a,
        "Koushi Indexing Policy QA A",
        "indexing policy login A",
        "indexing policy gate A",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;
    let user_id = format!("@{}:{}", config.user_a, config.server_name);
    let first = first_session(
        &runtime,
        &mut reader,
        sender,
        &proxy,
        &account_key,
        &user_id,
        (&mut excluded, &mut control),
    )
    .await;
    if let Err(error) = first {
        let _ = cleanup_logged_in_runtime(
            reader,
            runtime,
            account_key,
            "indexing policy failed cleanup A",
        )
        .await;
        return Err(error);
    }

    // Both rooms receive one more message while A is stopped.
    stop_sync_for_qa(&mut reader, "indexing policy stop A").await?;
    drop(reader);
    tokio::time::timeout(EVENT_TIMEOUT, runtime.shutdown())
        .await
        .map_err(|_| format!("{LABEL}: timed out shutting down A"))?;
    excluded.post(sender).await?;
    control.post(sender).await?;

    let runtime = start_qa_runtime(data_dir);
    let mut reader = runtime.attach();
    let second = second_session(&mut reader, &proxy, &account_key, &excluded, &control).await;
    let cleanup = cleanup_logged_in_runtime(
        reader,
        runtime,
        account_key,
        "indexing policy cleanup restarted A",
    )
    .await;
    second.and(cleanup)
}

async fn first_session(
    runtime: &CoreRuntime,
    reader: &mut CoreConnection,
    sender: &mut CoreConnection,
    proxy: &QaTcpProxy,
    account_key: &AccountKey,
    user_id: &str,
    (excluded, control): (&mut Room, &mut Room),
) -> Result<(), String> {
    // A selected room's timeline is open and reads history for itself.
    let decoy = create_room_for_qa(reader, "Synthetic Policy Decoy", false, LABEL).await?;
    select_room(reader, &decoy).await?;
    for room in [&*excluded, &*control] {
        invite_user_for_qa(sender, &room.room_id, user_id, "indexing policy invite").await?;
        wait_for_invite_in_snapshot(reader, &room.room_id, None, "indexing policy invite").await?;
        accept_invite_for_qa(reader, &room.room_id, "indexing policy accept").await?;
        if room.room_id == excluded.room_id {
            set_excluded(reader, &room.room_id, true).await?;
        }
    }
    // Joining the room may have queued its first crawl, which the exclusion
    // removed again inside the startup delay. No crawl may be queued from here.
    let since_ms = super::scenario_search::epoch_millis_now();

    // The control room proves that crawling, fetching and searching work here.
    wait_for_crawler_completed(reader, &control.room_id, CRAWL_AFTER_START_TIMEOUT).await?;
    wait_until_searchable(
        reader,
        control.word,
        &control.ends(),
        CRAWL_AFTER_START_TIMEOUT,
        "indexing policy control history",
    )
    .await?;
    if proxy.room_messages_forwarded_for(&control.room_id)? == 0 {
        return Err(format!(
            "{LABEL}: the control room's history needed no request, so the excluded \
             room's silence proves nothing"
        ));
    }
    if ExcludedRoom::watch(excluded, proxy, since_ms).requests()? != 0 {
        return Err(format!("{LABEL}: the excluded room's history was fetched"));
    }
    ExcludedRoom::watch(excluded, proxy, since_ms)
        .require_untouched(reader, "excluded history")
        .await?;
    println!("indexing_policy_crawl=ok");

    excluded.post(sender).await?;
    control.post(sender).await?;
    wait_until_searchable(
        reader,
        control.word,
        &control.newest(),
        LIVE_CATCHUP_TIMEOUT,
        "indexing policy control live",
    )
    .await?;
    ExcludedRoom::watch(excluded, proxy, since_ms)
        .require_untouched(reader, "excluded live message")
        .await?;
    println!("indexing_policy_live=ok");

    // Reading the room is not search: it may fetch, and must show everything.
    select_room(reader, &excluded.room_id).await?;
    let key = TimelineKey::room(account_key.clone(), &excluded.room_id);
    let initial = subscribe_timeline_for_qa(reader, &key, "indexing policy open excluded").await?;
    let request_id = reader.next_request_id();
    reader
        .command(CoreCommand::Timeline(TimelineCommand::Paginate {
            request_id,
            key: key.clone(),
            direction: PaginationDirection::Backward,
            event_count: 100,
        }))
        .await
        .map_err(|_| format!("{LABEL}: submit pagination failed"))?;
    let bodies: Vec<&str> = excluded.bodies.iter().map(String::as_str).collect();
    wait_for_bodies_and_pagination_settle(
        reader,
        &key,
        &initial,
        &bodies,
        "indexing policy excluded timeline",
    )
    .await?;
    if ExcludedRoom::watch(excluded, proxy, since_ms).requests()? == 0 {
        return Err(format!(
            "{LABEL}: opening the excluded room reached no server history, so the \
             per-room request count is not trustworthy"
        ));
    }
    // A barrier: a later message has gone through the live index and the crawler.
    control.post(sender).await?;
    wait_until_searchable(
        reader,
        control.word,
        &control.newest(),
        LIVE_CATCHUP_TIMEOUT,
        "indexing policy control after reading",
    )
    .await?;
    ExcludedRoom::watch(excluded, proxy, since_ms)
        .require_untouched(reader, "excluded room after reading it")
        .await?;
    let policy = runtime
        .retention_diagnostics_probe()
        .sample()
        .await
        .ok_or_else(|| format!("{LABEL}: diagnostics sample unavailable"))?
        .indexing_policy;
    if policy.excluded_rooms != 1 {
        return Err(format!(
            "{LABEL}: diagnostics report {} excluded rooms",
            policy.excluded_rooms
        ));
    }
    eprintln!(
        "{LABEL}: rejected_crawl_pages={} skipped_live_batches={} skipped_live_events={}",
        policy.rejected_crawl_pages, policy.skipped_live_batches, policy.skipped_live_events
    );
    println!("indexing_policy_timeline=ok");
    select_room(reader, &decoy).await
}

async fn second_session(
    reader: &mut CoreConnection,
    proxy: &QaTcpProxy,
    account_key: &AccountKey,
    excluded: &Room,
    control: &Room,
) -> Result<(), String> {
    let since_ms = super::scenario_search::epoch_millis_now();
    let restore_id = reader.next_request_id();
    reader
        .command(CoreCommand::Account(AccountCommand::RestoreSession {
            request_id: restore_id,
            account_key: account_key.clone(),
        }))
        .await
        .map_err(|_| format!("{LABEL}: submit restore failed"))?;
    wait_for_session_restored(reader, restore_id, account_key, "indexing policy restore").await?;
    wait_for_ready_snapshot(reader, "indexing policy restored Ready").await?;
    let sync_id = reader.next_request_id();
    reader
        .command(CoreCommand::Sync(SyncCommand::Start {
            request_id: sync_id,
        }))
        .await
        .map_err(|_| format!("{LABEL}: submit restarted sync failed"))?;
    wait_for_sync_started(reader, sync_id, "indexing policy restarted sync").await?;
    wait_for_sync_running_after_reconnect(reader, "indexing policy restarted sync").await?;

    wait_until_searchable(
        reader,
        control.word,
        &control.newest(),
        CRAWL_AFTER_START_TIMEOUT,
        "indexing policy control after restart",
    )
    .await?;
    ExcludedRoom::watch(excluded, proxy, since_ms)
        .require_untouched(reader, "excluded room after restart")
        .await?;
    println!("indexing_policy_restart=ok");

    set_excluded(reader, &excluded.room_id, false).await?;
    wait_until_searchable(
        reader,
        excluded.word,
        &excluded.ends(),
        CRAWL_AFTER_START_TIMEOUT,
        "indexing policy enabled room",
    )
    .await?;
    println!("indexing_policy_reenable=ok");
    Ok(())
}

/// Change the room's choice and wait until Core reports it, which it does only
/// after the index writers have settled under the new policy.
async fn set_excluded(
    conn: &mut CoreConnection,
    room_id: &str,
    excluded: bool,
) -> Result<(), String> {
    wait_for_listed_room(conn, room_id).await?;
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::SetRoomIndexingOverride {
        request_id,
        room_id: room_id.to_owned(),
        preference: excluded.then_some(LocalIndexingOverride::Disable),
    }))
    .await
    .map_err(|_| format!("{LABEL}: submit indexing choice failed"))?;
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while koushi_state::disabled_indexing_rooms(&conn.snapshot()).contains(room_id) != excluded {
        if tokio::time::Instant::now() >= deadline {
            return Err(format!("{LABEL}: the indexing choice was not applied"));
        }
        let _ = tokio::time::timeout(Duration::from_millis(200), conn.recv_event()).await;
    }
    Ok(())
}
