//! #2614: inactive room history stays bounded to rooms the user opened.
//!
//! A peer account, driven by plain SDK clients with in-memory stores, creates
//! [`DEFAULT_ROOMS`] rooms and delivers synthetic messages to them; a second
//! plain-SDK device of the account under test joins them. The account under
//! test runs the real Core runtime on its encrypted SQLite stores and never
//! opens those rooms, so every event it holds arrived through Simplified
//! Sliding Sync. The scenario then checks, from content-free counters only:
//!
//! 1. `inactive_room_history_never_opened`: after the first sync settles, the
//!    rooms that were never opened hold no room-timeline events in memory
//!    (`unretained_events == 0`), while every seeded room is in the room list
//!    with an unread count. Before #2614 the same checkpoint holds the synced
//!    tail of every room.
//! 2. `inactive_room_history_fresh_traffic`: fresh peer traffic to every room
//!    raises each unread count and still leaves no resident payload.
//! 3. `inactive_room_history_lru`: with capacity 2, opening A, B, A, C and then
//!    D through `RoomCommand::SelectRoom` retains A and C; peer traffic to B
//!    does not re-admit it; capacity 0 keeps only the displayed room.
//! 4. `inactive_room_history_bounded`: with the default 20, more than 20
//!    distinct opens and revisits keep at most 20 inactive rooms, and only the
//!    retained rooms hold events.
//! 5. `inactive_room_history_local_restore`: an evicted room reopens with its
//!    stored window (seed and fresh messages, in order) and no `/messages`
//!    request.
//! 6. `inactive_room_history_restart_offline`: after a runtime restart on the
//!    same stores, with every request to the homeserver refused, an evicted
//!    room reopens from the encrypted store alone.
//!
//! Commands and snapshots go through `attach_without_events()` connections;
//! the one event connection is drained at every wait, and its unread position
//! and the runtime ring occupancy are printed at each checkpoint, so an unread
//! event stream cannot be what retains payloads.
//!
//! The peer's rooms are unencrypted (the peer devices have no persistent
//! crypto store); the account under test still persists them in its encrypted
//! SQLite store. Printed values are counts and durations only.

use std::collections::BTreeSet;

use koushi_core::timeline::RoomHistoryBudget;
use koushi_state::{RoomHistorySettings, SettingsPatch};
use matrix_sdk::ruma::api::client::room::create_room::v3::{
    Request as CreateRoomRequest, RoomPreset,
};
use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId};

use super::cleanup::cleanup_logged_in_runtime;
use super::diagnostics::QaTcpProxy;
use super::event_wait::{
    drain_queued_events_from_source, stop_sync_for_qa, subscribe_timeline_for_qa,
    wait_for_logged_in, wait_for_ready_snapshot, wait_for_room_in_room_list,
    wait_for_session_restored, wait_for_sync_running_after_reconnect, wait_for_sync_started,
    wait_for_sync_started_and_running,
};
use super::participants::{complete_new_identity_gate_for_qa, qa_data_dir};
use super::registry::{EVENT_TIMEOUT, QaConfig};
use super::{
    AccountCommand, AccountKey, AppCommand, AuthSecret, CoreCommand, CoreConnection, CoreRuntime,
    Duration, RoomCommand, SyncCommand, TimelineCommand, TimelineItem, TimelineItemId, TimelineKey,
};

const LABEL: &str = "inactive_room_history";
const DEFAULT_ROOMS: usize = 100;
const MIN_ROOMS: usize = 30;
const MAX_ROOMS: usize = 300;
const ENV_ROOMS: &str = "KOUSHI_QA_INACTIVE_HISTORY_ROOMS";
const SEED_MESSAGES: usize = 3;
const FRESH_MESSAGES: usize = 2;
/// Distinct opens in the default-capacity cycle; more than the default 20.
const DISTINCT_OPENS: usize = 25;
const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);
const SETTLE_POLL: Duration = Duration::from_millis(100);
const DRAIN_QUIET: Duration = Duration::from_millis(50);

fn body(room: usize, n: usize) -> String {
    format!("Synthetic inactive history r{room} m{n}")
}

/// Plain SDK clients standing in for the peer and for a second device of the
/// account under test. In-memory stores only; logged out at the end.
struct Seed {
    peer: matrix_sdk::Client,
    joiner: matrix_sdk::Client,
    rooms: Vec<OwnedRoomId>,
    sent: Vec<Vec<OwnedEventId>>,
}

async fn plain_client(
    homeserver: &str,
    user: &str,
    password: &str,
    label: &str,
) -> Result<matrix_sdk::Client, String> {
    let client = matrix_sdk::Client::builder()
        .homeserver_url(homeserver)
        .build()
        .await
        .map_err(|_| format!("{LABEL}: {label} client could not be built"))?;
    client
        .matrix_auth()
        .login_username(user, password)
        .initial_device_display_name("Koushi Core QA inactive history seed")
        .send()
        .await
        .map_err(|_| format!("{LABEL}: {label} login failed"))?;
    Ok(client)
}

impl Seed {
    async fn create(config: &QaConfig, rooms: usize) -> Result<Self, String> {
        let peer = plain_client(
            &config.homeserver,
            &config.user_b,
            &config.password_b,
            "peer",
        )
        .await?;
        let joiner = plain_client(
            &config.homeserver,
            &config.user_a,
            &config.password_a,
            "joiner",
        )
        .await?;
        let invitee = OwnedUserId::try_from(format!("@{}:{}", config.user_a, config.server_name))
            .map_err(|_| format!("{LABEL}: account under test has no valid user id"))?;
        let mut room_ids = Vec::with_capacity(rooms);
        for index in 0..rooms {
            let mut request = CreateRoomRequest::new();
            request.preset = Some(RoomPreset::PrivateChat);
            request.invite = vec![invitee.clone()];
            request.name = Some(format!("Synthetic inactive history {index}"));
            let room = peer
                .create_room(request)
                .await
                .map_err(|_| format!("{LABEL}: seed room {index} creation failed"))?;
            joiner
                .join_room_by_id(room.room_id())
                .await
                .map_err(|_| format!("{LABEL}: seed room {index} join failed"))?;
            room_ids.push(room.room_id().to_owned());
        }
        let mut seed = Self {
            peer,
            joiner,
            rooms: room_ids,
            sent: vec![Vec::new(); rooms],
        };
        for room in 0..rooms {
            seed.send(room, 0, SEED_MESSAGES).await?;
        }
        Ok(seed)
    }

    async fn send(&mut self, room: usize, first: usize, count: usize) -> Result<(), String> {
        let handle = self
            .peer
            .get_room(&self.rooms[room])
            .ok_or_else(|| format!("{LABEL}: peer lost seed room {room}"))?;
        for n in first..first + count {
            let response = handle
                .send(RoomMessageEventContent::text_plain(body(room, n)))
                .await
                .map_err(|_| format!("{LABEL}: peer send to room {room} failed"))?;
            self.sent[room].push(response.response.event_id);
        }
        Ok(())
    }

    fn expected_window(&self, room: usize) -> &[OwnedEventId] {
        // First sync carries only the latest seed event; the two fresh rounds
        // then deliver the rest of the required window.
        &self.sent[room][SEED_MESSAGES - 1..SEED_MESSAGES + FRESH_MESSAGES]
    }

    async fn logout(self) {
        let _ = self.peer.matrix_auth().logout().await;
        let _ = self.joiner.matrix_auth().logout().await;
    }
}

/// The account under test: one drained event connection, one command and
/// snapshot connection without events.
struct Session {
    runtime: CoreRuntime,
    events: CoreConnection,
    commands: CoreConnection,
    account: AccountKey,
}

impl Session {
    fn key(&self, room: &OwnedRoomId) -> TimelineKey {
        TimelineKey::room(self.account.clone(), room.as_str())
    }

    async fn drain(&mut self, label: &str) -> Result<(), String> {
        drain_queued_events_from_source(&mut self.events, label, DRAIN_QUIET, EVENT_TIMEOUT).await
    }

    async fn retention(&self) -> Result<koushi_core::search::EventCacheRetentionCounters, String> {
        self.runtime
            .retention_diagnostics_probe()
            .sample()
            .await
            .map(|sample| sample.event_cache)
            .ok_or_else(|| format!("{LABEL}: retention sample unavailable"))
    }

    /// Poll the payload owner until `done`, draining events between samples.
    async fn settle(
        &mut self,
        label: &str,
        done: impl Fn(&koushi_core::search::EventCacheRetentionCounters) -> bool,
    ) -> Result<koushi_core::search::EventCacheRetentionCounters, String> {
        let deadline = tokio::time::Instant::now() + SETTLE_TIMEOUT;
        loop {
            self.drain(label).await?;
            let sample = self.retention().await?;
            if done(&sample) {
                return Ok(sample);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "{LABEL}: {label}: payload owner never settled: {}",
                    counters_line(&sample)
                ));
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }

    /// One content-free checkpoint line: payload owner, budget, actors and
    /// event queues (queue depth is read before the drain that follows).
    async fn checkpoint(&mut self, name: &str) -> Result<(), String> {
        let queue = self.runtime.event_queue_diagnostics();
        let unread = self.events.event_receiver_diagnostics();
        let counters = self.retention().await?;
        let budget = RoomHistoryBudget::global().diagnostics();
        let actors = self
            .runtime
            .timeline_residency_probe()
            .sample()
            .await
            .map(|sample| sample.resident_room_actors.to_string())
            .unwrap_or_else(|| "missing".to_owned());
        eprintln!(
            "{LABEL}: checkpoint={name} {} budget_capacity={} budget_inactive={} \
             budget_foreground={} admissions={} hits={} misses={} evictions={} \
             resident_room_actors={actors} event_ring={}/{} event_receivers={} \
             drained_reader_unread={}",
            counters_line(&counters),
            budget.capacity,
            budget.inactive_retained,
            budget.foreground,
            budget.admissions,
            budget.hits,
            budget.misses,
            budget.evictions,
            queue.retained_events,
            queue.capacity_events,
            queue.receiver_count,
            unread.unread_position_distance_events,
        );
        self.drain(name).await
    }

    async fn set_capacity(&mut self, capacity: u32) -> Result<(), String> {
        let request_id = self.commands.next_request_id();
        self.commands
            .command(CoreCommand::App(AppCommand::UpdateSettings {
                request_id,
                patch: SettingsPatch {
                    room_history: Some(RoomHistorySettings {
                        inactive_room_capacity: capacity,
                    }),
                    ..SettingsPatch::default()
                },
            }))
            .await
            .map_err(|e| format!("{LABEL}: submit capacity {capacity} failed: {e}"))?;
        let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
        while RoomHistoryBudget::global().capacity() != capacity {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("{LABEL}: capacity {capacity} was never applied"));
            }
            self.drain("capacity").await?;
            tokio::time::sleep(SETTLE_POLL).await;
        }
        Ok(())
    }

    /// Committed foreground navigation, as the renderer issues it. Returns the
    /// wall time until the budget admitted the room.
    async fn open(&mut self, room: &OwnedRoomId) -> Result<u64, String> {
        let key = self.key(room);
        let started = std::time::Instant::now();
        let request_id = self.commands.next_request_id();
        self.commands
            .command(CoreCommand::Room(RoomCommand::SelectRoom {
                request_id,
                room_id: room.to_string(),
            }))
            .await
            .map_err(|e| format!("{LABEL}: submit room selection failed: {e}"))?;
        let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
        loop {
            let displayed = self
                .commands
                .snapshot()
                .navigation
                .active_room_id
                .as_deref()
                == Some(room.as_str());
            if displayed && RoomHistoryBudget::global().is_foreground(&key) {
                return Ok(started.elapsed().as_millis() as u64);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "{LABEL}: a selected room was never admitted (displayed={displayed})"
                ));
            }
            self.drain("open").await?;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// 1 while Core displays a room the budget never admitted, else 0.
    fn displayed_rooms(&self) -> u64 {
        u64::from(self.commands.snapshot().navigation.active_room_id.is_some())
    }

    fn displayed_seeded(&self, rooms: &[OwnedRoomId]) -> bool {
        self.commands
            .snapshot()
            .navigation
            .active_room_id
            .as_deref()
            .is_some_and(|active| rooms.iter().any(|room| room.as_str() == active))
    }

    /// The account's retained inactive rooms, most recent first.
    fn inactive(&self) -> Vec<String> {
        RoomHistoryBudget::global()
            .inactive_keys()
            .into_iter()
            .filter(|key| key.account_key == self.account)
            .map(|key| key.room_id().to_owned())
            .collect()
    }

    fn unread(&self, room: &OwnedRoomId) -> Option<u64> {
        self.commands
            .snapshot()
            .rooms
            .iter()
            .find(|summary| summary.room_id == room.as_str())
            .map(|summary| summary.unread_count)
    }

    async fn wait_for_unread(
        &mut self,
        label: &str,
        rooms: &[OwnedRoomId],
        at_least: impl Fn(usize) -> u64,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + SETTLE_TIMEOUT;
        loop {
            let short = rooms
                .iter()
                .enumerate()
                .filter(|(index, room)| self.unread(room).is_none_or(|n| n < at_least(*index)))
                .count();
            if short == 0 {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                let pairs: Vec<String> = rooms
                    .iter()
                    .enumerate()
                    .map(|(index, room)| {
                        format!(
                            "{}/{}",
                            at_least(index),
                            self.unread(room)
                                .map_or("none".to_owned(), |n| n.to_string())
                        )
                    })
                    .collect();
                return Err(format!(
                    "{LABEL}: {label}: {short} of {} rooms never reached their unread count \
                     (wanted/observed: {})",
                    rooms.len(),
                    pairs.join(" ")
                ));
            }
            self.drain(label).await?;
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }

    /// Subscribe like the renderer, read the initial window, then release it.
    async fn initial_window(&mut self, room: &OwnedRoomId) -> Result<Vec<TimelineItem>, String> {
        let key = self.key(room);
        let items = subscribe_timeline_for_qa(&mut self.events, &key, LABEL).await?;
        let request_id = self.commands.next_request_id();
        self.commands
            .command(CoreCommand::Timeline(TimelineCommand::Unsubscribe {
                request_id,
                key,
            }))
            .await
            .map_err(|e| format!("{LABEL}: submit unsubscribe failed: {e}"))?;
        Ok(items)
    }
}

fn counters_line(counters: &koushi_core::search::EventCacheRetentionCounters) -> String {
    format!(
        "rooms={} events={} unloaded_rooms={} retained_rooms={} \
         unretained_rooms_with_events={} unretained_idle_rooms_with_events={} \
         unretained_events={} zero_subscriber_rooms_with_events={} unloads={} rehydrations={}",
        counters.rooms,
        counters.events,
        counters.unloaded_rooms,
        counters.retained_rooms,
        counters.unretained_rooms_with_events,
        counters.unretained_idle_rooms_with_events,
        counters.unretained_events,
        counters.zero_subscriber_rooms_with_events,
        counters.history_unloads,
        counters.history_rehydrations,
    )
}

/// Preserve order and multiplicity while ignoring unrelated timeline items.
fn window_has_history(items: &[TimelineItem], expected: &[OwnedEventId]) -> bool {
    let expected: Vec<_> = expected.iter().map(|id| id.as_str()).collect();
    items
        .iter()
        .filter_map(|item| match &item.id {
            TimelineItemId::Event { event_id } => Some(event_id.as_str()),
            _ => None,
        })
        .filter(|id| expected.contains(id))
        .eq(expected.iter().copied())
}

fn percentile(mut values: Vec<u64>, pct: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    values[((values.len() - 1) * pct) / 100]
}

async fn login(config: &QaConfig, runtime: CoreRuntime) -> Result<Session, String> {
    let mut events = runtime.attach();
    let login_id = events.next_request_id();
    events
        .command(CoreCommand::Account(AccountCommand::LoginPassword {
            request_id: login_id,
            request: koushi_state::LoginRequest {
                homeserver: config.homeserver.clone(),
                username: config.user_a.clone(),
                password: AuthSecret::new(config.password_a.clone()),
                device_display_name: Some("Koushi Core QA Inactive History".to_owned()),
            },
            platform: koushi_state::DisplayPlatform::Linux,
        }))
        .await
        .map_err(|e| format!("{LABEL}: submit login failed: {e}"))?;
    complete_new_identity_gate_for_qa(&mut events, &config.password_a).await?;
    let account = wait_for_logged_in(&mut events, login_id, "inactive history login").await?;
    wait_for_ready_snapshot(&mut events, "inactive history Ready").await?;
    Ok(Session {
        commands: runtime.attach_without_events(),
        runtime,
        events,
        account,
    })
}

async fn start_sync(session: &mut Session, label: &str) -> Result<(), String> {
    let sync_id = session.events.next_request_id();
    session
        .events
        .command(CoreCommand::Sync(SyncCommand::Start {
            request_id: sync_id,
        }))
        .await
        .map_err(|e| format!("{label}: submit sync start failed: {e}"))?;
    wait_for_sync_started_and_running(&mut session.events, sync_id, label).await
}

pub(super) async fn run_inactive_room_history_scenario(config: &QaConfig) -> Result<(), String> {
    let rooms = std::env::var(ENV_ROOMS)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(DEFAULT_ROOMS)
        .clamp(MIN_ROOMS, MAX_ROOMS);

    let seed_started = std::time::Instant::now();
    let mut seed = Seed::create(config, rooms).await?;
    eprintln!(
        "{LABEL}: seeded rooms={rooms} messages_per_room={SEED_MESSAGES} seed_ms={}",
        seed_started.elapsed().as_millis()
    );

    let proxy = QaTcpProxy::start(&config.homeserver)
        .map_err(|_| format!("{LABEL}: proxy setup failed"))?;
    let proxied = config.with_homeserver(proxy.homeserver_url());
    let data_dir = qa_data_dir("inactive-room-history");
    let runtime = CoreRuntime::start_with_data_dir(data_dir.clone());
    let mut session = login(&proxied, runtime).await?;
    start_sync(&mut session, "inactive history sync").await?;
    let room_ids = seed.rooms.clone();

    // 1. Never-opened rooms: synced, listed with unread counts, no payload.
    session
        .wait_for_unread("first sync", &room_ids, |_| 1)
        .await?;
    session.checkpoint("first_sync").await?;
    // Core may display a room on its own at startup. That is not a user open:
    // it is never admitted, and its live subscriber owns its working set, so
    // it is the only room allowed to hold events here.
    let displayed = session.displayed_rooms();
    eprintln!(
        "{LABEL}: startup_displayed_rooms={displayed} startup_displayed_is_seeded={}",
        session.displayed_seeded(&room_ids)
    );
    let never_opened = session
        .settle("never opened", |c| {
            c.unretained_idle_rooms_with_events == 0 && c.unretained_rooms_with_events <= displayed
        })
        .await?;
    session.checkpoint("never_opened_settled").await?;
    if never_opened.unloaded_rooms + displayed < rooms as u64 {
        return Err(format!(
            "{LABEL}: fewer unloaded rooms than seeded rooms: {}",
            counters_line(&never_opened)
        ));
    }
    println!("inactive_room_history_never_opened=ok");

    // 2. Fresh traffic to every room: unread counts rise, payload stays at zero.
    let before: Vec<u64> = room_ids
        .iter()
        .map(|room| session.unread(room).unwrap_or(0))
        .collect();
    // One message per room per round, each round awaited: the room list
    // syncs with a timeline limit of one, so two messages in one sync window
    // would leave the earlier one behind a gap the client cannot count. Every
    // room is unloaded between rounds, so the second round's count runs on a
    // rehydrated room that must keep the first round's unread event.
    for round in 0..FRESH_MESSAGES {
        for room in 0..room_ids.len() {
            seed.send(room, SEED_MESSAGES + round, 1).await?;
        }
        session
            .wait_for_unread("fresh traffic", &room_ids, |index| {
                before[index] + round as u64 + 1
            })
            .await?;
        let displayed = session.displayed_rooms();
        session
            .settle("fresh traffic round", |c| {
                c.unretained_idle_rooms_with_events == 0
                    && c.unretained_rooms_with_events <= displayed
            })
            .await?;
    }
    session.checkpoint("fresh_traffic").await?;
    let displayed = session.displayed_rooms();
    session
        .settle("fresh traffic", |c| {
            c.unretained_idle_rooms_with_events == 0 && c.unretained_rooms_with_events <= displayed
        })
        .await?;
    session.checkpoint("fresh_traffic_settled").await?;
    println!("inactive_room_history_fresh_traffic=ok");

    // 3. LRU rules through committed navigation: capacity 2, A B A C, then D.
    session.set_capacity(2).await?;
    let [a, b, c, d] = [0usize, 1, 2, 3].map(|index| room_ids[index].clone());
    for room in [&a, &b, &a, &c, &d] {
        session.open(room).await?;
    }
    let expected = vec![c.to_string(), a.to_string()];
    if session.inactive() != expected {
        return Err(format!(
            "{LABEL}: capacity 2 after A B A C D retained the wrong rooms (count={})",
            session.inactive().len()
        ));
    }
    session
        .settle("capacity two", |c| {
            c.retained_rooms == 3 && c.unretained_rooms_with_events == 0
        })
        .await?;
    // Background traffic to B must not re-admit it.
    let b_unread = session.unread(&b).unwrap_or(0);
    seed.send(1, SEED_MESSAGES + FRESH_MESSAGES, 1).await?;
    session
        .wait_for_unread("background to B", std::slice::from_ref(&b), |_| {
            b_unread + 1
        })
        .await?;
    session
        .settle("background to B", |c| {
            c.retained_rooms == 3 && c.unretained_rooms_with_events == 0
        })
        .await?;
    if session.inactive() != expected {
        return Err(format!(
            "{LABEL}: background traffic changed the retained rooms"
        ));
    }
    session.checkpoint("capacity_two").await?;
    // Capacity 0: only the displayed room keeps history.
    session.set_capacity(0).await?;
    session
        .settle("capacity zero", |c| {
            c.retained_rooms == 1 && c.unretained_rooms_with_events == 0
        })
        .await?;
    if !session.inactive().is_empty() {
        return Err(format!("{LABEL}: capacity 0 kept inactive rooms"));
    }
    session.checkpoint("capacity_zero").await?;
    println!("inactive_room_history_lru=ok");

    // 4. Default 20 with more than 20 distinct opens and revisits, twice.
    session
        .set_capacity(RoomHistorySettings::DEFAULT_INACTIVE_ROOM_CAPACITY)
        .await?;
    let budget_capacity = RoomHistorySettings::DEFAULT_INACTIVE_ROOM_CAPACITY as usize;
    let cycle: Vec<OwnedRoomId> = room_ids[4..4 + DISTINCT_OPENS].to_vec();
    let mut cold_opens = Vec::new();
    let mut warm_opens = Vec::new();
    for round in 0..2 {
        for room in &cycle {
            let warm = session.inactive().contains(&room.to_string());
            let ms = session.open(room).await?;
            if warm {
                warm_opens.push(ms)
            } else {
                cold_opens.push(ms)
            }
        }
        // Revisit the most recently left rooms.
        for room in cycle.iter().rev().skip(1).take(5) {
            let warm = session.inactive().contains(&room.to_string());
            let ms = session.open(room).await?;
            if warm {
                warm_opens.push(ms)
            } else {
                cold_opens.push(ms)
            }
        }
        let inactive = session.inactive();
        let distinct: BTreeSet<&String> = inactive.iter().collect();
        if inactive.len() > budget_capacity || distinct.len() != inactive.len() {
            return Err(format!(
                "{LABEL}: round {round} kept {} inactive rooms (capacity {budget_capacity})",
                inactive.len()
            ));
        }
        let retained = inactive.len() as u64 + 1;
        session
            .settle("default capacity", |c| {
                c.retained_rooms == retained && c.unretained_rooms_with_events == 0
            })
            .await?;
        session
            .checkpoint(&format!("default_capacity_round_{round}"))
            .await?;
    }
    eprintln!(
        "{LABEL}: open_to_admission cold n={} p50={}ms p95={}ms warm n={} p50={}ms p95={}ms",
        cold_opens.len(),
        percentile(cold_opens.clone(), 50),
        percentile(cold_opens, 95),
        warm_opens.len(),
        percentile(warm_opens.clone(), 50),
        percentile(warm_opens, 95),
    );
    println!("inactive_room_history_bounded=ok");

    // 5. An evicted room reopens from the local store without `/messages`.
    // Rooms opened in the cycle that the budget has since evicted.
    let retained_now = session.inactive();
    let evicted_rooms: Vec<usize> = (4..4 + DISTINCT_OPENS)
        .filter(|index| !retained_now.contains(&room_ids[*index].to_string()))
        .filter(|index| room_ids[*index] != *cycle.last().expect("cycle"))
        .filter(|index| room_ids[*index] != *cycle.iter().rev().nth(1).expect("cycle"))
        .collect();
    if evicted_rooms.len() < 2 {
        return Err(format!(
            "{LABEL}: expected evicted rooms after the cycle, found {}",
            evicted_rooms.len()
        ));
    }
    let evicted_index = evicted_rooms[0];
    let evicted = room_ids[evicted_index].clone();
    // The first reopen may still resolve a genuine gap left by the room
    // list's limited first sync; it is counted, not asserted. The room is
    // then evicted again, and the second reopen must be served by the store.
    let messages_before = proxy.room_messages_forwarded_count()?;
    session.open(&evicted).await?;
    let first_items = session.initial_window(&evicted).await?;
    session.drain("first reopen").await?;
    let first_requests = proxy.room_messages_forwarded_count()? - messages_before;
    let other = room_ids[4 + DISTINCT_OPENS + 2].clone();
    session.open(&other).await?;
    session.set_capacity(0).await?;
    session
        .settle("evict again", |c| {
            c.retained_rooms == 1 && c.unretained_rooms_with_events == 0
        })
        .await?;
    session
        .set_capacity(RoomHistorySettings::DEFAULT_INACTIVE_ROOM_CAPACITY)
        .await?;
    let messages_before = proxy.room_messages_forwarded_count()?;
    session.open(&evicted).await?;
    let items = session.initial_window(&evicted).await?;
    session.drain("second reopen").await?;
    let second_requests = proxy.room_messages_forwarded_count()? - messages_before;
    eprintln!(
        "{LABEL}: evicted_reopen first_window_complete={} first_room_messages_requests={first_requests} \
         second_window_complete={} second_room_messages_requests={second_requests} items={}",
        window_has_history(&first_items, seed.expected_window(evicted_index)),
        window_has_history(&items, seed.expected_window(evicted_index)),
        items.len()
    );
    if !window_has_history(&items, seed.expected_window(evicted_index)) || second_requests != 0 {
        return Err(format!(
            "{LABEL}: evicted room reopen: complete_window={} room_messages_requests={second_requests}",
            window_has_history(&items, seed.expected_window(evicted_index)),
        ));
    }
    session.checkpoint("local_restore").await?;
    println!("inactive_room_history_local_restore=ok");

    // 6. Restart on the same stores, with every homeserver request refused.
    stop_sync_for_qa(&mut session.events, "inactive history stop before restart").await?;
    let Session {
        runtime,
        account,
        events,
        commands,
    } = session;
    drop(events);
    drop(commands);
    tokio::time::timeout(EVENT_TIMEOUT, runtime.shutdown())
        .await
        .map_err(|_| format!("{LABEL}: timed out shutting down the first runtime"))?;
    if RoomHistoryBudget::global().diagnostics().inactive_retained != 0 {
        return Err(format!("{LABEL}: the budget outlived the account runtime"));
    }
    // Every sliding-sync response is withheld, then the network is cut: the
    // restored session hears nothing from the server, so the room list and
    // the reopened window can only come from the encrypted local stores.
    proxy.hold_sliding_sync_responses();
    let restored_runtime = CoreRuntime::start_with_data_dir(data_dir);
    let mut events = restored_runtime.attach();
    let restore_id = events.next_request_id();
    events
        .command(CoreCommand::Account(AccountCommand::RestoreSession {
            request_id: restore_id,
            account_key: account.clone(),
        }))
        .await
        .map_err(|e| format!("{LABEL}: submit restore failed: {e}"))?;
    wait_for_session_restored(
        &mut events,
        restore_id,
        &account,
        "inactive history restore",
    )
    .await?;
    wait_for_ready_snapshot(&mut events, "inactive history restored Ready").await?;
    let mut restored = Session {
        commands: restored_runtime.attach_without_events(),
        runtime: restored_runtime,
        events,
        account,
    };
    let offline_index = evicted_rooms[1];
    let offline_room = room_ids[offline_index].clone();
    let sync_id = restored.events.next_request_id();
    restored
        .events
        .command(CoreCommand::Sync(SyncCommand::Start {
            request_id: sync_id,
        }))
        .await
        .map_err(|e| format!("{LABEL}: submit restored sync start failed: {e}"))?;
    wait_for_sync_started(
        &mut restored.events,
        sync_id,
        "inactive history restored sync",
    )
    .await?;
    let held_deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while proxy.sliding_sync_responses_held_count() == 0 {
        if tokio::time::Instant::now() >= held_deadline {
            return Err(format!(
                "{LABEL}: the restored session never issued a sync request"
            ));
        }
        tokio::time::sleep(SETTLE_POLL).await;
    }
    proxy.disable();
    wait_for_room_in_room_list(
        &mut restored.events,
        offline_room.as_str(),
        "inactive history cached room list",
    )
    .await?;
    // The restart begins with an empty budget: the room caches the restore
    // created from the store hold no payload once that work settles.
    restored
        .settle("restart", |c| c.unretained_idle_rooms_with_events == 0)
        .await?;
    restored.checkpoint("restart_settled").await?;
    restored.open(&offline_room).await?;
    let items = restored.initial_window(&offline_room).await?;
    if !window_has_history(&items, seed.expected_window(offline_index)) {
        return Err(format!(
            "{LABEL}: offline reopen after restart missed stored history (items={})",
            items.len()
        ));
    }
    restored
        .settle("restart reopen", |c| {
            c.unretained_idle_rooms_with_events == 0 && c.retained_rooms == 1
        })
        .await?;
    restored.checkpoint("restart_offline").await?;
    println!("inactive_room_history_restart_offline=ok");
    println!("inactive_room_history=ok");

    proxy.enable();
    proxy.release_sliding_sync_responses();
    wait_for_sync_running_after_reconnect(&mut restored.events, "inactive history reconnect")
        .await?;
    let Session {
        runtime,
        events,
        account,
        commands,
    } = restored;
    drop(commands);
    cleanup_logged_in_runtime(events, runtime, account, "inactive history cleanup").await?;
    seed.logout().await;
    Ok(())
}
