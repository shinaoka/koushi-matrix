//! Rust-owned MSC3381 poll domain model, validation, aggregation, and projection (#50).
//!
//! Keeps all poll semantics (question/option bounds, disclosed vs undisclosed
//! result visibility, last-vote-wins per voter, dedupe of repeated responses
//! and duplicate option selections, end locking, and creator-only end guards)
//! strictly in Rust so renderers only render projected DTOs and dispatch typed
//! commands.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

use serde::{Deserialize, Serialize};

use crate::CatalogLocale;

/// Localized fallback text (`org.matrix.msc1767.text`) emitted on `m.poll.end`
/// events for Matrix clients that do not render MSC3381 polls natively.
///
/// Follows the Rust-resolved [`CatalogLocale`] (pseudo renders as English,
/// matching [`crate::notification_text`]).
pub fn poll_ended_fallback_text(locale: CatalogLocale) -> &'static str {
    match locale {
        CatalogLocale::En | CatalogLocale::Pseudo => "Poll ended.",
        CatalogLocale::Ja => "投票が終了しました。",
        CatalogLocale::Ko => "투표가 종료되었습니다.",
        CatalogLocale::ZhHans => "投票已结束。",
        CatalogLocale::ZhHant => "投票已結束。",
    }
}

/// Minimum number of options required when creating a new poll.
pub const POLL_MIN_OPTIONS: usize = 2;

/// Maximum number of options allowed by MSC3381 (`org.matrix.msc3381.poll.start`).
pub const POLL_MAX_OPTIONS: usize = 20;

/// MSC3381 poll visibility kind.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PollKind {
    /// Live tally is visible while the poll is open and after it ends.
    #[default]
    Disclosed,
    /// Tally stays hidden until the poll ends; never exposes per-voter detail.
    Undisclosed,
}

/// Validation failures for creating a new poll (`StartPoll`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PollValidationError {
    EmptyQuestion,
    TooFewOptions,
    TooManyOptions,
    EmptyOption,
    InvalidMaxSelections,
}

/// Raw user input for starting a poll.
#[derive(Clone, Eq, PartialEq)]
pub struct PollStartInput {
    pub question: String,
    pub options: Vec<String>,
    pub kind: PollKind,
    pub max_selections: u8,
}

impl fmt::Debug for PollStartInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollStartInput")
            .field("question", &"PollQuestion(..)")
            .field("option_count", &self.options.len())
            .field("kind", &self.kind)
            .field("max_selections", &self.max_selections)
            .finish()
    }
}

/// Normalized, validated poll creation specification.
#[derive(Clone, Eq, PartialEq)]
pub struct ValidatedPollStart {
    pub question: String,
    pub options: Vec<String>,
    pub kind: PollKind,
    pub max_selections: u8,
}

impl ValidatedPollStart {
    /// Element X-compatible plain-text fallback (`org.matrix.msc1767.text`)
    /// for clients that do not render MSC3381 polls natively.
    pub fn fallback_text(&self) -> String {
        self.options
            .iter()
            .enumerate()
            .fold(self.question.clone(), |mut acc, (index, answer)| {
                let _ = write!(&mut acc, "\n{}. {answer}", index + 1);
                acc
            })
    }
}

impl fmt::Debug for ValidatedPollStart {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ValidatedPollStart")
            .field("question", &"PollQuestion(..)")
            .field("option_count", &self.options.len())
            .field("kind", &self.kind)
            .field("max_selections", &self.max_selections)
            .finish()
    }
}

/// Validate and trim a `StartPoll` request against MSC3381 bounds.
pub fn validate_poll_start(
    input: PollStartInput,
) -> Result<ValidatedPollStart, PollValidationError> {
    let question = input.question.trim().to_owned();
    if question.is_empty() {
        return Err(PollValidationError::EmptyQuestion);
    }
    if input.options.len() < POLL_MIN_OPTIONS {
        return Err(PollValidationError::TooFewOptions);
    }
    if input.options.len() > POLL_MAX_OPTIONS {
        return Err(PollValidationError::TooManyOptions);
    }
    let mut options = Vec::with_capacity(input.options.len());
    for raw in input.options {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(PollValidationError::EmptyOption);
        }
        options.push(trimmed.to_owned());
    }
    let max_allowed = u8::try_from(options.len()).unwrap_or(u8::MAX);
    if input.max_selections == 0 || input.max_selections > max_allowed {
        return Err(PollValidationError::InvalidMaxSelections);
    }
    Ok(ValidatedPollStart {
        question,
        options,
        kind: input.kind,
        max_selections: input.max_selections,
    })
}

/// One answer option in a poll start event.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollOptionSpec {
    pub id: String,
    pub text: String,
}

impl fmt::Debug for PollOptionSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollOptionSpec")
            .field("id", &"PollOptionId(..)")
            .field("text", &"PollOptionText(..)")
            .finish()
    }
}

/// A single `m.poll.response` event fed into [`PollAggregate`].
#[derive(Clone, Eq, PartialEq)]
pub struct PollResponseInput {
    pub sender: String,
    pub timestamp_ms: u64,
    pub answer_ids: Vec<String>,
    pub event_id: String,
}

impl fmt::Debug for PollResponseInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollResponseInput")
            .field("sender", &"UserId(..)")
            .field("timestamp_ms", &self.timestamp_ms)
            .field("answer_count", &self.answer_ids.len())
            .field("event_id", &"EventId(..)")
            .finish()
    }
}

/// A single `m.poll.end` event fed into [`PollAggregate`].
#[derive(Clone, Eq, PartialEq)]
pub struct PollEndInput {
    pub sender: String,
    pub timestamp_ms: u64,
}

impl fmt::Debug for PollEndInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollEndInput")
            .field("sender", &"UserId(..)")
            .field("timestamp_ms", &self.timestamp_ms)
            .finish()
    }
}

/// Projected per-option state rendered by UI views.
///
/// Never carries voter user IDs so undisclosed polls cannot leak per-voter
/// detail across the DTO or Debug boundary.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollOptionProjection {
    pub id: String,
    pub text: String,
    /// `Some(count)` when results are visible (`Disclosed` or `is_ended`);
    /// `None` while an `Undisclosed` poll is still open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vote_count: Option<u64>,
    pub voted_by_me: bool,
    pub is_winner: bool,
}

impl fmt::Debug for PollOptionProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollOptionProjection")
            .field("id", &"PollOptionId(..)")
            .field("text", &"PollOptionText(..)")
            .field("vote_count", &self.vote_count)
            .field("voted_by_me", &self.voted_by_me)
            .field("is_winner", &self.is_winner)
            .finish()
    }
}

/// Rust-owned projection of an MSC3381 poll attached to a timeline item.
///
/// React renders this DTO verbatim and dispatches `CastVote` / `EndPoll`
/// commands; it performs no vote counting, winner calculation, or permission
/// inference.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePoll {
    pub question: String,
    pub kind: PollKind,
    pub max_selections: u8,
    pub options: Vec<PollOptionProjection>,
    #[serde(default)]
    pub own_vote_option_ids: Vec<String>,
    /// Rust-owned multi-select selection that has been dispatched as a
    /// `CastVote` payload but is not yet confirmed by `own_vote_option_ids`
    /// (#2519). `None` means the selection equals the confirmed own vote.
    /// Driven only by [`TimelinePoll::reduce_selection`]; the core mutation
    /// lane holds the reduced copy, so projected timeline items carry `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_option_ids: Option<Vec<String>>,
    /// Total counted votes when results are visible (`Disclosed` or `is_ended`);
    /// `None` while an `Undisclosed` poll is still open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_votes: Option<u64>,
    pub results_visible: bool,
    pub is_ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    #[serde(default)]
    pub has_been_edited: bool,
    pub can_vote: bool,
    pub can_end: bool,
}

impl fmt::Debug for TimelinePoll {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelinePoll")
            .field("question", &"PollQuestion(..)")
            .field("kind", &self.kind)
            .field("max_selections", &self.max_selections)
            .field("option_count", &self.options.len())
            .field("own_vote_count", &self.own_vote_option_ids.len())
            .field(
                "pending_count",
                &self.pending_option_ids.as_ref().map(Vec::len),
            )
            .field("total_votes", &self.total_votes)
            .field("results_visible", &self.results_visible)
            .field("is_ended", &self.is_ended)
            .field("ended_at_ms", &self.ended_at_ms)
            .field("has_been_edited", &self.has_been_edited)
            .field("can_vote", &self.can_vote)
            .field("can_end", &self.can_end)
            .finish()
    }
}

/// Serializable input to the Rust-owned poll selection reducer (#2519).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PollSelectionEvent {
    /// The viewer clicked an option.
    #[serde(rename_all = "camelCase")]
    Toggle { option_id: String },
    /// The `CastVote` dispatched for the pending selection failed or was
    /// rejected; the selection falls back to the confirmed own vote.
    VoteFailed,
}

impl fmt::Debug for PollSelectionEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toggle { .. } => formatter
                .debug_struct("Toggle")
                .field("option_id", &"PollOptionId(..)")
                .finish(),
            Self::VoteFailed => formatter.write_str("VoteFailed"),
        }
    }
}

impl TimelinePoll {
    /// The selection the next toggle starts from: the pending selection when
    /// one is outstanding, otherwise the confirmed own vote.
    pub fn effective_selection(&self) -> &[String] {
        self.pending_option_ids
            .as_deref()
            .unwrap_or(&self.own_vote_option_ids)
    }

    /// Carry an outstanding pending selection over from the previous
    /// projection of the same poll, unless the confirmed own vote changed
    /// (a confirmed vote supersedes the pending one).
    pub fn carry_pending_selection_from(&mut self, previous: &TimelinePoll) {
        if self.pending_option_ids.is_none()
            && previous.own_vote_option_ids == self.own_vote_option_ids
        {
            self.pending_option_ids
                .clone_from(&previous.pending_option_ids);
        }
    }

    /// Apply a selection event and return the `CastVote` option IDs to
    /// dispatch, if any.
    ///
    /// Policy: single-select polls dispatch the clicked option; multi-select
    /// polls toggle the option in the effective selection, ignore a selection
    /// beyond `max_selections`, and never dispatch an empty selection. Ended,
    /// non-votable polls and unknown options dispatch nothing. `VoteFailed`
    /// drops the pending selection and dispatches nothing.
    pub fn reduce_selection(&mut self, event: PollSelectionEvent) -> Option<Vec<String>> {
        let option_id = match event {
            PollSelectionEvent::VoteFailed => {
                self.pending_option_ids = None;
                return None;
            }
            PollSelectionEvent::Toggle { option_id } => option_id,
        };
        if self.is_ended
            || !self.can_vote
            || !self.options.iter().any(|option| option.id == option_id)
        {
            return None;
        }
        let next = if self.max_selections <= 1 {
            vec![option_id]
        } else {
            let current = self.effective_selection();
            if current.contains(&option_id) {
                current
                    .iter()
                    .filter(|id| **id != option_id)
                    .cloned()
                    .collect()
            } else if current.len() < usize::from(self.max_selections) {
                let mut next = current.to_vec();
                next.push(option_id);
                next
            } else {
                return None;
            }
        };
        if next.is_empty() {
            return None;
        }
        self.pending_option_ids = (next != self.own_vote_option_ids).then(|| next.clone());
        Some(next)
    }
}

#[cfg(test)]
mod pending_selection_tests {
    use super::*;

    #[test]
    fn pending_selection_round_trips_and_failure_restores_confirmed_vote() {
        let options = ["a", "b", "c"]
            .into_iter()
            .map(|id| PollOptionSpec {
                id: id.into(),
                text: id.into(),
            })
            .collect();
        let mut first = PollAggregate::new(
            "creator".into(),
            "first".into(),
            PollKind::Disclosed,
            2,
            options,
        )
        .project(Some("viewer"), true, false);
        first.own_vote_option_ids = vec!["a".into()];
        let mut second = first.clone();

        let toggle = |poll: &mut TimelinePoll, id: &str| {
            let event = PollSelectionEvent::Toggle {
                option_id: id.into(),
            };
            let wire = serde_json::to_string(&event).unwrap();
            poll.reduce_selection(serde_json::from_str(&wire).unwrap())
        };
        assert_eq!(toggle(&mut first, "b"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(toggle(&mut first, "c"), None);
        assert_eq!(toggle(&mut second, "c"), Some(vec!["a".into(), "c".into()]));

        let wire = serde_json::to_string(&first).unwrap();
        let mut first: TimelinePoll = serde_json::from_str(&wire).unwrap();
        assert_eq!(toggle(&mut first, "a"), Some(vec!["b".into()]));
        assert_eq!(toggle(&mut first, "b"), None);
        let failure = serde_json::to_string(&PollSelectionEvent::VoteFailed).unwrap();
        first.reduce_selection(serde_json::from_str(&failure).unwrap());
        assert_eq!(toggle(&mut first, "a"), None);
        assert_eq!(toggle(&mut second, "a"), Some(vec!["c".into()]));
    }

    fn poll(max_selections: u8, own: &[&str]) -> TimelinePoll {
        let options = ["a", "b", "c"]
            .into_iter()
            .map(|id| PollOptionSpec {
                id: id.into(),
                text: id.into(),
            })
            .collect();
        let mut poll = PollAggregate::new(
            "creator".into(),
            "q".into(),
            PollKind::Disclosed,
            max_selections,
            options,
        )
        .project(Some("viewer"), true, false);
        poll.own_vote_option_ids = own.iter().map(|id| (*id).to_owned()).collect();
        poll
    }

    fn toggle(id: &str) -> PollSelectionEvent {
        PollSelectionEvent::Toggle {
            option_id: id.into(),
        }
    }

    #[test]
    fn single_select_dispatches_clicked_option_only() {
        let mut single = poll(1, &["a"]);
        assert_eq!(single.reduce_selection(toggle("b")), Some(vec!["b".into()]));
        assert_eq!(single.reduce_selection(toggle("c")), Some(vec!["c".into()]));
        assert_eq!(single.reduce_selection(toggle("a")), Some(vec!["a".into()]));
        assert_eq!(single.pending_option_ids, None);
    }

    #[test]
    fn guards_reject_unknown_ended_and_non_votable_polls() {
        let mut open = poll(2, &[]);
        assert_eq!(open.reduce_selection(toggle("zzz")), None);
        assert_eq!(open.pending_option_ids, None);
        let mut ended = poll(2, &[]);
        ended.is_ended = true;
        assert_eq!(ended.reduce_selection(toggle("a")), None);
        let mut locked = poll(2, &[]);
        locked.can_vote = false;
        assert_eq!(locked.reduce_selection(toggle("a")), None);
    }

    #[test]
    fn pending_survives_reprojection_until_own_vote_changes() {
        let mut previous = poll(3, &["a"]);
        assert_eq!(
            previous.reduce_selection(toggle("b")),
            Some(vec!["a".into(), "b".into()])
        );
        let mut unrelated = poll(3, &["a"]);
        unrelated.carry_pending_selection_from(&previous);
        assert_eq!(unrelated.effective_selection(), ["a", "b"]);
        let mut confirmed = poll(3, &["a", "b"]);
        confirmed.carry_pending_selection_from(&previous);
        assert_eq!(confirmed.pending_option_ids, None);
        assert_eq!(confirmed.effective_selection(), ["a", "b"]);
    }

    #[test]
    fn wire_shape_is_tagged_camel_case_and_pending_is_omitted_when_none() {
        assert_eq!(
            serde_json::to_value(toggle("a")).unwrap(),
            serde_json::json!({"kind": "toggle", "optionId": "a"})
        );
        assert_eq!(
            serde_json::to_value(PollSelectionEvent::VoteFailed).unwrap(),
            serde_json::json!({"kind": "voteFailed"})
        );
        let mut multi = poll(2, &["a"]);
        assert!(
            serde_json::to_value(&multi)
                .unwrap()
                .get("pendingOptionIds")
                .is_none()
        );
        multi.reduce_selection(toggle("b"));
        assert_eq!(
            serde_json::to_value(&multi).unwrap()["pendingOptionIds"],
            serde_json::json!(["a", "b"])
        );
    }
}

/// Validation failures for casting a vote (`CastVote`).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PollVoteValidationError {
    PollEnded,
    NotVotable,
    EmptySelection,
    UnknownOption,
    TooManySelections,
}

/// Validate and deduplicate a `CastVote` selection against the current
/// Rust-projected poll state.
pub fn validate_poll_vote(
    poll: &TimelinePoll,
    option_ids: &[String],
) -> Result<Vec<String>, PollVoteValidationError> {
    if poll.is_ended {
        return Err(PollVoteValidationError::PollEnded);
    }
    if !poll.can_vote {
        return Err(PollVoteValidationError::NotVotable);
    }
    let valid_ids: BTreeSet<&str> = poll.options.iter().map(|opt| opt.id.as_str()).collect();
    let mut deduped = Vec::with_capacity(option_ids.len());
    let mut seen = BTreeSet::new();
    for id in option_ids {
        if !valid_ids.contains(id.as_str()) {
            return Err(PollVoteValidationError::UnknownOption);
        }
        if seen.insert(id.as_str()) {
            deduped.push(id.clone());
        }
    }
    if deduped.is_empty() {
        return Err(PollVoteValidationError::EmptySelection);
    }
    if deduped.len() > usize::from(poll.max_selections.max(1)) {
        return Err(PollVoteValidationError::TooManySelections);
    }
    Ok(deduped)
}

/// Project compiled per-option votes into a private-data-safe [`TimelinePoll`].
///
/// Used both by [`PollAggregate::project`] and by `koushi-core`'s SDK
/// `PollResult` adapter so every poll projection shares one authoritative rule
/// for vote deduplication, own-vote tracking, disclosed/undisclosed visibility,
/// winner detection, and action permissions.
#[expect(
    clippy::too_many_arguments,
    reason = "single authoritative poll projection entry point shared by state model and SDK adapter"
)]
pub fn project_poll_from_votes(
    question: String,
    kind: PollKind,
    max_selections: u8,
    options: Vec<PollOptionSpec>,
    votes: &BTreeMap<String, Vec<String>>,
    creator_user_id: Option<&str>,
    viewer_user_id: Option<&str>,
    ended_at_ms: Option<u64>,
    has_been_edited: bool,
    has_event_id: bool,
    is_redacted: bool,
) -> TimelinePoll {
    let bounded_options: Vec<PollOptionSpec> = options.into_iter().take(POLL_MAX_OPTIONS).collect();
    let clamped_max = max_selections
        .max(1)
        .min(u8::try_from(bounded_options.len().max(1)).unwrap_or(u8::MAX));
    let is_ended = ended_at_ms.is_some();
    let results_visible = kind == PollKind::Disclosed || is_ended;

    let mut raw_counts = Vec::with_capacity(bounded_options.len());
    let mut own_vote_option_ids = Vec::new();
    let mut total_count: u64 = 0;
    let mut max_vote_count: u64 = 0;

    for option in &bounded_options {
        let unique_voters: BTreeSet<&str> = votes
            .get(&option.id)
            .map(|voters| voters.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let count = u64::try_from(unique_voters.len()).unwrap_or(u64::MAX);
        let voted_by_me = viewer_user_id.is_some_and(|me| unique_voters.contains(me));
        if voted_by_me {
            own_vote_option_ids.push(option.id.clone());
        }
        total_count = total_count.saturating_add(count);
        if count > max_vote_count {
            max_vote_count = count;
        }
        raw_counts.push((count, voted_by_me));
    }

    let projected_options = bounded_options
        .into_iter()
        .zip(raw_counts)
        .map(|(option, (count, voted_by_me))| {
            let is_winner = is_ended && max_vote_count > 0 && count == max_vote_count;
            PollOptionProjection {
                id: option.id,
                text: option.text,
                vote_count: results_visible.then_some(count),
                voted_by_me,
                is_winner,
            }
        })
        .collect();

    let can_vote = !is_ended && has_event_id && !is_redacted;
    let can_end = !is_ended
        && has_event_id
        && !is_redacted
        && creator_user_id.is_some()
        && creator_user_id == viewer_user_id;

    TimelinePoll {
        question,
        kind,
        max_selections: clamped_max,
        options: projected_options,
        own_vote_option_ids,
        pending_option_ids: None,
        total_votes: results_visible.then_some(total_count),
        results_visible,
        is_ended,
        ended_at_ms,
        has_been_edited,
        can_vote,
        can_end,
    }
}

#[derive(Clone, Eq, PartialEq)]
struct StoredResponse {
    sender: String,
    timestamp_ms: u64,
    sequence: u64,
    event_id: String,
    answer_ids: Vec<String>,
}

/// Pure Rust MSC3381 poll aggregator: owns start metadata, deduplicated
/// responses (last-vote-wins per voter), and creator-only end state.
#[derive(Clone, Eq, PartialEq)]
pub struct PollAggregate {
    creator_user_id: String,
    question: String,
    kind: PollKind,
    max_selections: u8,
    options: Vec<PollOptionSpec>,
    responses: Vec<StoredResponse>,
    seen_event_ids: BTreeSet<String>,
    next_sequence: u64,
    ended_at_ms: Option<u64>,
    has_been_edited: bool,
}

impl fmt::Debug for PollAggregate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PollAggregate")
            .field("kind", &self.kind)
            .field("max_selections", &self.max_selections)
            .field("option_count", &self.options.len())
            .field("response_count", &self.responses.len())
            .field("ended_at_ms", &self.ended_at_ms)
            .field("has_been_edited", &self.has_been_edited)
            .finish()
    }
}

impl PollAggregate {
    pub fn new(
        creator_user_id: String,
        question: String,
        kind: PollKind,
        max_selections: u8,
        options: Vec<PollOptionSpec>,
    ) -> Self {
        let bounded_options: Vec<PollOptionSpec> =
            options.into_iter().take(POLL_MAX_OPTIONS).collect();
        let clamped_max = max_selections
            .max(1)
            .min(u8::try_from(bounded_options.len().max(1)).unwrap_or(u8::MAX));
        Self {
            creator_user_id,
            question,
            kind,
            max_selections: clamped_max,
            options: bounded_options,
            responses: Vec::new(),
            seen_event_ids: BTreeSet::new(),
            next_sequence: 0,
            ended_at_ms: None,
            has_been_edited: false,
        }
    }

    /// Record a poll response event. Duplicate `event_id`s are ignored;
    /// last-vote-wins per voter and `ended_at_ms` cutoffs are evaluated
    /// deterministically during projection.
    pub fn apply_response(&mut self, response: PollResponseInput) {
        if !response.event_id.is_empty() && !self.seen_event_ids.insert(response.event_id.clone()) {
            return;
        }
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.responses.push(StoredResponse {
            sender: response.sender,
            timestamp_ms: response.timestamp_ms,
            sequence,
            event_id: response.event_id,
            answer_ids: response.answer_ids,
        });
    }

    /// Record a poll end event. Only the poll creator may end the poll; once
    /// recorded, the end timestamp is monotonic and is never replaced by an
    /// earlier or duplicate end event (subsequent ends return `false`).
    pub fn apply_end(&mut self, end: PollEndInput) -> bool {
        if end.sender != self.creator_user_id || self.ended_at_ms.is_some() {
            return false;
        }
        self.ended_at_ms = Some(end.timestamp_ms);
        true
    }

    /// Project the current poll state for `viewer_user_id`.
    pub fn project(
        &self,
        viewer_user_id: Option<&str>,
        has_event_id: bool,
        is_redacted: bool,
    ) -> TimelinePoll {
        let valid_option_ids: BTreeSet<&str> =
            self.options.iter().map(|opt| opt.id.as_str()).collect();
        let max_selections = usize::from(self.max_selections.max(1));

        // Select the latest valid-timestamp response per voter (last-vote-wins).
        let mut latest_by_voter: BTreeMap<&str, &StoredResponse> = BTreeMap::new();
        for resp in &self.responses {
            if let Some(ended_at) = self.ended_at_ms
                && resp.timestamp_ms > ended_at
            {
                continue;
            }
            let replace = match latest_by_voter.get(resp.sender.as_str()) {
                None => true,
                Some(current) => {
                    (resp.timestamp_ms, resp.sequence, resp.event_id.as_str())
                        > (
                            current.timestamp_ms,
                            current.sequence,
                            current.event_id.as_str(),
                        )
                }
            };
            if replace {
                latest_by_voter.insert(resp.sender.as_str(), resp);
            }
        }

        let mut votes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (voter, resp) in latest_by_voter {
            let mut chosen = BTreeSet::new();
            for answer_id in &resp.answer_ids {
                if !valid_option_ids.contains(answer_id.as_str()) {
                    continue;
                }
                if chosen.insert(answer_id.as_str()) {
                    votes
                        .entry(answer_id.clone())
                        .or_default()
                        .push(voter.to_owned());
                    if chosen.len() >= max_selections {
                        break;
                    }
                }
            }
        }

        project_poll_from_votes(
            self.question.clone(),
            self.kind,
            self.max_selections,
            self.options.clone(),
            &votes,
            Some(self.creator_user_id.as_str()),
            viewer_user_id,
            self.ended_at_ms,
            self.has_been_edited,
            has_event_id,
            is_redacted,
        )
    }
}
