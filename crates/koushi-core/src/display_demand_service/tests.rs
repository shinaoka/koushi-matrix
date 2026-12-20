//! Headless transitions of the display demand service (#2545 stage 4): the
//! wire operations, the projection mirror that validates them, view expiry
//! and renewal, renderer reconnection, generation change and session end, and
//! the reply-quote executor commands (start, cancel, release on the last
//! grant).

use std::time::Duration;

use koushi_protocol::display_demand as wire;
use koushi_protocol::event::{
    TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId, TimelineMessageActions,
};
use koushi_protocol::{AccountKey, TimelineBatchId, TimelineGeneration, TimelineKey};
use koushi_state::{ReplyQuote, ReplyQuoteMedia, ReplyQuoteMediaKind, ReplyQuoteState};
use tokio::sync::mpsc;

use super::{DisplayDemandCore, DisplayExecutorCommand, display_row_identity};
use crate::display_demand::{
    DISPLAY_PREVIEW_ENTRY_MAX_BYTES, TIMELINE_DEMAND_VIEW_EXPIRY, TaskOutcome,
};

const REV: u64 = 11;

fn key(room: &str) -> TimelineKey {
    TimelineKey::room(AccountKey("@me:example.invalid".to_owned()), room)
}

fn item(event_id: &str, quoted: Option<(&str, u64)>) -> TimelineItem {
    TimelineItem {
        request_state: None,
        id: TimelineItemId::Event {
            event_id: event_id.to_owned(),
        },
        sender: Some("@alice:example.invalid".to_owned()),
        sender_label: None,
        sender_avatar: None,
        body: Some("synthetic body".to_owned()),
        notice_i18n: None,
        notice_category: None,
        message_kind: Default::default(),
        spoiler_spans: Vec::new(),
        timestamp_ms: Some(1),
        in_reply_to_event_id: quoted.map(|(quoted, _)| quoted.to_owned()),
        formatted: None,
        reply_quote: quoted.map(|(quoted, revision)| ReplyQuote {
            event_id: quoted.to_owned(),
            sender: None,
            sender_label: None,
            body_preview: None,
            formatted: None,
            mentioned_user_ids: Vec::new(),
            media: Some(ReplyQuoteMedia {
                kind: ReplyQuoteMediaKind::Image,
                animated: false,
                width: Some(640),
                height: Some(480),
                has_thumbnail_source: true,
                source_revision: revision,
            }),
            permalink: None,
            can_open: true,
            state: ReplyQuoteState::Ready,
        }),
        thread_root: None,
        thread_summary: None,
        media: None,
        poll: None,
        link_previews: None,
        remote_gifs: Vec::new(),
        link_ranges: Vec::new(),
        mentioned_user_ids: Vec::new(),
        mentions_room: false,
        reactions: Vec::new(),
        can_react: true,
        is_redacted: false,
        is_hidden: false,
        can_redact: true,
        is_edited: false,
        can_edit: false,
        actions: TimelineMessageActions::default(),
        send_state: None,
        unable_to_decrypt: None,
        display_metadata: None,
    }
}

fn initial(key: &TimelineKey, generation: u64, items: Vec<TimelineItem>) -> TimelineEvent {
    TimelineEvent::InitialItems {
        request_id: None,
        cause_request_id: None,
        key: key.clone(),
        actor_generation: 1,
        generation: TimelineGeneration(generation),
        items,
    }
}

/// Two replies quoting `$img`, a reply quoting `$far`, and a plain row.
fn projection() -> Vec<TimelineItem> {
    vec![
        item("$plain", None),
        item("$reply1", Some(("$img", REV))),
        item("$reply2", Some(("$img", REV))),
        item("$reply3", Some(("$far", REV))),
    ]
}

fn quote_entry(row: &str, attachment: u64, quoted: &str) -> wire::DemandEntry {
    wire::DemandEntry {
        slot: wire::SlotKey {
            row: row.to_owned(),
            slot: "quote".to_owned(),
        },
        attachment: wire::DisplayAttachmentId(attachment),
        source_event_id: quoted.to_owned(),
        source_revision: REV,
        purpose: wire::DisplayPurpose::QuoteThumbnail,
    }
}

struct Harness {
    core: DisplayDemandCore,
    reports: mpsc::UnboundedReceiver<super::JobReport>,
    connection: wire::DisplayRendererConnectionId,
    key: TimelineKey,
}

impl Harness {
    fn new() -> Self {
        let (tx, reports) = mpsc::unbounded_channel();
        let mut core = DisplayDemandCore::new(tx);
        let key = key("!room:example.invalid");
        assert!(
            core.observe_event(&initial(&key, 1, projection()))
                .is_empty()
        );
        let (connection, commands) = core.begin_connection();
        assert!(commands.is_empty());
        Self {
            core,
            reports,
            connection,
            key,
        }
    }

    fn open(&mut self, pane: u64, now: Duration) -> wire::DisplayViewId {
        self.core
            .open_view(
                wire::OpenDisplayView {
                    connection: self.connection,
                    pane: wire::DisplayPaneId(pane),
                    surface: wire::DisplaySurface::Timeline,
                    timeline: self.key.clone(),
                    actor_generation: 1,
                    timeline_generation: 1,
                },
                now,
            )
            .expect("view opens")
    }

    fn replace(
        &mut self,
        view: wire::DisplayViewId,
        revision: u64,
        entries: Vec<wire::DemandEntry>,
        now: Duration,
    ) -> (
        Result<wire::ReplaceAck, wire::DemandError>,
        Vec<DisplayExecutorCommand>,
    ) {
        self.core.replace(
            wire::ReplaceDisplayDemand {
                view,
                actor_generation: 1,
                timeline_generation: 1,
                revision,
                entries,
            },
            now,
        )
    }

    /// Settle every reported job through the service, as the task loop does.
    fn settle_reports(&mut self) -> Vec<DisplayExecutorCommand> {
        let mut commands = Vec::new();
        while let Ok(report) = self.reports.try_recv() {
            commands.extend(self.core.task_reported(report));
        }
        commands
    }
}

fn starts(commands: &[DisplayExecutorCommand]) -> Vec<&str> {
    commands
        .iter()
        .filter_map(|command| match command {
            DisplayExecutorCommand::Start {
                quoted_event_id, ..
            } => Some(quoted_event_id.as_str()),
            _ => None,
        })
        .collect()
}

fn released(commands: &[DisplayExecutorCommand]) -> Vec<&str> {
    commands
        .iter()
        .filter_map(|command| match command {
            DisplayExecutorCommand::Release {
                quoted_event_id, ..
            } => Some(quoted_event_id.as_str()),
            _ => None,
        })
        .collect()
}

fn take_ticket(commands: Vec<DisplayExecutorCommand>) -> super::DisplayJobTicket {
    commands
        .into_iter()
        .find_map(|command| match command {
            DisplayExecutorCommand::Start { ticket, .. } => Some(ticket),
            _ => None,
        })
        .expect("a quote task started")
}

const T0: Duration = Duration::ZERO;

#[test]
fn two_visible_replies_share_one_quote_download_and_offscreen_quotes_start_nothing() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (ack, commands) = harness.replace(
        view,
        1,
        vec![
            quote_entry("$reply1", 1, "$img"),
            quote_entry("$reply2", 2, "$img"),
        ],
        T0,
    );
    let ack = ack.expect("set installed");
    assert!(ack.refused.is_empty());
    assert_eq!(ack.view, view);
    // One shared download for two consumers; `$far` is not demanded.
    assert_eq!(starts(&commands), vec!["$img"]);
    assert_eq!(harness.core.ledger().counts().live_grants, 2);
}

#[test]
fn the_last_grant_leaving_releases_the_quote_state_and_a_shared_one_survives() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(
        view,
        1,
        vec![
            quote_entry("$reply1", 1, "$img"),
            quote_entry("$reply2", 2, "$img"),
        ],
        T0,
    );
    let ticket = take_ticket(commands);
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    assert!(harness.settle_reports().is_empty());
    assert!(harness.core.ledger().counts().ready_works == 1);

    // The first reply leaves: the second still uses the shared thumbnail.
    let (_, commands) = harness.replace(view, 2, vec![quote_entry("$reply2", 2, "$img")], T0);
    assert!(released(&commands).is_empty());

    // The last consumer leaves: the quote's state is dropped.
    let (_, commands) = harness.replace(view, 3, Vec::new(), T0);
    assert_eq!(released(&commands), vec!["$img"]);
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.live_grants, 0);
    assert_eq!(counts.works, 0);
    assert_eq!(counts.pinned_bytes, 0);
    // The unpinned index entry stays until the next post-write budget pass
    // reaps it: here, the pass after another quote's download.
    assert_eq!(counts.cache_entries, 1);
    let (_, commands) = harness.replace(view, 4, vec![quote_entry("$reply3", 3, "$far")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: 2048,
        digest: 8,
    });
    harness.settle_reports();
    assert_eq!(harness.core.ledger().counts().cache_entries, 1);
    assert_eq!(harness.core.ledger().counts().pinned_bytes, 2048);
}

#[test]
fn exit_before_completion_cancels_the_download_and_a_late_report_restores_nothing() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let job = ticket.job();
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    assert!(commands.iter().any(|command| matches!(
        command,
        DisplayExecutorCommand::Cancel { job: cancelled, .. } if *cancelled == job
    )));
    assert_eq!(released(&commands), vec!["$img"]);
    assert_eq!(harness.core.ledger().counts().retiring_tasks, 1);
    // The late completion is fenced: nothing becomes ready.
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    assert!(harness.settle_reports().is_empty());
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.retiring_tasks, 0);
    assert_eq!(counts.ready_works, 0);
}

#[test]
fn re_entry_after_release_issues_a_fresh_demand() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    assert_eq!(released(&commands), vec!["$img"]);
    // A → empty → A under a new attachment: a fresh grant, which a validated
    // cache entry satisfies; the actor publishes the quote's state again.
    let (_, commands) = harness.replace(view, 3, vec![quote_entry("$reply1", 3, "$img")], T0);
    assert!(starts(&commands).is_empty());
    assert!(commands.iter().any(|command| matches!(
        command,
        DisplayExecutorCommand::Republish { quoted_event_id, .. } if quoted_event_id == "$img"
    )));
    assert_eq!(harness.core.ledger().counts().live_grants, 1);
}

#[test]
fn re_entry_after_the_budget_pass_reaped_the_entry_starts_a_fresh_download() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    let (ack, _) = harness.replace(view, 2, Vec::new(), T0);
    ack.expect("the empty set is accepted");
    // Another download's post-write pass reaps the unpinned entry.
    let (_, commands) = harness.replace(view, 3, vec![quote_entry("$reply3", 3, "$far")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: 2048,
        digest: 8,
    });
    harness.settle_reports();
    let (_, commands) = harness.replace(
        view,
        4,
        vec![
            quote_entry("$reply3", 3, "$far"),
            quote_entry("$reply1", 4, "$img"),
        ],
        T0,
    );
    assert_eq!(starts(&commands), vec!["$img"]);
}

#[test]
fn a_dropped_ticket_reports_its_job_cancelled() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    // The actor went away with the ticket.
    drop(commands);
    harness.settle_reports();
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.active_tasks, 0);
    assert_eq!(counts.retiring_tasks, 0);
}

#[test]
fn a_failed_quote_download_settles_without_fetching_the_original_again() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    take_ticket(commands).complete(TaskOutcome::Failed);
    let commands = harness.settle_reports();
    assert!(starts(&commands).is_empty());
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.active_tasks, 0);
    assert_eq!(counts.ready_works, 0);
}

#[test]
fn an_oversized_quote_settles_from_the_published_download_as_the_original() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1,
        digest: 7,
    });
    let commands = harness.settle_reports();
    // The ledger falls back to the original-derived rendition; the download
    // already produced it, so no second fetch starts and the quote is ready.
    assert!(starts(&commands).is_empty());
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.ready_works, 1);
    assert_eq!(counts.active_tasks, 0);
}

#[test]
fn rows_outside_the_projection_and_replaced_sources_are_refused() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let mut replaced = quote_entry("$reply1", 1, "$img");
    replaced.source_revision = REV + 1;
    let (ack, commands) = harness.replace(
        view,
        1,
        vec![quote_entry("$unknown", 2, "$img"), replaced],
        T0,
    );
    let ack = ack.expect("set installed");
    assert!(starts(&commands).is_empty());
    let refusals: Vec<_> = ack
        .refused
        .iter()
        .map(|refused| (refused.slot.row.as_str(), refused.refusal))
        .collect();
    assert_eq!(
        refusals,
        vec![
            (
                "$unknown",
                wire::EntryRefusal::Invalid {
                    validity: wire::DisplaySourceValidity::Unknown
                }
            ),
            (
                "$reply1",
                wire::EntryRefusal::Invalid {
                    validity: wire::DisplaySourceValidity::Replaced
                }
            ),
        ]
    );
}

#[test]
fn the_mirror_follows_diffs_so_an_edited_quote_validates_its_new_revision() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let edited = TimelineEvent::ItemsUpdated {
        key: harness.key.clone(),
        generation: TimelineGeneration(1),
        batch_id: TimelineBatchId(1),
        diffs: vec![
            TimelineDiff::Set {
                index: 1,
                item: item("$reply1", Some(("$img", REV + 1))),
            },
            TimelineDiff::PushBack {
                item: item("$reply4", Some(("$new", REV))),
            },
        ],
    };
    assert!(harness.core.observe_event(&edited).is_empty());
    let mut entry = quote_entry("$reply1", 1, "$img");
    entry.source_revision = REV + 1;
    let (ack, commands) =
        harness.replace(view, 1, vec![entry, quote_entry("$reply4", 2, "$new")], T0);
    assert!(ack.expect("set installed").refused.is_empty());
    assert_eq!(starts(&commands), vec!["$img", "$new"]);
}

#[test]
fn a_view_expires_without_renewal_and_a_renewal_or_replace_keeps_it() {
    let mut harness = Harness::new();
    let renewed = harness.open(1, T0);
    let replaced = harness.open(2, T0);
    let silent = harness.open(3, T0);
    let half = TIMELINE_DEMAND_VIEW_EXPIRY / 2;
    harness.core.renew(renewed, half).expect("renewed");
    let (ack, _) = harness.replace(replaced, 1, Vec::new(), half);
    ack.expect("replace renews");
    harness.core.expire(TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(
        harness.core.renew(silent, TIMELINE_DEMAND_VIEW_EXPIRY),
        Err(wire::DemandError::ViewRetired)
    );
    assert_eq!(
        harness.core.renew(renewed, TIMELINE_DEMAND_VIEW_EXPIRY),
        Ok(())
    );
    assert_eq!(
        harness.core.renew(replaced, TIMELINE_DEMAND_VIEW_EXPIRY),
        Ok(())
    );
}

#[test]
fn an_expired_view_releases_its_quote_grants() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    take_ticket(commands).complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    let commands = harness.core.expire(TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(released(&commands), vec!["$img"]);
    assert_eq!(harness.core.ledger().counts().live_grants, 0);
}

#[test]
fn a_new_renderer_connection_retires_the_previous_connections_views() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let (connection, commands) = harness.core.begin_connection();
    assert_ne!(connection, harness.connection);
    assert_eq!(released(&commands), vec!["$img"]);
    assert_eq!(
        harness.core.renew(view, T0),
        Err(wire::DemandError::ViewRetired)
    );
    // An open from the old connection is refused; the new one opens.
    assert_eq!(
        harness
            .core
            .open_view(
                wire::OpenDisplayView {
                    connection: harness.connection,
                    pane: wire::DisplayPaneId(1),
                    surface: wire::DisplaySurface::Timeline,
                    timeline: harness.key.clone(),
                    actor_generation: 1,
                    timeline_generation: 1,
                },
                T0,
            )
            .err(),
        Some(wire::DemandError::ViewRetired)
    );
    harness.connection = connection;
    harness.open(1, T0);
    drop(ticket);
}

#[test]
fn a_generation_change_retires_the_timelines_views() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let reset = initial(&harness.key, 2, projection());
    harness.core.observe_event(&reset);
    assert_eq!(
        harness.core.renew(view, T0),
        Err(wire::DemandError::ViewRetired)
    );
}

#[test]
fn a_session_end_retires_every_view_and_its_ids_never_name_the_next_sessions() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    harness.core.session_ended();
    // The same renderer connection reopens its panes' views.
    let next = harness.open(1, T0);
    assert_ne!(next, view);
    assert_eq!(
        harness.core.renew(view, T0),
        Err(wire::DemandError::ViewRetired)
    );
    assert_eq!(harness.core.renew(next, T0), Ok(()));
    // The old session's task reports into the new ledger as unknown.
    drop(ticket);
    assert!(harness.settle_reports().is_empty());
}

#[test]
fn a_mismatched_purpose_takes_no_task_place() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let mut inline = quote_entry("$reply1", 1, "$img");
    inline.purpose = wire::DisplayPurpose::InlineMedia;
    let (ack, commands) = harness.replace(view, 1, vec![inline], T0);
    ack.expect("set installed");
    assert!(starts(&commands).is_empty());
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.active_tasks, 0);
    assert_eq!(counts.retiring_tasks, 0);
}

#[test]
fn an_oversized_set_installs_the_empty_set_and_releases_every_quote() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let _ticket = take_ticket(commands);
    let entries = (0..=crate::display_demand::TIMELINE_DEMAND_SET_ENTRIES_MAX as u64)
        .map(|n| quote_entry(&format!("$row{n}"), n + 10, "$img"))
        .collect();
    let (ack, commands) = harness.replace(view, 2, entries, T0);
    assert_eq!(ack.err(), Some(wire::DemandError::DemandSetTooLarge));
    assert_eq!(released(&commands), vec!["$img"]);
    assert_eq!(harness.core.ledger().counts().live_grants, 0);
}

#[test]
fn row_identities_never_collide_across_item_kinds() {
    let event = display_row_identity(&TimelineItemId::Event {
        event_id: "$a".to_owned(),
    });
    let echo = display_row_identity(&TimelineItemId::Transaction {
        transaction_id: "$a".to_owned(),
    });
    let synthetic = display_row_identity(&TimelineItemId::Synthetic {
        synthetic_id: "$a".to_owned(),
    });
    assert_eq!(event, "$a");
    assert_ne!(echo, event);
    assert_ne!(synthetic, event);
    assert_ne!(synthetic, echo);
}

#[test]
fn wire_operations_round_trip_through_json() {
    let request = wire::ReplaceDisplayDemand {
        view: wire::DisplayViewId(1 << 41),
        actor_generation: 3,
        timeline_generation: 4,
        revision: 5,
        entries: vec![quote_entry("$reply1", u64::MAX, "$img")],
    };
    let json = serde_json::to_string(&request).expect("serializes");
    assert_eq!(
        serde_json::from_str::<wire::ReplaceDisplayDemand>(&json).expect("parses"),
        request
    );
}

#[test]
fn external_display_tasks_share_the_task_cap_with_quote_demand() {
    use crate::display_demand::DISPLAY_TASKS_ACTIVE_MAX;
    use crate::display_task_places::DisplayTaskPlaces;
    use std::sync::Arc;

    let mut harness = Harness::new();
    let places = Arc::new(DisplayTaskPlaces::default());
    assert!(
        harness
            .core
            .bind_task_places(Some(Arc::clone(&places)))
            .is_empty()
    );
    // Avatar-bridge and link-preview fetches hold every active place.
    let mut external: Vec<_> = (0..DISPLAY_TASKS_ACTIVE_MAX)
        .map(|_| places.try_acquire().expect("a free place"))
        .collect();
    let view = harness.open(1, T0);
    let (ack, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    assert!(ack.expect("set installed").refused.is_empty());
    // Installed and deferred: the grant is live, no task started.
    assert!(starts(&commands).is_empty());
    assert_eq!(harness.core.ledger().counts().live_grants, 1);
    assert_eq!(harness.core.ledger().counts().deferred_works, 1);

    // One external task settles: the deferred quote takes the place.
    external.pop();
    let commands = harness.core.external_tasks_changed();
    assert_eq!(starts(&commands), vec!["$img"]);
    harness.core.publish_task_counts();
    // The ledger's running task is counted: no external place is free.
    assert!(places.try_acquire().is_none());

    // The quote settles; after the step the place goes back to the counter.
    let ticket = take_ticket(commands);
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    let _ = harness.settle_reports();
    harness.core.publish_task_counts();
    assert!(places.try_acquire().is_some());
}

#[test]
fn a_session_end_returns_the_ledgers_places_to_the_counter() {
    use crate::display_demand::DISPLAY_TASKS_ACTIVE_MAX;
    use crate::display_task_places::DisplayTaskPlaces;
    use std::sync::Arc;

    let mut harness = Harness::new();
    let places = Arc::new(DisplayTaskPlaces::default());
    let _ = harness.core.bind_task_places(Some(Arc::clone(&places)));
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    assert_eq!(starts(&commands), vec!["$img"]);
    harness.core.publish_task_counts();
    let held: Vec<_> = (0..DISPLAY_TASKS_ACTIVE_MAX - 1)
        .map(|_| places.try_acquire().expect("a free place"))
        .collect();
    assert!(places.try_acquire().is_none());
    drop(commands);
    let _ = harness.core.session_ended();
    // The ended ledger's job was cancelled: it holds no active place any more
    // (it stays counted as retiring until it reports).
    assert!(places.try_acquire().is_some());
    drop(held);
}

// ----- audit regressions (PR #2563) ---------------------------------------

fn quote_release_key<'a>(
    commands: &'a [DisplayExecutorCommand],
    quoted: &str,
) -> Option<&'a TimelineKey> {
    commands.iter().find_map(|command| match command {
        DisplayExecutorCommand::Release {
            key,
            quoted_event_id,
        } if quoted_event_id == quoted => Some(key),
        _ => None,
    })
}

/// Blocking 2: a rejected replace (stale or conflicting revision, stale
/// generation) never extends the view past the expiry after the last accepted
/// replace.
#[test]
fn a_rejected_replace_does_not_renew_the_view() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (ack, _) = harness.replace(view, 2, Vec::new(), T0);
    ack.expect("accepted");
    let late = TIMELINE_DEMAND_VIEW_EXPIRY - Duration::from_secs(1);
    let (stale, _) = harness.replace(view, 1, Vec::new(), late);
    assert_eq!(stale.err(), Some(wire::DemandError::StaleRevision));
    let (conflicting, _) = harness.replace(view, 2, vec![quote_entry("$reply1", 1, "$img")], late);
    assert_eq!(
        conflicting.err(),
        Some(wire::DemandError::ConflictingRevision)
    );
    let (stale_generation, _) = harness.core.replace(
        wire::ReplaceDisplayDemand {
            view,
            actor_generation: 1,
            timeline_generation: 9,
            revision: 3,
            entries: Vec::new(),
        },
        late,
    );
    assert_eq!(
        stale_generation.err(),
        Some(wire::DemandError::StaleGeneration)
    );
    assert_eq!(
        harness.core.next_expiry(),
        Some(TIMELINE_DEMAND_VIEW_EXPIRY)
    );
    harness.core.expire(TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(
        harness.core.renew(view, TIMELINE_DEMAND_VIEW_EXPIRY),
        Err(wire::DemandError::ViewRetired)
    );
}

/// An identical replay of the accepted revision is accepted, so it renews.
#[test]
fn an_identical_replay_renews_the_view() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (ack, _) = harness.replace(view, 2, Vec::new(), T0);
    ack.expect("accepted");
    let half = TIMELINE_DEMAND_VIEW_EXPIRY / 2;
    let (replay, _) = harness.replace(view, 2, Vec::new(), half);
    assert!(replay.expect("replayed").replayed);
    harness.core.expire(TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(
        harness.core.renew(view, TIMELINE_DEMAND_VIEW_EXPIRY),
        Ok(())
    );
}

/// Non-blocking 4: a rejected replace leaves the timeline that executes a
/// quote's work unchanged.
#[test]
fn a_rejected_replace_leaves_the_quote_origin() {
    let mut harness = Harness::new();
    let other = key("!other:example.invalid");
    harness
        .core
        .observe_event(&initial(&other, 1, projection()));
    let first = harness.open(1, T0);
    let (_, commands) = harness.replace(first, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let second = harness
        .core
        .open_view(
            wire::OpenDisplayView {
                connection: harness.connection,
                pane: wire::DisplayPaneId(2),
                surface: wire::DisplaySurface::Timeline,
                timeline: other.clone(),
                actor_generation: 1,
                timeline_generation: 1,
            },
            T0,
        )
        .expect("second view opens");
    let (ack, _) = harness.replace(second, 5, Vec::new(), T0);
    ack.expect("accepted");
    // A stale replace of the other timeline names the same quote: rejected.
    let (stale, _) = harness.replace(second, 4, vec![quote_entry("$reply1", 1, "$img")], T0);
    assert_eq!(stale.err(), Some(wire::DemandError::StaleRevision));
    drop(ticket);
    harness.settle_reports();
    let (_, commands) = harness.core.close(first);
    assert_eq!(quote_release_key(&commands, "$img"), Some(&harness.key));
}

/// Non-blocking 5: a view opens only under the generations of the projection
/// Core published.
#[test]
fn a_view_open_under_stale_generations_is_rejected() {
    let mut harness = Harness::new();
    let open = |actor_generation, timeline_generation| wire::OpenDisplayView {
        connection: harness.connection,
        pane: wire::DisplayPaneId(1),
        surface: wire::DisplaySurface::Timeline,
        timeline: harness.key.clone(),
        actor_generation,
        timeline_generation,
    };
    let stale_timeline = open(1, 0);
    let stale_actor = open(0, 1);
    let current = open(1, 1);
    assert_eq!(
        harness.core.open_view(stale_timeline, T0).err(),
        Some(wire::DemandError::StaleGeneration)
    );
    assert_eq!(
        harness.core.open_view(stale_actor, T0).err(),
        Some(wire::DemandError::StaleGeneration)
    );
    harness.core.open_view(current, T0).expect("current opens");
}

/// Blocking 3: the ended session's still-running task keeps its unsettled
/// place in the account's counter until it reports, so a re-login of the same
/// account cannot fill the caps on top of it; its late report never settles
/// the next session's job with the same ID.
#[test]
fn a_session_end_carries_running_tasks_until_they_report() {
    use crate::display_demand::DISPLAY_TASKS_UNSETTLED_MAX;
    use crate::display_task_places::DisplayTaskPlaces;
    use std::sync::Arc;

    let mut harness = Harness::new();
    let places = Arc::new(DisplayTaskPlaces::default());
    let _ = harness.core.bind_task_places(Some(Arc::clone(&places)));
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let old_ticket = take_ticket(commands);
    harness.core.publish_task_counts();
    assert_eq!(places.totals(), (1, 1));

    // Logout, then a login of the same account binds the same counter.
    let _ = harness.core.session_ended();
    let _ = harness.core.bind_task_places(Some(Arc::clone(&places)));
    harness.core.publish_task_counts();
    assert_eq!(places.totals(), (0, 1), "the old task is still unsettled");

    // The new session starts the same quote: a new job, with the same ledger
    // job ID as the old one.
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let new_ticket = take_ticket(commands);
    assert_eq!(new_ticket.job(), old_ticket.job());
    harness.core.publish_task_counts();
    assert_eq!(places.totals(), (1, 2));

    // External tasks fill the rest of the caps; the total never passes them.
    let mut external = Vec::new();
    while let Some(place) = places.try_acquire() {
        external.push(place);
    }
    let (active, unsettled) = places.totals();
    assert!(active <= crate::display_demand::DISPLAY_TASKS_ACTIVE_MAX);
    assert!(unsettled <= DISPLAY_TASKS_UNSETTLED_MAX);
    drop(external);

    // The old task reports: only its carried place goes; the new job runs on.
    drop(old_ticket);
    harness.settle_reports();
    harness.core.publish_task_counts();
    assert_eq!(places.totals(), (1, 1));
    assert_eq!(harness.core.ledger().counts().active_tasks, 1);

    new_ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    harness.core.publish_task_counts();
    assert_eq!(places.totals(), (0, 0));
}

/// The ended session's unsettled tasks hold the unsettled cap of the next
/// session of the same account.
#[test]
fn carried_tasks_hold_the_unsettled_cap_across_a_relogin() {
    use crate::display_demand::DISPLAY_TASKS_UNSETTLED_MAX;
    use crate::display_task_places::DisplayTaskPlaces;
    use std::sync::Arc;

    let mut harness = Harness::new();
    let places = Arc::new(DisplayTaskPlaces::default());
    let _ = harness.core.bind_task_places(Some(Arc::clone(&places)));
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let _ = harness.core.session_ended();
    let _ = harness.core.bind_task_places(Some(Arc::clone(&places)));
    // Every other unsettled place is taken by retiring tasks of the new
    // ledger: nothing more starts while the carried task is unsettled.
    places.publish_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1);
    assert!(places.try_acquire().is_none());
    assert!(!places.try_admit_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1));
    drop(ticket);
    harness.settle_reports();
    assert!(places.try_admit_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1));
}

// ----- the service task ---------------------------------------------------

#[derive(Clone)]
struct DiscardPort;

impl super::DisplayExecutorPort for DiscardPort {
    async fn dispatch(&self, commands: Vec<DisplayExecutorCommand>) {
        drop(commands);
    }
}

/// Blocking 1: service activity that never touches a view (here a close of an
/// unknown view every few seconds) does not postpone its expiry.
#[tokio::test(start_paused = true)]
async fn unrelated_service_activity_never_postpones_view_expiry() {
    use koushi_protocol::event::CoreEvent;
    use koushi_protocol::state_update::VersionedAppStateSnapshot;

    let (events_tx, events_rx) = tokio::sync::broadcast::channel(16);
    let (_snapshots_tx, snapshots_rx) = tokio::sync::watch::channel(VersionedAppStateSnapshot {
        generation: 1,
        state: Default::default(),
    });
    let (handle, task) = super::spawn_display_demand_service(events_rx, snapshots_rx, DiscardPort);
    let key = key("!room:example.invalid");
    events_tx
        .send(CoreEvent::Timeline(initial(&key, 1, projection())))
        .expect("the service listens");
    let connection = handle
        .begin_renderer_connection()
        .await
        .expect("service runs");
    let view = handle
        .open_view(wire::OpenDisplayView {
            connection,
            pane: wire::DisplayPaneId(1),
            surface: wire::DisplaySurface::Timeline,
            timeline: key.clone(),
            actor_generation: 1,
            timeline_generation: 1,
        })
        .await
        .expect("service runs")
        .expect("view opens");
    let step = Duration::from_secs(3);
    let mut elapsed = Duration::ZERO;
    while elapsed < TIMELINE_DEMAND_VIEW_EXPIRY + step {
        tokio::time::sleep(step).await;
        elapsed += step;
        let closed = handle
            .close_view(wire::CloseDisplayView {
                view: wire::DisplayViewId(u64::from(u32::MAX)),
            })
            .await
            .expect("service runs");
        assert!(!closed);
    }
    assert_eq!(
        handle
            .renew_view(wire::RenewDisplayView { view })
            .await
            .expect("service runs"),
        Err(wire::DemandError::ViewRetired)
    );
    task.abort();
}

// ----- audit regressions, pass 3 (PR #2563) -------------------------------

fn release_keys<'a>(commands: &'a [DisplayExecutorCommand], quoted: &str) -> Vec<&'a TimelineKey> {
    commands
        .iter()
        .filter_map(|command| match command {
            DisplayExecutorCommand::Release {
                key,
                quoted_event_id,
            } if quoted_event_id == quoted => Some(key),
            _ => None,
        })
        .collect()
}

/// Blocking 1: a later view of another timeline demanding the same quote
/// does not take the release away from the actor that runs the download and
/// will hold the quote's pin.
#[test]
fn a_quote_release_reaches_the_actor_that_ran_its_download() {
    let mut harness = Harness::new();
    let other = key("!other:example.invalid");
    harness
        .core
        .observe_event(&initial(&other, 1, projection()));
    let first = harness.open(1, T0);
    let (_, commands) = harness.replace(first, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let start_key = commands
        .iter()
        .find_map(|command| match command {
            DisplayExecutorCommand::Start { key, .. } => Some(key.clone()),
            _ => None,
        })
        .expect("a quote task started");
    assert_eq!(start_key, harness.key);
    let ticket = take_ticket(commands);
    let second = harness
        .core
        .open_view(
            wire::OpenDisplayView {
                connection: harness.connection,
                pane: wire::DisplayPaneId(2),
                surface: wire::DisplaySurface::Timeline,
                timeline: other.clone(),
                actor_generation: 1,
                timeline_generation: 1,
            },
            T0,
        )
        .expect("second view opens");
    let (ack, commands) = harness.replace(second, 1, vec![quote_entry("$reply1", 2, "$img")], T0);
    ack.expect("accepted");
    assert!(
        starts(&commands).is_empty(),
        "the running download is shared"
    );
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    let (_, mut commands) = harness.core.close(first);
    let (_, more) = harness.core.close(second);
    commands.extend(more);
    let keys = release_keys(&commands, "$img");
    assert!(
        keys.contains(&&harness.key),
        "the downloading actor's pin is released: {keys:?}"
    );
    assert!(harness.core.quote_actors.is_empty());
    assert!(harness.core.quote_origin.is_empty());
}

/// Blocking 2: a failure reported after the quote was released (its job
/// retired) is not remembered: the next demand downloads again.
#[test]
fn a_late_failure_after_release_does_not_block_the_next_demand() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    assert_eq!(released(&commands), vec!["$img"]);
    ticket.complete(TaskOutcome::Failed);
    harness.settle_reports();
    assert!(harness.core.failed_quotes.is_empty());
    let (_, commands) = harness.replace(view, 3, vec![quote_entry("$reply1", 3, "$img")], T0);
    assert_eq!(starts(&commands), vec!["$img"]);
}

/// Blocking 2: a publication reported after the quote was released is not
/// remembered: the next demand starts the actor's download (which answers
/// from its cached file) instead of settling ready without any actor told.
#[test]
fn a_late_publication_after_release_does_not_invent_a_ready_answer() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    assert_eq!(released(&commands), vec!["$img"]);
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    harness.settle_reports();
    assert!(harness.core.published_quotes.is_empty());
    let (_, commands) = harness.replace(view, 3, vec![quote_entry("$reply1", 3, "$img")], T0);
    assert_eq!(starts(&commands), vec!["$img"]);
}

/// Non-blocking 4: a refused entry and a duplicate slot hold no grant, so
/// they name no quote origin (nothing would ever release it).
#[test]
fn refused_and_duplicate_quote_entries_record_no_origin() {
    use crate::display_demand::SourceVersion;

    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (ack, _) = harness.replace(
        view,
        1,
        vec![
            quote_entry("$reply1", 1, "$img"),
            // The same slot again, quoting another source: a duplicate.
            quote_entry("$reply1", 2, "$far"),
            // A row outside the projection: refused.
            quote_entry("$ghost", 3, "$ghost-img"),
        ],
        T0,
    );
    assert_eq!(ack.expect("accepted").refused.len(), 2);
    let origins: Vec<&str> = harness
        .core
        .quote_origin
        .keys()
        .map(|source: &SourceVersion| source.event_id.as_str())
        .collect();
    assert_eq!(origins, vec!["$img"]);
}

// ----- #2545 stage 5: ownership and bounds --------------------------------

/// The timeline actor's release fence relies on this order: a retiring job's
/// `Cancel` precedes its quote's `Release`, and a later start follows it. A
/// ticket still waiting at `Release` therefore belongs to a retiring job that
/// could not be cancelled, never to a later start.
#[test]
fn a_retiring_jobs_cancel_precedes_its_quote_release() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    let job = ticket.job();
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    let release = commands
        .iter()
        .position(|command| matches!(command, DisplayExecutorCommand::Release { .. }))
        .expect("the quote is released");
    let cancel = commands
        .iter()
        .position(|command| {
            matches!(command, DisplayExecutorCommand::Cancel { job: cancelled, .. } if *cancelled == job)
        })
        .expect("the retiring job is cancelled");
    assert!(cancel < release, "{commands:?}");
    // A start of the same quote after the release is a later command.
    let (_, commands) = harness.replace(view, 3, vec![quote_entry("$reply1", 3, "$img")], T0);
    assert_eq!(starts(&commands), vec!["$img"]);
    assert!(released(&commands).is_empty());
    drop(ticket);
}

/// Gap 2 of the stage-4 audit: the fence does not depend on cancellability.
/// A job that cannot be cancelled gets no `Cancel`; the quote is still
/// released, the job retires holding its place until it settles, and its
/// late publication restores nothing.
#[test]
fn a_job_that_cannot_be_cancelled_retires_without_a_cancel_and_its_output_is_dropped() {
    let mut harness = Harness::new();
    let view = harness.open(1, T0);
    let (_, commands) = harness.replace(view, 1, vec![quote_entry("$reply1", 1, "$img")], T0);
    let ticket = take_ticket(commands);
    harness
        .core
        .ledger_mut()
        .set_job_cancellable(ticket.job(), false);
    let (_, commands) = harness.replace(view, 2, Vec::new(), T0);
    assert_eq!(released(&commands), vec!["$img"]);
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, DisplayExecutorCommand::Cancel { .. })),
        "{commands:?}"
    );
    let counts = harness.core.ledger().counts();
    assert_eq!((counts.live_grants, counts.retiring_tasks), (0, 1));
    ticket.complete(TaskOutcome::Published {
        bytes: 1024,
        digest: 7,
    });
    assert!(harness.settle_reports().is_empty());
    let counts = harness.core.ledger().counts();
    assert_eq!(counts.retiring_tasks, 0);
    assert_eq!(counts.active_tasks, 0);
    assert_eq!(counts.ready_works, 0);
    assert_eq!(counts.works, 0);
}

fn distinct_quote_projection(rows: usize) -> Vec<TimelineItem> {
    (0..rows)
        .map(|index| {
            let quoted = format!("$img{index}");
            item(&format!("$reply{index}"), Some((quoted.as_str(), REV)))
        })
        .collect()
}

fn window_entries(start: usize, len: usize, attachment: &mut u64) -> Vec<wire::DemandEntry> {
    (start..start + len)
        .map(|index| {
            *attachment += 1;
            quote_entry(
                &format!("$reply{index}"),
                *attachment,
                &format!("$img{index}"),
            )
        })
        .collect()
}

/// What a walk observed at its settled checkpoints.
struct WalkObservation {
    /// Counts back at the first window.
    returned: crate::display_demand::DemandCounts,
    /// Cache bytes back at the first window.
    returned_cache_bytes: u64,
    /// The largest cache entry count and cache bytes seen at a checkpoint.
    peak_cache_entries: usize,
    peak_cache_bytes: u64,
}

const WALK_WINDOW: usize = 12;
const WALK_PREVIEW_BYTES: u64 = 16 * 1024;

/// The window starts of a walk: one window at a time, and a last window
/// aligned to the end, so every row (the final `rows % WINDOW` included) is
/// visible at some checkpoint.
fn walk_starts(rows: usize) -> Vec<usize> {
    let mut starts: Vec<usize> = (0..=rows - WALK_WINDOW).step_by(WALK_WINDOW).collect();
    if starts.last() != Some(&(rows - WALK_WINDOW)) {
        starts.push(rows - WALK_WINDOW);
    }
    starts
}

/// Scroll a fixed-height viewport through `rows` distinct quoting rows, one
/// window at a time, settling each window's downloads, then return to the
/// first window. At every settled checkpoint the granted slots are exactly
/// the window's rows with the attachments just sent (identity, not only
/// cardinality), and the cache stays under its explicit caps.
fn scroll_through_and_return(rows: usize) -> WalkObservation {
    use crate::display_demand::{
        AttachmentId, DISPLAY_PINNED_BYTES_MAX, SlotKey, TIMELINE_DEMAND_SET_ENTRIES_MAX,
    };
    // The explicit caps of a settled checkpoint: the ledger's cache keeps only
    // entries a live grant or handle pins (the post-write eviction drops the
    // rest), so it holds at most one entry per granted slot, and their bytes
    // are the pinned bytes, under `DISPLAY_PINNED_BYTES_MAX`.
    const CACHE_ENTRIES_CAP: usize = WALK_WINDOW;
    const CACHE_BYTES_CAP: u64 = WALK_WINDOW as u64 * WALK_PREVIEW_BYTES;
    const _: () = assert!(CACHE_ENTRIES_CAP <= TIMELINE_DEMAND_SET_ENTRIES_MAX);
    const _: () = assert!(CACHE_BYTES_CAP <= DISPLAY_PINNED_BYTES_MAX);

    let (tx, mut reports) = mpsc::unbounded_channel();
    let mut core = DisplayDemandCore::new(tx);
    let key = key("!room:example.invalid");
    assert!(
        core.observe_event(&initial(&key, 1, distinct_quote_projection(rows)))
            .is_empty()
    );
    let (connection, _) = core.begin_connection();
    let view = core
        .open_view(
            wire::OpenDisplayView {
                connection,
                pane: wire::DisplayPaneId(1),
                surface: wire::DisplaySurface::Timeline,
                timeline: key.clone(),
                actor_generation: 1,
                timeline_generation: 1,
            },
            T0,
        )
        .expect("view opens");
    let ledger_view = core.ledger_view(view).expect("a view of this session");
    let mut revision = 0;
    let mut attachment = 0;
    let mut replace = |core: &mut DisplayDemandCore, entries| {
        revision += 1;
        core.replace(
            wire::ReplaceDisplayDemand {
                view,
                actor_generation: 1,
                timeline_generation: 1,
                revision,
                entries,
            },
            T0,
        )
    };
    // Settle every started download (and the deferred work their reports
    // start), returning the quotes that were started.
    let mut settle = |core: &mut DisplayDemandCore, mut commands: Vec<DisplayExecutorCommand>| {
        let mut started = Vec::new();
        loop {
            let mut progressed = false;
            for command in std::mem::take(&mut commands) {
                if let DisplayExecutorCommand::Start {
                    quoted_event_id,
                    ticket,
                    ..
                } = command
                {
                    started.push(quoted_event_id);
                    ticket.complete(TaskOutcome::Published {
                        bytes: WALK_PREVIEW_BYTES,
                        digest: 1,
                    });
                    progressed = true;
                }
            }
            while let Ok(report) = reports.try_recv() {
                commands.extend(core.task_reported(report));
            }
            if !progressed && commands.is_empty() {
                break;
            }
        }
        started
    };
    let mut seen_rows = vec![false; rows];
    let mut peak_cache_entries = 0;
    let mut peak_cache_bytes = 0;
    let mut checkpoint =
        |core: &DisplayDemandCore, start: usize, sent: &[wire::DemandEntry], started: &[String]| {
            let context = format!("rows={rows} start={start}");
            // Grant identity: exactly the window's rows, each with the attachment
            // of the set just sent, in entry order.
            let expected: Vec<(SlotKey, AttachmentId)> = sent
                .iter()
                .map(|entry| {
                    (
                        SlotKey::new(entry.slot.row.clone(), entry.slot.slot.clone()),
                        AttachmentId(entry.attachment.0),
                    )
                })
                .collect();
            assert_eq!(core.ledger().granted(ledger_view), expected, "{context}");
            // Every started download is a quote of the window.
            for quoted in started {
                assert!(
                    sent.iter().any(|entry| &entry.source_event_id == quoted),
                    "{context}: {quoted} started outside the window"
                );
            }
            seen_rows[start..start + WALK_WINDOW].fill(true);
            let counts = core.ledger().counts();
            assert_eq!(counts.live_grants, WALK_WINDOW, "{context}");
            assert_eq!(counts.works, WALK_WINDOW, "{context}");
            assert_eq!(counts.ready_works, WALK_WINDOW, "{context}");
            assert_eq!(counts.active_tasks + counts.retiring_tasks, 0, "{context}");
            assert_eq!(counts.deferred_works, 0, "{context}");
            // The explicit caps hold during the walk, not only after it.
            let cache_bytes = core.ledger().cache_bytes();
            assert!(
                counts.cache_entries <= CACHE_ENTRIES_CAP,
                "{context}: {counts:?}"
            );
            assert!(cache_bytes <= CACHE_BYTES_CAP, "{context}: {cache_bytes}");
            assert_eq!(counts.retired_cache_entries, 0, "{context}");
            assert_eq!(counts.pinned_bytes, CACHE_BYTES_CAP, "{context}");
            assert!(counts.pinned_bytes <= DISPLAY_PINNED_BYTES_MAX);
            peak_cache_entries = peak_cache_entries.max(counts.cache_entries);
            peak_cache_bytes = peak_cache_bytes.max(cache_bytes);
        };
    for start in walk_starts(rows) {
        let entries = window_entries(start, WALK_WINDOW, &mut attachment);
        let (ack, commands) = replace(&mut core, entries.clone());
        ack.expect("the window's set is accepted");
        let started = settle(&mut core, commands);
        checkpoint(&core, start, &entries, &started);
    }
    let entries = window_entries(0, WALK_WINDOW, &mut attachment);
    let (ack, commands) = replace(&mut core, entries.clone());
    ack.expect("the return set is accepted");
    let started = settle(&mut core, commands);
    checkpoint(&core, 0, &entries, &started);
    assert!(
        seen_rows.iter().all(|seen| *seen),
        "rows={rows}: every row, the final ones included, was visible at a checkpoint"
    );
    WalkObservation {
        returned: core.ledger().counts(),
        returned_cache_bytes: core.ledger().cache_bytes(),
        peak_cache_entries,
        peak_cache_bytes,
    }
}

/// "Prove bounds": scrolling through 100, 1,000 and 10,000 distinct rows at
/// fixed geometry (every row visible once) and returning to the same
/// viewport. Each settled checkpoint grants exactly the visible rows and
/// keeps the cache under its entry and byte caps; back at the start, live
/// grants, works, tasks, pinned bytes and the cache match the current
/// consumers and do not depend on the history scrolled through.
#[test]
fn scrolling_through_history_and_returning_leaves_only_current_consumers() {
    assert_eq!(walk_starts(100).last(), Some(&88));
    let small = scroll_through_and_return(100);
    let medium = scroll_through_and_return(1_000);
    let large = scroll_through_and_return(10_000);
    for walk in [&small, &medium, &large] {
        let counts = &walk.returned;
        assert_eq!(counts.views, 1);
        assert_eq!(counts.live_grants, WALK_WINDOW);
        assert_eq!(counts.works, WALK_WINDOW);
        assert_eq!(counts.ready_works, WALK_WINDOW);
        assert_eq!(counts.interim_consumers, 0);
        assert_eq!(counts.deferred_works, 0);
        assert_eq!(counts.active_tasks, 0);
        assert_eq!(counts.retiring_tasks, 0);
        assert_eq!(counts.handles, 0);
        assert_eq!(counts.pinned_bytes, WALK_WINDOW as u64 * WALK_PREVIEW_BYTES);
        assert_eq!(counts.cache_entries, WALK_WINDOW, "{counts:?}");
        assert_eq!(counts.retired_cache_entries, 0, "{counts:?}");
        assert_eq!(
            walk.returned_cache_bytes,
            WALK_WINDOW as u64 * WALK_PREVIEW_BYTES
        );
    }
    // Identical at every history size, during the walk and after it.
    for walk in [&medium, &large] {
        assert_eq!(walk.returned, small.returned);
        assert_eq!(walk.returned_cache_bytes, small.returned_cache_bytes);
        assert_eq!(walk.peak_cache_entries, small.peak_cache_entries);
        assert_eq!(walk.peak_cache_bytes, small.peak_cache_bytes);
    }
}

mod resources;
