use std::fmt;

use koushi_sdk::{MatrixClientSession, MatrixTimelineError, MatrixTimelineItem};
use koushi_state::{ActivityRow, OperationFailureKind};

use crate::account_work::{AccountWorkKind, AccountWorkScheduler};

const PAGE_SIZE: u16 = 50;
const MAX_PAGES: usize = 32;
const MAX_ATTEMPTS: usize = 3;

#[derive(Default)]
pub(crate) struct ActivityResolutionOutcome {
    pub(crate) rows: Vec<ActivityRow>,
    pub(crate) unresolved_room_count: u32,
    pub(crate) failure_kind: Option<OperationFailureKind>,
}

impl ActivityResolutionOutcome {
    fn record(&mut self, result: Result<Vec<ActivityRow>, OperationFailureKind>) {
        match result {
            Ok(rows) => self.rows.extend(rows),
            Err(kind) => {
                self.unresolved_room_count = self.unresolved_room_count.saturating_add(1);
                self.failure_kind.get_or_insert(kind);
            }
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct ActivityResolutionRequest {
    pub(crate) room_id: String,
    pub(crate) fully_read_event_id: Option<String>,
    pub(crate) own_user_id: String,
}

impl fmt::Debug for ActivityResolutionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActivityResolutionRequest")
            .field("room_id", &"RoomId(..)")
            .field(
                "fully_read_event_id",
                &self.fully_read_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .finish()
    }
}

pub(crate) async fn resolve_activity_requests(
    session: &MatrixClientSession,
    requests: &[ActivityResolutionRequest],
    backpressure: &AccountWorkScheduler,
) -> ActivityResolutionOutcome {
    let mut outcome = ActivityResolutionOutcome::default();
    for request in requests {
        outcome.record(resolve_activity_request(session, request, backpressure).await);
    }
    outcome
}

async fn resolve_activity_request(
    session: &MatrixClientSession,
    request: &ActivityResolutionRequest,
    backpressure: &AccountWorkScheduler,
) -> Result<Vec<ActivityRow>, OperationFailureKind> {
    if request.fully_read_event_id.is_none() {
        // A server counter alone cannot identify which event should be shown.
        return Ok(Vec::new());
    }
    let mut subscription = None;
    for _ in 0..MAX_ATTEMPTS {
        match koushi_sdk::subscribe_room_timeline(session, &request.room_id).await {
            Ok(value) => {
                subscription = Some(value);
                break;
            }
            Err(MatrixTimelineError::InvalidRoomId | MatrixTimelineError::RoomUnavailable) => {
                return Err(OperationFailureKind::NotFound);
            }
            Err(MatrixTimelineError::Sdk) => {}
        }
    }
    let mut subscription = subscription.ok_or(OperationFailureKind::Sdk)?;
    let pagination = subscription.pagination_handle();
    let mut reached_start = false;
    for page in 0..=MAX_PAGES {
        let items = subscription.current_items().await;
        if let Some(selected) = select_unread_items(&items, request, reached_start) {
            return Ok(selected.into_iter().map(activity_row).collect());
        }
        if reached_start {
            return Ok(Vec::new());
        }
        if page == MAX_PAGES {
            return Err(OperationFailureKind::Timeout);
        }

        let mut page_result = None;
        for _ in 0..MAX_ATTEMPTS {
            // Stale-unread history hydration is not visible work: it takes the
            // background band so it cannot delay pagination or a send.
            let permit = backpressure.acquire(AccountWorkKind::SearchCrawl).await;
            let result = pagination.paginate_backwards(PAGE_SIZE).await;
            drop(permit);
            match result {
                Ok(value) => {
                    page_result = Some(value);
                    break;
                }
                Err(MatrixTimelineError::InvalidRoomId | MatrixTimelineError::RoomUnavailable) => {
                    return Err(OperationFailureKind::NotFound);
                }
                Err(MatrixTimelineError::Sdk) => {}
            }
        }
        reached_start = page_result.ok_or(OperationFailureKind::Network)?;
    }
    Err(OperationFailureKind::Timeout)
}

fn select_unread_items<'a>(
    items: &'a [MatrixTimelineItem],
    request: &ActivityResolutionRequest,
    reached_start: bool,
) -> Option<Vec<&'a MatrixTimelineItem>> {
    // The SDK timeline's item order is the event order. Event timestamps can
    // be skewed and must not determine which side of a read marker an event is.
    let ordered = items.iter().collect::<Vec<_>>();
    if request.own_user_id.is_empty() {
        return Some(Vec::new());
    }
    if let Some(marker) = request.fully_read_event_id.as_deref() {
        if let Some(index) = ordered.iter().position(|item| item.event_id == marker) {
            return Some(
                ordered
                    .into_iter()
                    .skip(index + 1)
                    .filter(|item| item.thread_root.is_none())
                    .filter(|item| item.sender != request.own_user_id)
                    .collect(),
            );
        }
        return reached_start.then(Vec::new);
    }
    // Without an observed marker, count-based selection would guess which
    // message IDs are unread. Callers skip resolution before reaching here.
    Some(Vec::new())
}

/// A resolver row from the compact SDK history item. That item carries no
/// sender profile, so the row has no upstream name hint: `sender_label` is
/// `None`, and Activity resolves the name at publication (#2367). Copying the
/// sender id here would publish the raw id and outrank the room member name.
pub(crate) fn activity_row(item: &MatrixTimelineItem) -> ActivityRow {
    let mut row = ActivityRow::event(
        item.room_id.clone(),
        item.event_id.clone(),
        Some(item.sender.clone()),
        String::new(),
        None,
        Some(
            crate::timeline::spoiler_masked_preview(&item.body, item.formatted_body.as_deref())
                .unwrap_or_else(|| {
                    crate::timeline::message_preview_from_mention_facts(
                        &item.body,
                        item.formatted_mentions.as_ref(),
                    )
                }),
        ),
        item.timestamp_ms,
        false,
        false,
    );
    row.preview_formulas = crate::timeline::preview_formulas(
        row.preview.as_deref().unwrap_or_default(),
        item.formatted_body.as_deref(),
    );
    row.thread_root_event_id = item.thread_root.clone();
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_activity_preview_hides_spoiler() {
        let mut message = item("$winner", 30);
        message.body = "Winner: Team Blue.".to_owned();
        message.formatted_body = Some("Winner: <span data-mx-spoiler>Team Blue</span>.".to_owned());
        assert_eq!(
            activity_row(&message).preview.as_deref(),
            Some("Winner: █████.")
        );

        let mut plain = item("$plain-winner", 30);
        plain.body = "Winner: ||Team Blue||.".to_owned();
        assert_eq!(
            activity_row(&plain).preview.as_deref(),
            Some("Winner: █████.")
        );
    }

    #[test]
    fn resolved_activity_row_says_where_its_formula_is() {
        let mut message = item("$formula", 30);
        message.body = "for $5: $A$".to_owned();
        message.formatted_body =
            Some(r#"for $5: <span data-mx-maths="A"><code>A</code></span>"#.to_owned());
        let row = activity_row(&message);
        assert_eq!(row.preview.as_deref(), Some("for $5: $A$"));
        let found: Vec<_> = row
            .preview_formulas
            .iter()
            .map(|formula| (formula.range.clone(), formula.tex.as_str()))
            .collect();
        assert_eq!(found, [(8..11, "A")]);
    }

    fn item(event_id: &str, timestamp_ms: u64) -> MatrixTimelineItem {
        MatrixTimelineItem {
            room_id: "!private:example.invalid".to_owned(),
            event_id: event_id.to_owned(),
            sender: "@private:example.invalid".to_owned(),
            timestamp_ms,
            formatted_body: None,
            formatted_mentions: None,
            body: "private body".to_owned(),
            thread_root: None,
        }
    }

    fn thread_reply(event_id: &str, timestamp_ms: u64, thread_root: &str) -> MatrixTimelineItem {
        MatrixTimelineItem {
            thread_root: Some(thread_root.to_owned()),
            ..item(event_id, timestamp_ms)
        }
    }

    #[test]
    fn marker_selects_only_later_rows_and_debug_is_redacted() {
        let items = vec![item("$older", 10), item("$marker", 20), item("$later", 30)];
        let request = ActivityResolutionRequest {
            room_id: "!private:example.invalid".to_owned(),
            fully_read_event_id: Some("$marker".to_owned()),
            own_user_id: "@self:example.invalid".to_owned(),
        };
        let selected = select_unread_items(&items, &request, false).expect("marker resolved");
        assert_eq!(
            selected
                .iter()
                .map(|item| item.event_id.as_str())
                .collect::<Vec<_>>(),
            ["$later"]
        );
        assert!(!format!("{request:?}").contains("private"));
    }

    #[test]
    fn own_message_after_marker_is_not_identified_as_unread() {
        let mut own = item("$own", 30);
        own.sender = "@self:example.invalid".to_owned();
        let items = vec![item("$marker", 10), item("$other", 20), own];
        let request = ActivityResolutionRequest {
            room_id: "!private:example.invalid".to_owned(),
            fully_read_event_id: Some("$marker".to_owned()),
            own_user_id: "@self:example.invalid".to_owned(),
        };
        let selected = select_unread_items(&items, &request, false).expect("marker resolved");
        assert_eq!(
            selected
                .iter()
                .map(|item| item.event_id.as_str())
                .collect::<Vec<_>>(),
            ["$other"]
        );
    }

    #[test]
    fn missing_marker_never_guesses_unread_event_ids_from_notification_count() {
        let items = vec![item("$new", 30), item("$old", 10)];
        let request = ActivityResolutionRequest {
            room_id: "!private:example.invalid".to_owned(),
            fully_read_event_id: Some("$missing".to_owned()),
            own_user_id: "@self:example.invalid".to_owned(),
        };
        assert!(select_unread_items(&items, &request, false).is_none());
        assert_eq!(
            select_unread_items(&items, &request, true),
            Some(Vec::new())
        );
    }

    #[test]
    fn absent_marker_never_guesses_unread_event_ids_from_notification_count() {
        let items = vec![item("$new", 30), item("$old", 10)];
        let request = ActivityResolutionRequest {
            room_id: "!private:example.invalid".to_owned(),
            fully_read_event_id: None,
            own_user_id: "@self:example.invalid".to_owned(),
        };
        assert_eq!(
            select_unread_items(&items, &request, true),
            Some(Vec::new())
        );
    }

    #[test]
    fn unread_resolved_thread_reply_row_carries_the_thread_root() {
        // #965: rows built by the unread resolver must be routable to the
        // Thread panel, not only rows built from a reconciled timeline.
        let row = activity_row(&thread_reply("$reply", 30, "$thread-root"));
        assert_eq!(row.thread_root_event_id.as_deref(), Some("$thread-root"));
        assert_eq!(activity_row(&item("$plain", 30)).thread_root_event_id, None);
    }

    #[test]
    fn unread_activity_uses_the_mention_label_and_preserves_ordinary_links() {
        let mut message = item("$unread", 30);
        message.body =
            "[同僚](https://matrix.to/#/%40bob%3Aexample.test) [資料](https://example.test/docs)"
                .into();
        message.formatted_mentions = Some(koushi_sdk::MatrixFormattedMentions {
            html: "<a href=\"https://matrix.to/#/@bob:example.test\">同僚</a> <a href=\"https://example.test/docs\">資料</a>".into(),
            user_ids: vec!["@bob:example.test".into()],
        });
        assert_eq!(
            activity_row(&message).preview.as_deref(),
            Some("@同僚 [資料](https://example.test/docs)")
        );
    }

    #[test]
    fn partial_resolution_keeps_successful_rows_and_failure_count() {
        let mut outcome = ActivityResolutionOutcome::default();
        outcome.record(Ok(vec![activity_row(&item("$resolved", 10))]));
        outcome.record(Err(OperationFailureKind::Network));

        assert_eq!(outcome.rows.len(), 1);
        assert_eq!(outcome.unresolved_room_count, 1);
        assert_eq!(outcome.failure_kind, Some(OperationFailureKind::Network));
    }
}
