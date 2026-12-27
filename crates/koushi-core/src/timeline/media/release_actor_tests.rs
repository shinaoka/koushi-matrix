//! #2545 stage 5 ("Prove ownership"): the reply-quote executor driven end to
//! end. A live `TimelineActor` (mock homeserver, real SDK timeline, real
//! managed cache under a temporary data dir) receives the display demand
//! service's commands from a real `DisplayDemandCore`; its tickets report back
//! to that core. The actor's own bookkeeping is read through
//! `TestReplyQuoteProbe`, the publications through its action and event
//! streams, and the pins through the process-wide pin registry.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use koushi_protocol::display_demand as wire;
use koushi_protocol::event::{CoreEvent, TimelineEvent};
use koushi_protocol::ids::{AccountKey, TimelineKey};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, SessionInfo, TimelineMediaDownloadState};
use matrix_sdk::ruma::events::room::message::{
    ImageMessageEventContent, MessageType, RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::{OwnedMxcUri, event_id, room_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc, oneshot};
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex},
};

use super::super::actor::{TimelineActor, TimelineActorHandle, TimelineActorMessage};
use super::super::item_projection::sanitize_matrix_id_for_path;
use super::super::media_cache_budget;
use super::super::relay::koushi_timeline_builder;
use super::super::test_support::{fake_rid, live_tail_test_manager};
use super::{REPLY_QUOTE_PREVIEW_SELECTION, ReplyQuoteProbe, managed_media_download_entry};
use crate::display_demand::{JobId, TaskOutcome};
use crate::display_demand_service::{DisplayDemandCore, DisplayExecutorCommand, JobReport};
use crate::link_preview::LinkPreviewContext;

const IMG: &str = "$quoted-image:example.invalid";
const REPLY: &str = "$quoting-reply:example.invalid";
const WAIT: Duration = Duration::from_secs(10);
const T0: Duration = Duration::ZERO;

/// Distinct bytes per source version: a PNG signature and a version tag.
fn bytes_of(version: &str) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(format!("quote-preview-{version}-").as_bytes());
    bytes.resize(256, version.as_bytes()[0]);
    bytes
}

fn mxc(version: &str) -> OwnedMxcUri {
    OwnedMxcUri::from(format!("mxc://example.invalid/{version}media"))
}

/// A media response held until released (a paused disk writer: the worker
/// waits in its download, before it writes anything). Served over a dedicated
/// async TCP listener via a 307 redirect so the mock homeserver stays free for
/// concurrent sync requests while the download is paused.
struct HeldMedia {
    entered: Option<oneshot::Receiver<()>>,
    release: Mutex<Option<oneshot::Sender<()>>>,
    server: crate::executor::JoinHandle<()>,
}

impl HeldMedia {
    fn release(&self) {
        if let Some(sender) = self.release.lock().unwrap().take() {
            let _ = sender.send(());
        }
    }

    async fn entered(&mut self) {
        tokio::time::timeout(WAIT, self.entered.take().expect("awaited once"))
            .await
            .expect("the worker reaches the held download")
            .expect("the responder signals entry");
    }
}

impl Drop for HeldMedia {
    fn drop(&mut self) {
        self.release();
        self.server.abort();
    }
}

async fn serve_media(server: &MatrixMockServer, version: &str) {
    Mock::given(method("GET"))
        .and(path_regex(format!(
            r"/(thumbnail|download)/example\.invalid/{version}media"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_raw(bytes_of(version), "image/png"))
        .mount(server.server())
        .await;
}

async fn hold_media(server: &MatrixMockServer, version: &str) -> HeldMedia {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind held media listener");
    let addr = listener.local_addr().expect("held media listener address");
    let (entered_tx, entered) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let body = bytes_of(version);
    let server_task = crate::executor::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let mut request = [0_u8; 1024];
        let _ = stream.read(&mut request).await;
        let _ = entered_tx.send(());
        let _ = release_rx.await;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes()).await;
        let _ = stream.write_all(&body).await;
        let _ = stream.shutdown().await;
    });
    Mock::given(method("GET"))
        .and(path_regex(format!(
            r"/(thumbnail|download)/example\.invalid/{version}media"
        )))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("http://{addr}/{version}media")),
        )
        .mount(server.server())
        .await;
    HeldMedia {
        entered: Some(entered),
        release: Mutex::new(Some(release_tx)),
        server: server_task,
    }
}

/// A ledger-driven actor: the real core issues the commands, the real actor
/// runs them, and the actor's tickets report back to the core.
struct QuoteFixture {
    server: MatrixMockServer,
    client: matrix_sdk::Client,
    factory: EventFactory,
    timeline: Arc<matrix_sdk_ui::timeline::Timeline>,
    key: TimelineKey,
    actor: TimelineActorHandle,
    actions: mpsc::Receiver<Vec<AppAction>>,
    events: broadcast::Receiver<CoreEvent>,
    data_dir: tempfile::TempDir,
    core: DisplayDemandCore,
    reports: mpsc::UnboundedReceiver<JobReport>,
    connection: wire::DisplayRendererConnectionId,
    view: Option<wire::DisplayViewId>,
    view_generations: Option<(u64, u64)>,
    revision: u64,
    attachment: u64,
    /// Every report the core received, in order.
    settled: Vec<(JobId, TaskOutcome)>,
    /// Every quote state the actor published for `IMG`, in order.
    published: Vec<TimelineMediaDownloadState>,
    /// `MediaDownloadCompleted` events the actor emitted for `IMG`.
    completed_events: usize,
    /// `TimelineEvent::ItemsUpdated` batches emitted by the actor.
    batches_committed: usize,
    drain: crate::executor::JoinHandle<()>,
}

impl Drop for QuoteFixture {
    fn drop(&mut self) {
        self.drain.abort();
    }
}

impl QuoteFixture {
    async fn new() -> Self {
        let server = MatrixMockServer::new().await;
        let client = server
            .client_builder()
            .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
            .build()
            .await;
        let room_id = room_id!("!quote-ownership:example.invalid");
        let room = server.sync_joined_room(&client, room_id).await;
        let factory = EventFactory::new().room(room_id).sender(User::Alice);
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(
                        factory
                            .image("v1.png".to_owned(), mxc("v1"))
                            .event_id(event_id!("$quoted-image:example.invalid")),
                    )
                    .add_timeline_event(
                        factory
                            .text_msg("a reply quoting the image")
                            .reply_to(event_id!("$quoted-image:example.invalid"))
                            .event_id(event_id!("$quoting-reply:example.invalid")),
                    ),
            )
            .await;
        let timeline = Arc::new(
            koushi_timeline_builder(
                &room,
                TimelineFocus::Live {
                    hide_threaded_events: false,
                },
            )
            .build()
            .await
            .expect("live timeline"),
        );
        let session = Arc::new(MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: server.uri(),
                user_id: User::Alice.to_string(),
                device_id: "SYNTHETIC".into(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        ));
        let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
        let data_dir = tempfile::tempdir().expect("temporary data dir");
        let mut manager = live_tail_test_manager(Default::default());
        let (action_tx, actions) = mpsc::channel(256);
        manager.action_tx = action_tx;
        manager.event_tx = broadcast::channel(1024).0;
        let events = manager.event_tx.subscribe();
        let actor_generation = manager
            .timeline_actor_generations
            .activate_after_quiescence(&key)
            .await
            .generation;
        let actor = TimelineActor::spawn_unclaimed(
            key.clone(),
            Arc::clone(&timeline),
            session,
            fake_rid(1),
            false,
            manager.action_tx.clone(),
            manager.event_tx.clone(),
            None,
            Default::default(),
            Some(data_dir.path().to_path_buf()),
            LinkPreviewContext::default(),
            manager.account_work.clone(),
            manager.thread_root_projection_service.clone(),
            false,
            true,
            manager.timeline_actor_generations.clone(),
            actor_generation,
            None,
            Default::default(),
            manager.terminal_ingress.clone(),
            manager.msg_tx.clone(),
            None,
            Default::default(),
        )
        .await;
        // The actor reports to its manager; drain that mailbox so the actor
        // never waits on it, and keep the rest of the manager alive.
        let mut manager_rx = std::mem::replace(&mut manager.msg_rx, mpsc::channel(1).1);
        let drain = crate::executor::spawn(async move {
            let _manager = manager;
            while manager_rx.recv().await.is_some() {}
        });
        let (report_tx, reports) = mpsc::unbounded_channel();
        let mut core = DisplayDemandCore::new(report_tx);
        let (connection, _) = core.begin_connection();
        let mut fixture = Self {
            server,
            client,
            factory,
            timeline,
            key,
            actor,
            actions,
            events,
            data_dir,
            core,
            reports,
            connection,
            view: None,
            view_generations: None,
            revision: 0,
            attachment: 0,
            settled: Vec::new(),
            published: Vec::new(),
            completed_events: 0,
            batches_committed: 0,
            drain,
        };
        fixture
            .until("the quoting row is projected", |fixture| {
                fixture.quote_revision().is_some()
            })
            .await;
        fixture
    }

    fn tx(&self) -> mpsc::Sender<TimelineActorMessage> {
        self.actor.tx.clone()
    }

    async fn barrier(&self) {
        let (done, wait) = oneshot::channel();
        self.tx()
            .send(TimelineActorMessage::Barrier(done))
            .await
            .expect("actor mailbox");
        wait.await.expect("actor barrier");
    }

    async fn probe(&mut self) -> ReplyQuoteProbe {
        let (response, wait) = oneshot::channel();
        self.tx()
            .send(TimelineActorMessage::TestReplyQuoteProbe {
                quoted_event_id: IMG.to_owned(),
                response,
            })
            .await
            .expect("actor mailbox");
        let probe = wait.await.expect("actor probe");
        self.pump().await;
        probe
    }

    /// Feed every published projection to the core, deliver the core's
    /// commands to the actor and every ticket report back to the core, and
    /// record what the actor published for `IMG`.
    async fn pump(&mut self) {
        loop {
            let mut commands = Vec::new();
            while let Ok(event) = self.events.try_recv() {
                if let CoreEvent::Timeline(event) = &event {
                    if let TimelineEvent::MediaDownloadCompleted { event_id, .. } = event
                        && event_id == IMG
                    {
                        self.completed_events += 1;
                    }
                    if matches!(event, TimelineEvent::ItemsUpdated { .. }) {
                        self.batches_committed += 1;
                    }
                    commands.extend(self.core.observe_event(event));
                }
            }
            while let Ok(actions) = self.actions.try_recv() {
                for action in actions {
                    if let AppAction::ReplyQuoteThumbnailUpdated {
                        quoted_event_id,
                        state,
                        ..
                    } = action
                        && quoted_event_id == IMG
                    {
                        self.published.push(state);
                    }
                }
            }
            while let Ok(report) = self.reports.try_recv() {
                self.settled.push((report.job(), report.outcome().clone()));
                commands.extend(self.core.task_reported(report));
            }
            if commands.is_empty() {
                return;
            }
            self.deliver(commands).await;
        }
    }

    async fn deliver(&mut self, commands: Vec<DisplayExecutorCommand>) {
        for command in commands {
            self.tx()
                .send(TimelineActorMessage::DisplayExecutor(command))
                .await
                .expect("actor mailbox");
        }
        self.barrier().await;
    }

    /// Wait (bounded) until `done` holds, pumping between checks.
    async fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            self.barrier().await;
            self.pump().await;
            if done(self) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out: {what}; mirror {:?}; published {:?}",
                self.core.mirror_quote(&self.key, &Self::reply_row()),
                self.published
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn reply_row() -> String {
        crate::display_demand_service::display_row_identity(
            &koushi_protocol::event::TimelineItemId::Event {
                event_id: REPLY.to_owned(),
            },
        )
    }

    fn quote_revision(&self) -> Option<u64> {
        self.core
            .mirror_quote(&self.key, &Self::reply_row())
            .and_then(|(_, _, revision)| revision)
    }

    /// Replace the view's demand: the quoting row's quote slot when `shown`.
    async fn show_quote(&mut self, shown: bool) -> Vec<DisplayExecutorCommand> {
        let row = Self::reply_row();
        let (actor_generation, timeline_generation, revision) = self
            .core
            .mirror_quote(&self.key, &row)
            .expect("the projection is mirrored");
        let view = match self.view {
            Some(view) => view,
            None => {
                let view = self
                    .core
                    .open_view(
                        wire::OpenDisplayView {
                            connection: self.connection,
                            pane: wire::DisplayPaneId(1),
                            surface: wire::DisplaySurface::Timeline,
                            timeline: self.key.clone(),
                            actor_generation,
                            timeline_generation,
                        },
                        T0,
                    )
                    .expect("the view opens");
                self.view = Some(view);
                view
            }
        };
        self.view_generations = Some((actor_generation, timeline_generation));
        self.revision += 1;
        self.attachment += 1;
        let entries = if shown {
            vec![wire::DemandEntry {
                slot: wire::SlotKey {
                    row,
                    slot: "quote".to_owned(),
                },
                attachment: wire::DisplayAttachmentId(self.attachment),
                source_event_id: IMG.to_owned(),
                source_revision: revision.expect("the reply quotes the image"),
                purpose: wire::DisplayPurpose::QuoteThumbnail,
            }]
        } else {
            Vec::new()
        };
        let (ack, commands) = self.core.replace(
            wire::ReplaceDisplayDemand {
                view,
                actor_generation,
                timeline_generation,
                revision: self.revision,
                entries,
            },
            T0,
        );
        let ack = ack.expect("the set is accepted");
        assert!(ack.refused.is_empty(), "{ack:?}");
        commands
    }

    /// Replace the open view's demand with an empty set, even after the
    /// quoting row has left the projection mirror.
    async fn clear_demand(&mut self) -> Vec<DisplayExecutorCommand> {
        let view = self.view.expect("view is open");
        let (actor_generation, timeline_generation) =
            self.view_generations.expect("view generations recorded");
        self.revision += 1;
        let (ack, commands) = self.core.replace(
            wire::ReplaceDisplayDemand {
                view,
                actor_generation,
                timeline_generation,
                revision: self.revision,
                entries: Vec::new(),
            },
            T0,
        );
        let ack = ack.expect("the empty set is accepted");
        assert!(ack.refused.is_empty(), "{ack:?}");
        commands
    }

    /// Evict all resident rows through the real SDK timeline (`timeline.clear()`),
    /// driving the actor's real diff relay (`relay.rs`) and post-batch sweep.
    async fn evict_all_rows(&mut self) {
        let batches_before = self.batches_committed;
        self.timeline.clear().await;
        self.until("the clear batch commits through relay.rs", |fixture| {
            fixture.batches_committed > batches_before && fixture.quote_revision().is_none()
        })
        .await;
        // One barrier after the batch commits ensures the post-batch sweep in
        // `relay.rs` has finished and any emitted actions are pumped.
        self.barrier().await;
        self.pump().await;
    }

    /// Redact the quoting reply row through the mock homeserver so the last
    /// quoting row leaves the committed projection while the original media
    /// row stays resident, driving `relay.rs`'s real post-batch sweep.
    async fn redact_reply(&mut self) {
        let room_id = room_id!("!quote-ownership:example.invalid");
        let batches_before = self.batches_committed;
        self.server
            .sync_room(
                &self.client,
                JoinedRoomBuilder::new(room_id).add_timeline_event(
                    self.factory
                        .redaction(event_id!("$quoting-reply:example.invalid"))
                        .event_id(event_id!("$redact-quoting-reply:example.invalid")),
                ),
            )
            .await;
        self.until("the reply redaction commits through relay.rs", |fixture| {
            fixture.batches_committed > batches_before && fixture.quote_revision().is_none()
        })
        .await;
        self.barrier().await;
        self.pump().await;
    }

    /// Commit a real unrelated text message through the mock homeserver and
    /// SDK timeline so `relay.rs` runs a later committed batch end to end.
    async fn commit_unrelated_batch(&mut self, id: &matrix_sdk::ruma::EventId) {
        let room_id = room_id!("!quote-ownership:example.invalid");
        let batches_before = self.batches_committed;
        self.server
            .sync_room(
                &self.client,
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(self.factory.text_msg("unrelated follow-up").event_id(id)),
            )
            .await;
        self.until("the unrelated batch commits through relay.rs", |fixture| {
            fixture.batches_committed > batches_before
        })
        .await;
        self.barrier().await;
        self.pump().await;
    }

    /// Replace the image's media through an edit from the homeserver.
    async fn edit_image(&mut self, version: &str) {
        let room_id = room_id!("!quote-ownership:example.invalid");
        let new_content = RoomMessageEventContentWithoutRelation::new(MessageType::Image(
            ImageMessageEventContent::plain(format!("{version}.png"), mxc(version)),
        ));
        self.server
            .sync_room(
                &self.client,
                JoinedRoomBuilder::new(room_id).add_timeline_event(
                    self.factory
                        .image(format!("{version}.png"), mxc(version))
                        .edit(event_id!("$quoted-image:example.invalid"), new_content),
                ),
            )
            .await;
        let expected = format!("mxc://example.invalid/{version}media");
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let probe = self.probe().await;
            let current = probe.source.as_ref().map(|source| match &source.source {
                matrix_sdk::ruma::events::room::MediaSource::Plain(uri) => uri.to_string(),
                matrix_sdk::ruma::events::room::MediaSource::Encrypted(file) => {
                    file.url.to_string()
                }
            });
            if current.as_deref() == Some(expected.as_str()) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the edit to {version} never reached the actor (source {current:?})"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn preview_entry(&self) -> (String, std::path::PathBuf) {
        let room_hash = sanitize_matrix_id_for_path(self.key.room_id());
        let event_hash = sanitize_matrix_id_for_path(IMG);
        managed_media_download_entry(
            self.data_dir.path(),
            &room_hash,
            &event_hash,
            &REPLY_QUOTE_PREVIEW_SELECTION,
        )
        .expect("a managed preview entry")
    }

    fn take_ticket(commands: &[DisplayExecutorCommand]) -> Option<JobId> {
        commands.iter().find_map(|command| match command {
            DisplayExecutorCommand::Start { ticket, .. } => Some(ticket.job()),
            _ => None,
        })
    }

    fn outcome_of(&self, job: JobId) -> Vec<&TaskOutcome> {
        self.settled
            .iter()
            .filter(|(settled, _)| *settled == job)
            .map(|(_, outcome)| outcome)
            .collect()
    }

    fn ready_refs(&self) -> Vec<String> {
        self.published
            .iter()
            .filter_map(|state| match state {
                TimelineMediaDownloadState::Ready { source_ref, .. } => Some(source_ref.clone()),
                _ => None,
            })
            .collect()
    }
}

fn assert_cleared(probe: &ReplyQuoteProbe, context: &str) {
    assert_eq!(probe.task, None, "{context}: no worker");
    assert_eq!(probe.waiting_tickets, 0, "{context}: no ticket waits");
    assert!(
        !probe.interim_registered,
        "{context}: no interim registration"
    );
    assert!(!probe.kept_for_interim, "{context}: no kept mark");
    assert!(!probe.released_while_running, "{context}: no release mark");
    assert!(probe.pinned_paths.is_empty(), "{context}: no pin");
}

/// Audit item 1: a ledger `Release` that finds both a waiting ticket of a job
/// that cannot be cancelled and an interim registration. The release records
/// the quote as kept for the interim consumer and consumes the registration;
/// the batch that evicts the last quoting row runs while the worker still
/// waits; the worker's late completion then finds nothing that needs the
/// quote. State, pin and tickets are all cleared and nothing is published.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_completion_after_release_and_row_eviction_pins_nothing() {
    let mut fixture = QuoteFixture::new().await;
    let mut held = hold_media(&fixture.server, "v1").await;

    // The ledger starts the quote's job; the job cannot be cancelled.
    let commands = fixture.show_quote(true).await;
    let job = QuoteFixture::take_ticket(&commands).expect("the quote starts");
    fixture.core.ledger_mut().set_job_cancellable(job, false);
    fixture.deliver(commands).await;
    held.entered().await;
    let running = fixture.probe().await;
    let task = running.task.expect("the worker runs");

    assert_eq!(running.waiting_tickets, 1);

    // An interim consumer (the composer's staged quote) asks for it too.
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(2),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    assert!(fixture.probe().await.interim_registered);

    // The row scrolls out: the ledger releases the quote without a cancel.
    let commands = fixture.show_quote(false).await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Cancel { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;
    let released = fixture.probe().await;
    assert!(!released.interim_registered, "the registration is consumed");
    assert!(released.kept_for_interim, "the release is recorded");
    assert_eq!(released.task, Some(task), "the worker still runs");
    assert_eq!(released.waiting_tickets, 1);

    // The last quoting row leaves the projection while the worker waits.
    fixture.evict_all_rows().await;
    let evicted = fixture.probe().await;
    assert!(!evicted.quoted_by_resident_row);
    assert!(evicted.kept_for_interim, "a waiting job keeps the mark");

    // The worker resumes: its download ends, it writes the entry and its
    // completion reaches the actor late.
    let published_before = fixture.published.len();
    let events_before = fixture.completed_events;
    let (_, path) = fixture.preview_entry();
    held.release();
    fixture
        .until(
            "the worker's late completion settles its ticket",
            |fixture| !fixture.outcome_of(job).is_empty(),
        )
        .await;
    let settled = fixture.probe().await;
    assert_cleared(&settled, "after the late completion");
    assert!(
        !media_cache_budget::is_pinned(&path),
        "the dropped completion's pin is released"
    );
    assert_eq!(fixture.outcome_of(job), vec![&TaskOutcome::Cancelled]);
    assert_eq!(fixture.completed_events, events_before, "nothing published");
    assert!(
        fixture.published[published_before..]
            .iter()
            .all(|state| matches!(state, TimelineMediaDownloadState::NotRequested)),
        "{:?}",
        &fixture.published[published_before..]
    );
    let counts = fixture.core.ledger().counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.active_tasks,
            counts.retiring_tasks,
            counts.works
        ),
        (0, 0, 0, 0),
        "{counts:?}"
    );
    // A later committed batch finds nothing to sweep.
    let published_after_settle = fixture.published.len();
    fixture
        .commit_unrelated_batch(event_id!("$later-unrelated:example.invalid"))
        .await;
    assert_eq!(
        fixture.published.len(),
        published_after_settle,
        "nothing extra published by a later committed batch: {:?}",
        &fixture.published[published_after_settle..]
    );
    assert_cleared(&fixture.probe().await, "after a later committed batch");
}

/// Gap 1 (stage-5 audit): a quote published and kept through a ledger
/// `Release` for an interim consumer (while a resident row still quotes it)
/// is swept end to end by `relay.rs`'s post-batch sweep once the last
/// resident quoting row leaves, clearing both `kept_for_interim` and the
/// published `Ready` state. Removing `clear_reply_quotes_kept_past_their_consumers`
/// from `relay.rs` fails this test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quote_kept_for_an_interim_consumer_is_cleared_when_its_last_resident_row_is_evicted() {
    let mut fixture = QuoteFixture::new().await;
    serve_media(&fixture.server, "v1").await;
    let (_, path) = fixture.preview_entry();

    // The ledger starts the quote and v1 publishes Ready.
    let commands = fixture.show_quote(true).await;
    fixture.deliver(commands).await;
    fixture
        .until("v1 publishes", |fixture| !fixture.ready_refs().is_empty())
        .await;
    assert_eq!(fixture.probe().await.pinned_paths, vec![path.clone()]);

    // An interim consumer (composer / thread panel) registers for the quote.
    let ready_before_interim = fixture.ready_refs().len();
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(10),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    fixture
        .until("interim request settles", |fixture| {
            fixture.ready_refs().len() > ready_before_interim
        })
        .await;
    let interim_ready = fixture.probe().await;
    assert!(interim_ready.interim_registered);
    assert_eq!(interim_ready.task, None);

    // The row scrolls out of the viewport while remaining resident in the
    // timeline window: the ledger releases the quote, consuming the interim
    // registration and keeping the Ready state while the quoting row lives.
    let published_before_release = fixture.published.len();
    let commands = fixture.show_quote(false).await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;
    let kept = fixture.probe().await;
    assert!(kept.quoted_by_resident_row);
    assert!(!kept.interim_registered, "the registration is consumed");
    assert!(
        kept.kept_for_interim,
        "kept while a quoting row is resident"
    );
    assert_eq!(kept.pinned_paths, vec![path.clone()]);
    assert!(
        fixture.published[published_before_release..].is_empty(),
        "Ready state is kept while the quoting row is resident: {:?}",
        &fixture.published[published_before_release..]
    );

    // A committed batch evicts the last resident quoting row: the post-batch
    // sweep in `relay.rs` clears `kept_for_interim`, the pin, and publishes
    // `NotRequested` with no further `Release`.
    let published_before_eviction = fixture.published.len();
    fixture.evict_all_rows().await;
    let evicted = fixture.probe().await;
    assert!(!evicted.quoted_by_resident_row);
    assert_cleared(&evicted, "after last quoting row leaves");
    assert!(!media_cache_budget::is_pinned(&path));
    assert_eq!(
        &fixture.published[published_before_eviction..],
        &[TimelineMediaDownloadState::NotRequested],
        "the published Ready state is cleared by the batch sweep"
    );
}

async fn setup_kept_reply_quote() -> (QuoteFixture, std::path::PathBuf) {
    let mut fixture = QuoteFixture::new().await;
    serve_media(&fixture.server, "v1").await;
    let (_, path_on_disk) = fixture.preview_entry();

    // The ledger starts the quote and v1 publishes Ready.
    let commands = fixture.show_quote(true).await;
    fixture.deliver(commands).await;
    fixture
        .until("v1 publishes", |fixture| !fixture.ready_refs().is_empty())
        .await;
    assert_eq!(
        fixture.probe().await.pinned_paths,
        vec![path_on_disk.clone()]
    );

    // An interim consumer (composer / thread panel) registers for the quote.
    let ready_before_interim = fixture.ready_refs().len();
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(10),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    fixture
        .until("interim request settles", |fixture| {
            fixture.ready_refs().len() > ready_before_interim
        })
        .await;
    let interim_ready = fixture.probe().await;
    assert!(interim_ready.interim_registered);
    assert_eq!(interim_ready.task, None);

    // The row scrolls out of the viewport while remaining resident in the
    // timeline window: the ledger releases the quote, consuming the interim
    // registration and keeping the Ready state while the quoting row lives.
    let published_before_release = fixture.published.len();
    let commands = fixture.show_quote(false).await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;
    let kept = fixture.probe().await;
    assert!(kept.quoted_by_resident_row);
    assert!(!kept.interim_registered, "the registration is consumed");
    assert!(
        kept.kept_for_interim,
        "kept while a quoting row is resident"
    );
    assert_eq!(kept.pinned_paths, vec![path_on_disk.clone()]);
    assert!(
        fixture.published[published_before_release..].is_empty(),
        "Ready state is kept while the quoting row is resident: {:?}",
        &fixture.published[published_before_release..]
    );

    (fixture, path_on_disk)
}

async fn check_recovery_quote_sweep(path: super::TestQuoteRecovery) {
    let (mut fixture, path_on_disk) = setup_kept_reply_quote().await;

    for remove_row in [false, true] {
        let before = fixture.published.len();
        let (response, result) = oneshot::channel();
        fixture
            .tx()
            .send(TimelineActorMessage::TestRecoverReplyQuote {
                path,
                remove_row,
                renew_interim: false,
                quoted_event_id: IMG.to_owned(),
                response,
            })
            .await
            .expect("actor mailbox");
        let probe = tokio::time::timeout(WAIT, result)
            .await
            .expect("recovery timeout")
            .expect("recovery probe");
        fixture.pump().await;
        if remove_row {
            assert!(!probe.quoted_by_resident_row);
            assert!(!probe.resident_media_row);
            assert_cleared(&probe, "after recovery");
            assert!(!media_cache_budget::is_pinned(&path_on_disk));
            assert_eq!(
                &fixture.published[before..],
                &[TimelineMediaDownloadState::NotRequested]
            );
        } else {
            assert!(probe.quoted_by_resident_row && probe.kept_for_interim);
            assert_eq!(probe.pinned_paths, vec![path_on_disk.clone()]);
            assert!(media_cache_budget::is_pinned(&path_on_disk));
            assert_eq!(fixture.published.len(), before);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overflow_recovery_sweeps_reply_quotes() {
    check_recovery_quote_sweep(super::TestQuoteRecovery::Overflow).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_queue_recovery_sweeps_reply_quotes() {
    check_recovery_quote_sweep(super::TestQuoteRecovery::SendQueue).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initial_items_replay_sweeps_reply_quotes() {
    check_recovery_quote_sweep(super::TestQuoteRecovery::Replay).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initial_items_replay_preserves_pin_for_off_window_quote_with_renewed_interim_consumer() {
    let (mut fixture, path_on_disk) = setup_kept_reply_quote().await;
    let before = fixture.published.len();
    assert!(matches!(
        fixture.published.last(),
        Some(TimelineMediaDownloadState::Ready { .. })
    ));

    let (response, result) = oneshot::channel();
    fixture
        .tx()
        .send(TimelineActorMessage::TestRecoverReplyQuote {
            path: super::TestQuoteRecovery::Replay,
            remove_row: true,
            renew_interim: true,
            quoted_event_id: IMG.to_owned(),
            response,
        })
        .await
        .expect("actor mailbox");
    let probe = tokio::time::timeout(WAIT, result)
        .await
        .expect("recovery timeout")
        .expect("recovery probe");
    fixture.pump().await;

    assert!(!probe.quoted_by_resident_row);
    assert!(!probe.resident_media_row);
    assert!(probe.kept_for_interim);
    assert!(probe.interim_registered);
    assert_eq!(probe.pinned_paths, vec![path_on_disk.clone()]);
    assert!(media_cache_budget::is_pinned(&path_on_disk));
    assert_eq!(fixture.published.len(), before);
    assert!(matches!(
        fixture.published.last(),
        Some(TimelineMediaDownloadState::Ready { .. })
    ));
}

/// Regression (#2567): if `Release` consumes an interim registration while the
/// quoting row is resident, and the last quoting row then leaves while the
/// original media row stays resident (with no renewed interim registration and
/// no waiting display job), the kept-quote sweep must preserve the pin and
/// published `Ready` state instead of clearing them before pin retention runs.
/// Once the original media row also leaves, the sweep clears both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kept_reply_quote_survives_when_only_original_media_row_remains() {
    let (mut fixture, path_on_disk) = setup_kept_reply_quote().await;
    let before = fixture.published.len();
    assert!(matches!(
        fixture.published.last(),
        Some(TimelineMediaDownloadState::Ready { .. })
    ));

    // Remove the quoting reply while keeping the original media row resident.
    fixture.redact_reply().await;
    let original_only = fixture.probe().await;
    assert!(!original_only.quoted_by_resident_row);
    assert!(original_only.resident_media_row);
    assert!(!original_only.interim_registered);
    assert_eq!(original_only.waiting_tickets, 0);
    assert!(original_only.kept_for_interim);
    assert_eq!(original_only.pinned_paths, vec![path_on_disk.clone()]);
    assert!(media_cache_budget::is_pinned(&path_on_disk));
    assert_eq!(
        fixture.published.len(),
        before,
        "no NotRequested must be emitted while the original media row remains: {:?}",
        &fixture.published[before..]
    );

    // Once the original media row also leaves, the sweep clears state and pin.
    let published_before_eviction = fixture.published.len();
    fixture.evict_all_rows().await;
    let evicted = fixture.probe().await;
    assert!(!evicted.quoted_by_resident_row);
    assert!(!evicted.resident_media_row);
    assert_cleared(&evicted, "after original media row also leaves");
    assert!(!media_cache_budget::is_pinned(&path_on_disk));
    assert_eq!(
        &fixture.published[published_before_eviction..],
        &[TimelineMediaDownloadState::NotRequested]
    );
}

/// Regression (#2567): when a kept-for-interim worker completes after the last
/// quoting row has left while the original media row is still resident (no
/// renewed interim registration), completion must publish `Ready` and keep the
/// pin instead of dropping the output as unneeded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kept_worker_completion_publishes_when_only_original_media_row_remains() {
    let mut fixture = QuoteFixture::new().await;
    let mut held = hold_media(&fixture.server, "v1").await;
    let (_, path_on_disk) = fixture.preview_entry();

    // Start a non-cancellable display job and pause the worker in HTTP.
    let commands = fixture.show_quote(true).await;
    let job = QuoteFixture::take_ticket(&commands).expect("the quote starts");
    fixture.core.ledger_mut().set_job_cancellable(job, false);
    fixture.deliver(commands).await;
    held.entered().await;

    // An interim consumer registers while the worker runs.
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(13),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    assert!(fixture.probe().await.interim_registered);

    // Release consumes the interim registration and marks the quote kept.
    let commands = fixture.show_quote(false).await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;
    let released = fixture.probe().await;
    assert!(!released.interim_registered);
    assert!(released.kept_for_interim);
    assert_eq!(released.waiting_tickets, 1);

    // The quoting reply leaves while the original media row stays resident.
    fixture.redact_reply().await;
    let original_only = fixture.probe().await;
    assert!(!original_only.quoted_by_resident_row);
    assert!(original_only.resident_media_row);
    assert!(!original_only.interim_registered);
    assert!(original_only.kept_for_interim);

    // Worker completes: the resident original media row is still a consumer, so
    // the preview publishes Ready and keeps its pin.
    let published_before = fixture.published.len();
    held.release();
    fixture
        .until("the kept worker settles its ticket", |fixture| {
            !fixture.outcome_of(job).is_empty()
        })
        .await;
    let settled = fixture.probe().await;
    assert!(matches!(
        fixture.outcome_of(job).as_slice(),
        [TaskOutcome::Published { .. }]
    ));
    assert!(!settled.quoted_by_resident_row);
    assert!(settled.resident_media_row);
    assert!(settled.kept_for_interim);
    assert_eq!(settled.waiting_tickets, 0);
    assert_eq!(settled.pinned_paths, vec![path_on_disk.clone()]);
    assert!(media_cache_budget::is_pinned(&path_on_disk));
    assert!(
        fixture.published[published_before..]
            .iter()
            .any(|state| matches!(state, TimelineMediaDownloadState::Ready { .. })),
        "expected Ready publication: {:?}",
        &fixture.published[published_before..]
    );
    assert!(
        !fixture.published[published_before..]
            .iter()
            .any(|state| matches!(state, TimelineMediaDownloadState::NotRequested)),
        "unexpected NotRequested: {:?}",
        &fixture.published[published_before..]
    );

    // Once the original media row leaves too, the sweep clears state and pin.
    let published_before_eviction = fixture.published.len();
    fixture.evict_all_rows().await;
    let evicted = fixture.probe().await;
    assert_cleared(&evicted, "after original media row leaves");
    assert!(!media_cache_budget::is_pinned(&path_on_disk));
    assert_eq!(
        &fixture.published[published_before_eviction..],
        &[TimelineMediaDownloadState::NotRequested]
    );
}

/// Blocking stage-5 audit fix: when the projection batch evicts the last
/// resident quoting row *before* the ledger's `Release` arrives (the normal
/// order once the renderer sees the batch), the `Release` that consumes the
/// interim registration clears `kept_for_interim`, the pin, and the published
/// `Ready` state immediately — without waiting for another committed batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_after_the_last_resident_row_is_evicted_clears_without_another_batch() {
    let mut fixture = QuoteFixture::new().await;
    serve_media(&fixture.server, "v1").await;
    let (_, path) = fixture.preview_entry();

    // The ledger starts the quote and v1 publishes Ready.
    let commands = fixture.show_quote(true).await;
    fixture.deliver(commands).await;
    fixture
        .until("v1 publishes", |fixture| !fixture.ready_refs().is_empty())
        .await;
    assert_eq!(fixture.probe().await.pinned_paths, vec![path.clone()]);

    // An interim consumer registers for the quote.
    let ready_before_interim = fixture.ready_refs().len();
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(11),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    fixture
        .until("interim request settles", |fixture| {
            fixture.ready_refs().len() > ready_before_interim
        })
        .await;
    let interim_ready = fixture.probe().await;
    assert!(interim_ready.interim_registered);
    assert_eq!(interim_ready.task, None);

    // The last resident quoting row leaves in a committed batch *before* the
    // ledger's `Release` arrives: the batch's sweep sees nothing in
    // `kept_for_interim` yet, and the published Ready state is still up.
    let published_before_eviction = fixture.published.len();
    fixture.evict_all_rows().await;
    let after_eviction = fixture.probe().await;
    assert!(!after_eviction.quoted_by_resident_row);
    assert!(after_eviction.interim_registered);
    assert!(!after_eviction.kept_for_interim);
    assert!(
        fixture.published[published_before_eviction..].is_empty(),
        "no clear before Release: {:?}",
        &fixture.published[published_before_eviction..]
    );

    // Now the renderer drops demand and the ledger sends `Release`, with no
    // further committed batch afterwards.
    let published_before_release = fixture.published.len();
    let commands = fixture.clear_demand().await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;

    let after_release = fixture.probe().await;
    assert_cleared(&after_release, "after release with no resident quoting row");
    assert!(!media_cache_budget::is_pinned(&path));
    assert_eq!(
        &fixture.published[published_before_release..],
        &[TimelineMediaDownloadState::NotRequested],
        "the published Ready state is cleared on Release without another batch"
    );
    let counts = fixture.core.ledger().counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.active_tasks,
            counts.retiring_tasks,
            counts.works
        ),
        (0, 0, 0, 0),
        "{counts:?}"
    );
}

/// Blocking stage-5 audit fix (running-worker ordering): when the last
/// resident quoting row is evicted *before* a ledger `Release` arrives while
/// a non-cancellable worker and an interim consumer are both waiting, the
/// `Release` consumes the interim registration without leaving
/// `kept_for_interim` set, and the worker's late completion drops everything
/// without another committed batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_while_running_after_row_eviction_clears_without_another_batch() {
    let mut fixture = QuoteFixture::new().await;
    let mut held = hold_media(&fixture.server, "v1").await;
    let (_, path) = fixture.preview_entry();

    let commands = fixture.show_quote(true).await;
    let job = QuoteFixture::take_ticket(&commands).expect("the quote starts");
    fixture.core.ledger_mut().set_job_cancellable(job, false);
    fixture.deliver(commands).await;
    held.entered().await;
    let task = fixture.probe().await.task.expect("the worker runs");

    // An interim consumer registers while the worker runs.
    fixture
        .tx()
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(12),
            quoted_event_id: IMG.to_owned(),
        })
        .await
        .expect("actor mailbox");
    assert!(fixture.probe().await.interim_registered);

    // The last resident quoting row is evicted *before* the ledger releases.
    fixture.evict_all_rows().await;
    assert!(!fixture.probe().await.quoted_by_resident_row);

    // Ledger releases while the non-cancellable worker still runs.
    let commands = fixture.clear_demand().await;
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Release { .. })),
        "{commands:?}"
    );
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Cancel { .. })),
        "{commands:?}"
    );
    fixture.deliver(commands).await;
    let released = fixture.probe().await;
    assert!(!released.interim_registered, "the registration is consumed");
    assert!(
        !released.kept_for_interim,
        "no resident row quotes the event, so kept_for_interim is not recorded"
    );
    assert!(
        released.released_while_running,
        "the running worker is marked to drop its output"
    );
    assert_eq!(released.task, Some(task));
    assert_eq!(released.waiting_tickets, 1);

    // Worker completes with no further committed batch: ticket settles
    // Cancelled, nothing is published or pinned, and no mark remains.
    let published_before = fixture.published.len();
    let events_before = fixture.completed_events;
    held.release();
    fixture
        .until(
            "the worker's late completion settles its ticket",
            |fixture| !fixture.outcome_of(job).is_empty(),
        )
        .await;
    let settled = fixture.probe().await;
    assert_cleared(&settled, "after late completion without another batch");
    assert!(!media_cache_budget::is_pinned(&path));
    assert_eq!(fixture.outcome_of(job), vec![&TaskOutcome::Cancelled]);
    assert_eq!(fixture.completed_events, events_before, "nothing published");
    assert_eq!(
        &fixture.published[published_before..],
        &[TimelineMediaDownloadState::NotRequested]
    );
    let counts = fixture.core.ledger().counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.active_tasks,
            counts.retiring_tasks,
            counts.works
        ),
        (0, 0, 0, 0),
        "{counts:?}"
    );
}

/// Source replacement cancels the pending HTTP download, preserves the new
/// pin, and does not invalidate a save that already opened the previous file.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_replacement_cancels_pending_download_and_preserves_open_save() {
    let _lease_guard = crate::timeline::lease_registry_test_guard_async().await;
    use std::io::Read;

    let mut fixture = QuoteFixture::new().await;
    serve_media(&fixture.server, "v1").await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"/(thumbnail|download)/example\.invalid/v2media",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(bytes_of("v2"), "image/png")
                .set_delay(WAIT),
        )
        .mount(fixture.server.server())
        .await;
    serve_media(&fixture.server, "v3").await;
    let (source_ref, path) = fixture.preview_entry();
    let cache_root = fixture.data_dir.path().join("media-downloads");

    // v1 publishes.
    let commands = fixture.show_quote(true).await;
    let job_v1 = QuoteFixture::take_ticket(&commands).expect("v1 starts");
    fixture.deliver(commands).await;
    fixture
        .until("v1 publishes", |fixture| !fixture.ready_refs().is_empty())
        .await;
    assert!(matches!(
        fixture.outcome_of(job_v1).as_slice(),
        [TaskOutcome::Published { .. }]
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bytes_of("v1"));
    let v1 = fixture.probe().await;
    assert_eq!(v1.pinned_paths, vec![path.clone()]);

    // An authorized save holds the v1 entry and starts reading it.
    let lease = media_cache_budget::try_acquire_media_cache_lease(
        &cache_root,
        &source_ref,
        media_cache_budget::TEST_LEASE_EPOCH,
    )
    .expect("the save holds the published entry");
    let mut save = std::fs::File::open(&path).expect("the save opens the entry");
    let mut saved = vec![0_u8; 8];
    save.read_exact(&mut saved).unwrap();

    // Edit to v2: the v1 state is withdrawn; the v2 writer pauses in its
    // download.
    fixture.edit_image("v2").await;
    let commands = fixture.show_quote(true).await;
    let job_v2 = QuoteFixture::take_ticket(&commands).expect("v2 starts");
    fixture.deliver(commands).await;
    tokio::time::timeout(WAIT, async {
        while !fixture
            .server
            .server()
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|request| request.url.path().contains("v2media"))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("v2 reached HTTP");
    assert!(fixture.probe().await.task.is_some());
    assert!(
        fixture.ready_refs().len() == 1,
        "v2 has not published: {:?}",
        fixture.published
    );

    // Replace the source while v2 is waiting on HTTP.
    fixture.edit_image("v3").await;
    let ready_before_v3 = fixture.ready_refs().len();
    let commands = fixture.show_quote(true).await;
    fixture.deliver(commands).await;
    fixture
        .until("v3 publishes", |fixture| {
            fixture.ready_refs().len() > ready_before_v3
        })
        .await;
    assert_eq!(std::fs::read(&path).unwrap(), bytes_of("v3"));
    let v3 = fixture.probe().await;
    assert_eq!(v3.task, None);
    assert_eq!(v3.waiting_tickets, 0);
    assert_eq!(
        v3.pinned_paths,
        vec![path.clone()],
        "the actor owns the v3 pin"
    );
    assert_eq!(fixture.outcome_of(job_v2), vec![&TaskOutcome::Cancelled]);
    assert_eq!(fixture.ready_refs().len(), 2, "only v1 and v3 published");
    let after = fixture.probe().await;
    assert_eq!(after.task, None);
    assert_eq!(after.waiting_tickets, 0);
    assert_eq!(after.pinned_paths, vec![path.clone()]);
    assert!(media_cache_budget::is_pinned(&path));
    assert_eq!(
        fixture.ready_refs().last(),
        Some(&source_ref),
        "the last published state names the entry"
    );
    // Both byte identities: the entry holds v3, the save still reads v1.
    assert_eq!(std::fs::read(&path).unwrap(), bytes_of("v3"));
    // Budget eviction preserves the open save and the pinned entry.
    let _ = media_cache_budget::evict_managed_media_download_cache(&cache_root, 0, None);
    assert!(path.exists(), "the pinned v3 entry survives eviction");
    save.read_to_end(&mut saved).unwrap();
    assert_eq!(saved, bytes_of("v1"), "the save reads the prior version");
    assert!(media_cache_budget::lease_is_held(lease));
    media_cache_budget::release_media_cache_lease(lease);

    // The ledger's view of the same history: one live grant, nothing running
    // or retiring, and every job settled exactly once.
    let counts = fixture.core.ledger().counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.active_tasks,
            counts.retiring_tasks
        ),
        (1, 0, 0),
        "{counts:?}"
    );
    let mut jobs: Vec<JobId> = fixture.settled.iter().map(|(job, _)| *job).collect();
    let all = jobs.len();
    jobs.sort();
    jobs.dedup();
    assert_eq!(
        jobs.len(),
        all,
        "every ticket settles once: {:?}",
        fixture.settled
    );
}

/// #2605 AC7: Walk 1,000 distinct selections with the gallery closed. After
/// each settle, only the current selection and independently active operations
/// retain handle/download state; zero speculative previous/next requests occur
/// before selection. Closing the viewer during an active save while the source
/// is replaced and an over-budget pass runs lets the save read the old
/// original byte-for-byte, new opens see only the new original, and closing
/// the save drops the remaining hold. Previews are never saved as originals.
#[test]
fn ac7_thousand_selection_walk_retains_only_current_reader_and_active_save() {
    let _lease_guard = crate::timeline::lease_registry_test_guard();
    use crate::display_demand::{
        DemandEffect, DemandSourceValidator, DisplayDemandLedger, DisplayPurpose, HandleKind,
        MediaFacts, MediaShape, OpenOutcome, SourceValidity, SourceVersion,
    };

    struct WalkValidator {
        revisions: std::collections::HashMap<String, u64>,
    }
    impl DemandSourceValidator for WalkValidator {
        fn validate_entry(
            &self,
            _: &TimelineKey,
            _: &str,
            source: &SourceVersion,
        ) -> SourceValidity {
            self.validate_open(source)
        }
        fn validate_open(&self, source: &SourceVersion) -> SourceValidity {
            match self.revisions.get(&source.event_id) {
                Some(&rev) if rev == source.revision => SourceValidity::Valid,
                Some(_) => SourceValidity::Replaced,
                None => SourceValidity::Unknown,
            }
        }
        fn media_facts(&self, _: &SourceVersion) -> MediaFacts {
            MediaFacts {
                shape: MediaShape::StillImage,
                sticker: false,
                encrypted: false,
                thumbnail_file_long_edge: None,
                declared_size: Some(4096),
            }
        }
    }

    let mut validator = WalkValidator {
        revisions: (0..1_000).map(|i| (format!("$sel-{i}"), 1)).collect(),
    };
    let mut ledger = DisplayDemandLedger::default();
    let mut current_handle = None;

    // 1. Walk 1,000 distinct selections: only current selection stays live,
    //    and zero neighbour requests are started before selection.
    for i in 0..1_000 {
        let src = SourceVersion::new(format!("$sel-{i}"), 1);
        if let Some(prev) = current_handle.take() {
            assert!(ledger.close_handle(prev));
            let close_effects = ledger.take_effects();
            assert!(
                close_effects.iter().any(
                    |e| matches!(e, DemandEffect::ReleaseOriginal { handle } if *handle == prev)
                )
            );
        }
        let OpenOutcome::Handle {
            handle,
            preview_pinned,
        } = ledger.open_explicit(HandleKind::Viewer, &src, &validator)
        else {
            panic!("selection {i} must open");
        };
        assert!(!preview_pinned);
        let starts: Vec<SourceVersion> = ledger
            .take_effects()
            .into_iter()
            .filter_map(|e| match e {
                DemandEffect::StartOriginal { source, .. } => Some(source),
                _ => None,
            })
            .collect();
        assert_eq!(
            starts,
            vec![src.clone()],
            "exactly the selected original starts; zero previous/next prefetch"
        );
        assert!(ledger.original_settled(handle, &src));
        ledger.take_effects();
        assert_eq!(
            ledger.counts().handles,
            1,
            "after settle at selection {i}, only the current selection holds state"
        );
        current_handle = Some(handle);
    }

    // Verify missing/unknown selection is refused cleanly with zero handles leaked.
    assert_eq!(
        ledger.open_explicit(
            HandleKind::Viewer,
            &SourceVersion::new("$missing-event", 1),
            &validator
        ),
        OpenOutcome::Unavailable(SourceValidity::Unknown)
    );
    assert_eq!(ledger.counts().handles, 1);

    // 2. Close viewer during an accepted save, replace source under same event ID,
    //    and force an over-budget pass on disk: accepted save reads the OLD
    //    original byte-for-byte, new opens see only the NEW original, and
    //    closing both removes all holds.
    let viewer = current_handle.take().unwrap();
    let save = ledger
        .accept_save(viewer)
        .expect("save accepted from viewer");
    let old_src = SourceVersion::new("$sel-999", 1);
    assert!(ledger.original_settled(save, &old_src));
    ledger.take_effects();

    let data_dir = tempfile::tempdir().expect("tempdir");
    let cache_root = data_dir.path().join("media-downloads");
    let old_ref =
        crate::media_download_ref::media_download_ref("1111111111111111", "0000000000000999");
    let new_ref =
        crate::media_download_ref::media_download_ref("1111111111111111", "0000000000001999");
    let old_path =
        crate::media_download_ref::media_download_cache_path(&cache_root, &old_ref).unwrap();
    let new_path =
        crate::media_download_ref::media_download_cache_path(&cache_root, &new_ref).unwrap();
    std::fs::create_dir_all(old_path.parent().unwrap()).unwrap();
    let old_bytes = b"original-v1-exact-bytes".to_vec();
    let new_bytes = b"original-v2-replacement".to_vec();
    std::fs::write(&old_path, &old_bytes).unwrap();
    std::fs::write(&new_path, &new_bytes).unwrap();
    let save_lease = media_cache_budget::try_acquire_media_cache_lease(
        &cache_root,
        &old_ref,
        media_cache_budget::TEST_LEASE_EPOCH + 5,
    )
    .expect("save holds old original before dialog");

    // Viewer closes while save is in flight; source is replaced to rev 2.
    assert!(ledger.close_handle(viewer));
    ledger.take_effects();
    validator.revisions.insert("$sel-999".to_owned(), 2);
    ledger.invalidate_source(
        &old_src.event_id,
        crate::display_demand::Invalidation::Edited,
    );
    ledger.take_effects();

    // Forced over-budget pass cannot evict the save-leased old original.
    let _ = media_cache_budget::evict_managed_media_download_cache(&cache_root, 0, None);
    assert_eq!(
        std::fs::read(&old_path).expect("old original stays readable byte-for-byte"),
        old_bytes
    );

    // New open of old rev is refused; new open of rev 2 succeeds.
    assert_eq!(
        ledger.open_explicit(HandleKind::Viewer, &old_src, &validator),
        OpenOutcome::Unavailable(SourceValidity::Replaced)
    );
    let new_src = SourceVersion::new("$sel-999", 2);
    let OpenOutcome::Handle {
        handle: new_viewer, ..
    } = ledger.open_explicit(HandleKind::Viewer, &new_src, &validator)
    else {
        panic!("new open sees only the new original");
    };
    assert!(ledger.close_handle(new_viewer));
    assert!(ledger.close_handle(save));
    assert!(media_cache_budget::release_media_cache_lease_for_session(
        save_lease,
        media_cache_budget::TEST_LEASE_EPOCH + 5
    ));
    assert_eq!(ledger.counts().handles, 0);

    // Preview/thumbnail-only purposes never authorize saving or opening an original.
    assert!(
        DisplayPurpose::GalleryPreview
            .rendition()
            .is_thumbnail_only()
    );
    assert!(DisplayPurpose::ProviderGif.rendition().is_thumbnail_only());
    assert!(
        DisplayPurpose::ImagePackEmoji
            .rendition()
            .is_thumbnail_only()
    );
}

/// #2616: A room media image older than the loaded timeline window is present
/// in `media_gallery` and in the actor's media browser rows, not in resident
/// `media_sources`. Its visible `GalleryPreview` demand must resolve the
/// private source from the media browser, download the bounded gallery
/// thumbnail under its own gallery cache identity, and publish `Ready` (rather
/// than settling `TaskOutcome::Failed`), then release its publication and pin
/// when the gallery slot leaves the visible set.
#[tokio::test]
async fn gallery_preview_for_off_window_media_resolves_browser_source_and_publishes_ready() {
    use std::collections::BTreeMap;

    use koushi_protocol::state_update::VersionedAppStateSnapshot;
    use koushi_state::{AppState, MediaGalleryPagination};
    use matrix_sdk::test_utils::mocks::RoomMessagesResponseTemplate;
    use tokio::sync::watch;

    use super::MediaDownloadSelection;
    use crate::display_demand::{INLINE_THUMBNAIL_SIZE, display_source_revision};

    const OLDER_IMG: &str = "$older-gallery-image:example.invalid";
    const OLDER_MXC: &str = "mxc://example.invalid/oldergallery";

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let user_id = client.user_id().expect("mock client user id").to_string();
    let room_id = room_id!("!gallery-off-window:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    let room = server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(
                    factory
                        .text_msg("newest filler")
                        .event_id(event_id!("$newest-filler:example.invalid")),
                )
                .set_timeline_limited()
                .set_timeline_prev_batch("older-gallery-page"),
        )
        .await;

    server
        .mock_room_messages()
        .match_from("older-gallery-page")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory
                .text_msg("older filler")
                .event_id(event_id!("$older-filler:example.invalid")),
            factory
                .image("older-gallery.png".to_owned(), OwnedMxcUri::from(OLDER_MXC))
                .event_id(event_id!("$older-gallery-image:example.invalid")),
        ]))
        .mount()
        .await;

    // Only mount the bounded thumbnail endpoint (not `/download/`), proving
    // `GalleryPreview` fetches a bounded gallery thumbnail rather than the original.
    Mock::given(method("GET"))
        .and(path_regex(r"/thumbnail/example\.invalid/oldergallery"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(bytes_of("oldergallery"), "image/png"),
        )
        .mount(server.server())
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session_info = SessionInfo {
        homeserver: server.uri(),
        user_id: user_id.clone(),
        device_id: "SYNTHETIC".into(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        session_info.clone(),
    ));
    let key = TimelineKey::room(AccountKey(user_id), room_id.to_string());
    let data_dir = tempfile::tempdir().expect("temporary data dir");
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut actions) = mpsc::channel(256);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(1024).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        Arc::clone(&timeline),
        session,
        fake_rid(1),
        false,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        Some(data_dir.path().to_path_buf()),
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;
    let mut manager_rx = std::mem::replace(&mut manager.msg_rx, mpsc::channel(1).1);
    let drain = crate::executor::spawn(async move {
        let _manager = manager;
        while manager_rx.recv().await.is_some() {}
    });

    let mut state = AppState {
        session: koushi_state::SessionState::Ready(session_info),
        rooms: vec![
            serde_json::from_value(serde_json::json!({
                "room_id": room_id.as_str(),
                "display_name": "Gallery Room",
                "display_label": "Gallery Room",
                "is_dm": false,
                "unread_count": 0,
                "notification_count": 0,
                "highlight_count": 0,
                "parent_space_ids": [],
            }))
            .expect("room summary"),
        ]
        .into(),
        ..Default::default()
    };
    state.timeline.room_id = Some(room_id.to_string());
    let (snapshots_tx, snapshots_rx) = watch::channel(VersionedAppStateSnapshot {
        generation: 0,
        state: state.clone(),
    });
    let mut snapshot_version = 0_u64;
    let (report_tx, mut reports) = mpsc::unbounded_channel();
    let mut core = DisplayDemandCore::new(report_tx);
    core.set_snapshots(snapshots_rx);
    let (connection, _) = core.begin_connection();

    let barrier = |tx: &mpsc::Sender<TimelineActorMessage>| {
        let tx = tx.clone();
        async move {
            let (done, wait) = oneshot::channel();
            tx.send(TimelineActorMessage::Barrier(done))
                .await
                .expect("actor mailbox");
            wait.await.expect("actor barrier");
        }
    };

    let rev = display_source_revision(OLDER_MXC);
    let probe_gallery_source = |tx: &mpsc::Sender<TimelineActorMessage>| {
        let tx = tx.clone();
        async move {
            let (response, wait) = oneshot::channel();
            tx.send(TimelineActorMessage::TestGallerySourceProbe {
                event_id: OLDER_IMG.to_owned(),
                revision: rev,
                response,
            })
            .await
            .expect("actor mailbox");
            wait.await.expect("gallery source probe")
        }
    };

    // Page the room media gallery so the older image is loaded into the media
    // browser rows and projected into `state.media_gallery`.
    actor
        .tx
        .send(TimelineActorMessage::PaginateMediaGallery)
        .await
        .expect("paginate media gallery");

    let mut paginate_requests = 1_usize;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        barrier(&actor.tx).await;
        while let Ok(event) = events.try_recv() {
            if let CoreEvent::Timeline(event) = &event {
                let _ = core.observe_event(event);
            }
        }
        let mut state_changed = false;
        while let Ok(batch) = actions.try_recv() {
            for action in batch {
                let _ = koushi_state::reduce(&mut state, action);
                state_changed = true;
            }
        }
        if state_changed {
            snapshot_version += 1;
            snapshots_tx.send_replace(VersionedAppStateSnapshot {
                generation: snapshot_version,
                state: state.clone(),
            });
        }
        let has_older = state
            .media_gallery
            .rooms
            .get(room_id.as_str())
            .is_some_and(|items| items.iter().any(|item| item.event_id == OLDER_IMG));
        if has_older
            && state.timeline.media_gallery_pagination == MediaGalleryPagination::ReachedStart
        {
            break;
        }
        if state_changed
            && state.timeline.media_gallery_pagination == MediaGalleryPagination::Idle
            && paginate_requests < 10
        {
            paginate_requests += 1;
            actor
                .tx
                .send(TimelineActorMessage::PaginateMediaGallery)
                .await
                .expect("next paginate media gallery");
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for off-window gallery item; gallery={:?}, pagination={:?}",
            state.media_gallery.rooms.get(room_id.as_str()),
            state.timeline.media_gallery_pagination
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Ensure the older image is outside the loaded timeline window's resident
    // `media_sources` while remaining in `media_browser` and `media_gallery`.
    // If the shared SDK event cache propagated the back-paginated event into
    // the live timeline, clear the live timeline window to reproduce the exact
    // off-window resident state while keeping the media browser rows intact.
    let mut probe = probe_gallery_source(&actor.tx).await;
    if probe.in_resident_media_sources {
        timeline.clear().await;
        let clear_deadline = tokio::time::Instant::now() + WAIT;
        loop {
            barrier(&actor.tx).await;
            while let Ok(event) = events.try_recv() {
                if let CoreEvent::Timeline(event) = &event {
                    let _ = core.observe_event(event);
                }
            }
            while let Ok(batch) = actions.try_recv() {
                for action in batch {
                    let _ = koushi_state::reduce(&mut state, action);
                }
            }
            snapshot_version += 1;
            snapshots_tx.send_replace(VersionedAppStateSnapshot {
                generation: snapshot_version,
                state: state.clone(),
            });
            probe = probe_gallery_source(&actor.tx).await;
            if !probe.in_resident_media_sources {
                break;
            }
            assert!(
                tokio::time::Instant::now() < clear_deadline,
                "timed out evicting resident media_sources"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    assert!(
        !probe.in_resident_media_sources,
        "precondition: older gallery image must NOT be in resident media_sources"
    );
    assert!(
        probe.in_media_browser,
        "precondition: older gallery image must be in media_browser rows"
    );
    assert!(
        probe.in_media_gallery,
        "precondition: older gallery image must be projected in media_gallery"
    );
    assert!(
        probe.gallery_job_resolves,
        "GalleryPreview display job must resolve off-window source from media_browser"
    );
    assert!(
        !probe.inline_job_resolves,
        "non-gallery inline display job must NOT resolve off-window source from media_browser"
    );

    // Open a Gallery display view (no timeline generation check, per
    // `docs/architecture/state-machine.md:3865-3899`) and demand the visible
    // off-window `GalleryPreview` tile.
    let view = core
        .open_view(
            wire::OpenDisplayView {
                connection,
                pane: wire::DisplayPaneId(1),
                surface: wire::DisplaySurface::Gallery,
                timeline: key.clone(),
                actor_generation: 0,
                timeline_generation: 0,
            },
            T0,
        )
        .expect("gallery display view opens");

    // Non-visible / empty gallery view and stale or unknown gallery entries
    // must issue zero fetches before I/O (#2605 AC5).
    let (empty_ack, empty_commands) = core.replace(
        wire::ReplaceDisplayDemand {
            view,
            actor_generation: 0,
            timeline_generation: 0,
            revision: 1,
            entries: Vec::new(),
        },
        T0,
    );
    assert!(
        empty_ack
            .expect("empty gallery demand accepted")
            .refused
            .is_empty()
    );
    assert!(
        empty_commands
            .iter()
            .all(|cmd| !matches!(cmd, DisplayExecutorCommand::Fetch { .. })),
        "zero fetches when no gallery tile is visible"
    );

    let (stale_ack, stale_commands) = core.replace(
        wire::ReplaceDisplayDemand {
            view,
            actor_generation: 0,
            timeline_generation: 0,
            revision: 2,
            entries: vec![wire::DemandEntry {
                slot: wire::SlotKey {
                    row: OLDER_IMG.to_owned(),
                    slot: "gallery".to_owned(),
                },
                attachment: wire::DisplayAttachmentId(1),
                source_event_id: OLDER_IMG.to_owned(),
                source_revision: rev.wrapping_add(1),
                purpose: wire::DisplayPurpose::GalleryPreview,
            }],
        },
        T0,
    );
    assert_eq!(
        stale_ack.expect("stale replace ack").refused.len(),
        1,
        "stale gallery preview revision must be refused before I/O"
    );
    assert!(
        stale_commands
            .iter()
            .all(|cmd| !matches!(cmd, DisplayExecutorCommand::Fetch { .. })),
        "zero fetches for stale gallery preview revision"
    );

    let (ack, commands) = core.replace(
        wire::ReplaceDisplayDemand {
            view,
            actor_generation: 0,
            timeline_generation: 0,
            revision: 3,
            entries: vec![wire::DemandEntry {
                slot: wire::SlotKey {
                    row: OLDER_IMG.to_owned(),
                    slot: "gallery".to_owned(),
                },
                attachment: wire::DisplayAttachmentId(2),
                source_event_id: OLDER_IMG.to_owned(),
                source_revision: rev,
                purpose: wire::DisplayPurpose::GalleryPreview,
            }],
        },
        T0,
    );
    let ack = ack.expect("gallery replace demand accepted");
    assert!(
        ack.refused.is_empty(),
        "gallery demand must not be refused: {ack:?}"
    );
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayExecutorCommand::Fetch { .. })),
        "visible GalleryPreview demand must start a Fetch command"
    );

    let mut published_media: Option<BTreeMap<String, TimelineMediaDownloadState>> = None;
    let mut settled_outcomes: Vec<TaskOutcome> = Vec::new();
    let mut pending_commands = commands;
    let fetch_deadline = tokio::time::Instant::now() + WAIT;
    loop {
        for command in pending_commands.drain(..) {
            match command {
                DisplayExecutorCommand::ReplaceMedia { entries, .. } => {
                    published_media = Some(entries);
                }
                other => {
                    actor
                        .tx
                        .send(TimelineActorMessage::DisplayExecutor(other))
                        .await
                        .expect("deliver display executor command");
                }
            }
        }
        barrier(&actor.tx).await;
        while let Ok(report) = reports.try_recv() {
            settled_outcomes.push(report.outcome().clone());
            pending_commands.extend(core.task_reported(report));
        }
        if !settled_outcomes.is_empty() && pending_commands.is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < fetch_deadline,
            "timed out waiting for GalleryPreview job to settle"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert!(
        matches!(
            settled_outcomes.as_slice(),
            [TaskOutcome::Published { bytes, .. }] if *bytes == bytes_of("oldergallery").len() as u64
        ),
        "off-window GalleryPreview must publish Ready rather than settle Failed; got {settled_outcomes:?}"
    );

    let display_key = format!("{OLDER_IMG}:{rev}");
    let ready_entry = published_media
        .as_ref()
        .and_then(|entries| entries.get(&display_key))
        .expect("ReplaceMedia must publish the gallery preview entry");
    let TimelineMediaDownloadState::Ready {
        source_ref,
        mime_type,
        ..
    } = ready_entry
    else {
        panic!("expected Ready publication for off-window gallery preview, got {ready_entry:?}");
    };
    assert_eq!(mime_type.as_deref(), Some("image/png"));

    // Verify the bounded gallery thumbnail is cached under its own gallery
    // cache identity, pinned while visible, and does not write the explicit
    // original download path.
    let room_hash = sanitize_matrix_id_for_path(room_id.as_str());
    let gallery_identity = format!("gallery:{OLDER_IMG}:{rev}");
    let gallery_hash = sanitize_matrix_id_for_path(&gallery_identity);
    let gallery_selection = MediaDownloadSelection::Thumbnail {
        width: INLINE_THUMBNAIL_SIZE.0.into(),
        height: INLINE_THUMBNAIL_SIZE.1.into(),
    };
    let (expected_ref, gallery_path) = managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &gallery_hash,
        &gallery_selection,
    )
    .expect("gallery cache entry path");
    assert_eq!(source_ref, &expected_ref);
    assert_eq!(
        std::fs::read(&gallery_path).expect("gallery thumbnail written"),
        bytes_of("oldergallery")
    );
    assert!(
        media_cache_budget::is_pinned(&gallery_path),
        "published gallery preview must be pinned while its tile is visible"
    );
    let explicit_hash = sanitize_matrix_id_for_path(OLDER_IMG);
    let (_, explicit_path) = managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &explicit_hash,
        &MediaDownloadSelection::File,
    )
    .expect("explicit file cache entry path");
    assert!(
        !explicit_path.exists(),
        "gallery preview must not write or collide with the explicit original cache path"
    );

    // Visible exit: clearing the gallery demand releases publication and pin.
    let (clear_ack, clear_commands) = core.replace(
        wire::ReplaceDisplayDemand {
            view,
            actor_generation: 0,
            timeline_generation: 0,
            revision: 4,
            entries: Vec::new(),
        },
        T0,
    );
    assert!(clear_ack.expect("clear ack").refused.is_empty());
    let mut cleared_media = false;
    for command in clear_commands {
        match command {
            DisplayExecutorCommand::ReplaceMedia { entries, .. } => {
                assert!(
                    entries.is_empty(),
                    "empty demand must clear published media"
                );
                cleared_media = true;
            }
            other => {
                actor
                    .tx
                    .send(TimelineActorMessage::DisplayExecutor(other))
                    .await
                    .expect("deliver cleanup command");
            }
        }
    }
    assert!(cleared_media, "visible exit must emit empty ReplaceMedia");
    assert!(
        !media_cache_budget::is_pinned(&gallery_path),
        "visible exit must release the gallery thumbnail pin"
    );
    let counts = core.ledger().counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.active_tasks,
            counts.retiring_tasks
        ),
        (0, 0, 0),
        "{counts:?}"
    );

    drain.abort();
}
