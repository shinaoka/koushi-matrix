use koushi_protocol::event::{
    RoomEvent, TimelineDiff, TimelineDisplayLabelUpdate, TimelineEvent, TimelineItem,
    TimelineItemId, TimelineMessageActions, TimelineMessageSource,
};
use std::collections::{BTreeMap, VecDeque};

use koushi_state::{
    AppState, ProfileState, SessionState, genuine_sender_name_hint, resolve_sender_label,
    resolve_timeline_user_display_label,
};

pub(crate) fn timeline_projection_own_user_id(state: &AppState) -> Option<&str> {
    match &state.session {
        SessionState::Ready(info) => Some(info.user_id.as_str()),
        _ => None,
    }
}

pub(crate) fn project_room_event_display_labels(event: &mut RoomEvent, state: &AppState) {
    match event {
        RoomEvent::RoomSettingsLoaded { settings, .. }
        | RoomEvent::RoomSettingUpdated { settings, .. } => {
            koushi_state::refresh_room_settings_member_display_projection(
                settings,
                &state.profile,
                timeline_projection_own_user_id(state),
            );
        }
        _ => {}
    }
}

pub(crate) fn project_timeline_event_display_labels(event: &mut TimelineEvent, state: &AppState) {
    match event {
        TimelineEvent::InitialItems { key, items, .. } => {
            let room_id = key.room_id().to_owned();
            for item in items {
                project_timeline_item_display_labels_in_room(item, state, Some(&room_id));
            }
        }
        TimelineEvent::ItemsUpdated { key, diffs, .. } => {
            let room_id = key.room_id().to_owned();
            for diff in diffs {
                project_timeline_diff_display_labels(diff, state, Some(&room_id));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub(crate) fn project_timeline_item_display_labels(item: &mut TimelineItem, state: &AppState) {
    project_timeline_item_display_labels_in_room(item, state, None);
}

fn project_timeline_item_display_labels_in_room(
    item: &mut TimelineItem,
    state: &AppState,
    room_id: Option<&str>,
) {
    item.sender_label = timeline_sender_label(
        item.sender.as_deref(),
        item.sender_label.as_deref(),
        state,
        room_id,
    );
    // #1110: the consumer export re-derives the full authoritative policy. It
    // must never assign `is_hidden` from only one reason: that dropped the
    // deliberate content suppression of bodyless technical state events and
    // resurrected them as blank rows.
    // #1141: like the actor-side `apply_timeline_item_visibility`, the policy
    // applies to SDK event rows only. A synthetic display row (a withheld or
    // pending thread-root slot carrying the reply chip) is bodyless by
    // construction, and a local echo is not yet an SDK event; both keep the
    // visibility their projection assigned.
    if matches!(item.id, TimelineItemId::Event { .. }) {
        item.is_hidden = crate::timeline::timeline_item_is_hidden(
            item,
            state.settings.values.display.hide_redacted,
            koushi_state::is_ignored_user(&state.profile, item.sender.as_deref()),
            state.settings.values.display.show_room_and_member_changes,
        );
    }
    if let Some(reply_quote) = item.reply_quote.as_mut() {
        reply_quote.sender_label = timeline_sender_label(
            reply_quote.sender.as_deref(),
            reply_quote.sender_label.as_deref(),
            state,
            room_id,
        );
    }
    if let Some(thread_summary) = item.thread_summary.as_mut() {
        thread_summary.latest_sender_label = timeline_sender_label(
            thread_summary.latest_sender.as_deref(),
            thread_summary.latest_sender_label.as_deref(),
            state,
            room_id,
        );
    }
    for reaction in &mut item.reactions {
        for sender in &mut reaction.sender_preview {
            sender.display_label = timeline_sender_label(
                Some(sender.user_id.as_str()),
                sender.display_label.as_deref(),
                state,
                room_id,
            );
        }
    }
}

fn project_timeline_diff_display_labels(
    diff: &mut TimelineDiff,
    state: &AppState,
    room_id: Option<&str>,
) {
    match diff {
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => {
            project_timeline_item_display_labels_in_room(item, state, room_id)
        }
        TimelineDiff::Reset { items } => {
            for item in items {
                project_timeline_item_display_labels_in_room(item, state, room_id);
            }
        }
        TimelineDiff::Remove { .. } | TimelineDiff::Truncate { .. } | TimelineDiff::Clear => {}
    }
}

/// The timeline's sender label: the one Rust policy (#2367) shared with the
/// profile-change patch and Activity rows. `upstream_display_label` is the SDK
/// hint; a hint equal to the sender id (a pending send) is not a name.
fn timeline_sender_label(
    sender: Option<&str>,
    upstream_display_label: Option<&str>,
    state: &AppState,
    room_id: Option<&str>,
) -> Option<String> {
    let sender = sender?;
    resolve_sender_label(
        &state.profile,
        room_id,
        Some(sender),
        upstream_display_label,
        timeline_projection_own_user_id(state),
    )
}

/// Per-consumer record of the genuine SDK sender-name hints this consumer's
/// timeline rows were projected from, by room and sender (#2367).
///
/// A profile or alias change reaches already-published rows as a
/// `DisplayLabelsUpdated` patch. One label per user cannot be right in every
/// room: a sender can carry a different genuine room name in each, and an
/// account-wide name must not replace it. The consumer connection therefore
/// re-projects each patch entry per room it has shown the sender in, through
/// the same policy and with the same hint as the initial projection.
#[derive(Default)]
pub(crate) struct TimelineSenderHints {
    rooms: BTreeMap<String, BTreeMap<String, Option<String>>>,
    room_order: VecDeque<String>,
}

const MAX_SENDER_HINT_ROOMS: usize = 512;
const MAX_SENDER_HINT_USERS_PER_ROOM: usize = 2_048;

impl TimelineSenderHints {
    /// Record the raw (pre-projection) sender hints of a timeline event.
    pub(crate) fn observe(&mut self, event: &TimelineEvent) {
        match event {
            TimelineEvent::InitialItems { key, items, .. } => {
                for item in items {
                    self.observe_item(key.room_id(), item);
                }
            }
            TimelineEvent::ItemsUpdated { key, diffs, .. } => {
                for diff in diffs {
                    match diff {
                        TimelineDiff::PushFront { item }
                        | TimelineDiff::PushBack { item }
                        | TimelineDiff::Insert { item, .. }
                        | TimelineDiff::Set { item, .. } => self.observe_item(key.room_id(), item),
                        TimelineDiff::Reset { items } => {
                            for item in items {
                                self.observe_item(key.room_id(), item);
                            }
                        }
                        TimelineDiff::Remove { .. }
                        | TimelineDiff::Truncate { .. }
                        | TimelineDiff::Clear => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn observe_item(&mut self, room_id: &str, item: &TimelineItem) {
        self.record(
            room_id,
            item.sender.as_deref(),
            item.sender_label.as_deref(),
        );
        if let Some(quote) = &item.reply_quote {
            self.record(
                room_id,
                quote.sender.as_deref(),
                quote.sender_label.as_deref(),
            );
        }
        if let Some(summary) = &item.thread_summary {
            self.record(
                room_id,
                summary.latest_sender.as_deref(),
                summary.latest_sender_label.as_deref(),
            );
        }
        for reaction in &item.reactions {
            for sender in &reaction.sender_preview {
                self.record(
                    room_id,
                    Some(sender.user_id.as_str()),
                    sender.display_label.as_deref(),
                );
            }
        }
    }

    /// A genuine hint replaces the recorded one; an observation without a hint
    /// only records that the sender appears in the room, keeping an earlier
    /// genuine hint (a pending profile does not erase a known name).
    fn record(&mut self, room_id: &str, sender: Option<&str>, hint: Option<&str>) {
        let Some(sender) = sender.map(str::trim).filter(|sender| !sender.is_empty()) else {
            return;
        };
        if room_id.trim().is_empty() {
            return;
        }
        let hint = genuine_sender_name_hint(sender, hint);
        if !self.rooms.contains_key(room_id) {
            if self.rooms.len() >= MAX_SENDER_HINT_ROOMS
                && let Some(oldest) = self.room_order.pop_front()
            {
                self.rooms.remove(&oldest);
            }
            self.rooms.insert(room_id.to_owned(), BTreeMap::new());
            self.room_order.push_back(room_id.to_owned());
        }
        let senders = self
            .rooms
            .get_mut(room_id)
            .expect("room entry inserted above");
        if let Some(recorded) = senders.get_mut(sender) {
            if let Some(hint) = hint {
                *recorded = Some(hint.to_owned());
            }
        } else if senders.len() < MAX_SENDER_HINT_USERS_PER_ROOM {
            senders.insert(sender.to_owned(), hint.map(str::to_owned));
        }
    }

    /// Re-project a profile-change patch per room this consumer has shown each
    /// user in. A user shown in no recorded room keeps the account-wide entry.
    pub(crate) fn project_label_updates(
        &self,
        labels: &mut Vec<TimelineDisplayLabelUpdate>,
        state: &AppState,
    ) {
        let own_user_id = timeline_projection_own_user_id(state);
        let mut projected = Vec::with_capacity(labels.len());
        for label in labels.drain(..) {
            if label.room_id.is_some() {
                projected.push(label);
                continue;
            }
            let mut scoped = self
                .rooms
                .iter()
                .filter_map(|(room_id, senders)| {
                    senders
                        .get(&label.user_id)
                        .map(|hint| TimelineDisplayLabelUpdate {
                            user_id: label.user_id.clone(),
                            room_id: Some(room_id.clone()),
                            display_label: resolve_sender_label(
                                &state.profile,
                                Some(room_id),
                                Some(&label.user_id),
                                hint.as_deref(),
                                own_user_id,
                            )
                            .unwrap_or_default(),
                        })
                })
                .peekable();
            if scoped.peek().is_some() {
                projected.extend(scoped);
            } else {
                projected.push(label);
            }
        }
        *labels = projected;
    }
}

pub(crate) fn derive_display_label_updates_for_user_ids<'a>(
    profile: &ProfileState,
    own_user_id: Option<&str>,
    user_ids: impl IntoIterator<Item = &'a str>,
) -> Vec<TimelineDisplayLabelUpdate> {
    let mut seen = std::collections::BTreeSet::new();
    let mut updates = Vec::new();
    let mut push = |user_id: &str| {
        if !seen.insert(user_id.to_owned()) {
            return;
        }
        updates.push(TimelineDisplayLabelUpdate {
            user_id: user_id.to_owned(),
            room_id: None,
            display_label: resolve_timeline_user_display_label(profile, user_id, None, own_user_id)
                .unwrap_or_default(),
        });
    };
    for uid in user_ids {
        push(uid);
    }
    updates
}

pub(crate) fn message_actions_for_timeline_item(
    room_id: &str,
    item_id: &TimelineItemId,
    body: Option<&str>,
    has_media: bool,
    is_redacted: bool,
    is_message_like: bool,
) -> TimelineMessageActions {
    let TimelineItemId::Event { event_id } = item_id else {
        return TimelineMessageActions::default();
    };
    let has_body = body.is_some_and(|body| !body.is_empty());
    let permalink = matrix_to_event_permalink(room_id, event_id);
    TimelineMessageActions {
        can_copy: has_body && !is_redacted,
        can_forward: has_body && !is_redacted,
        can_reply: !is_redacted && !event_id.trim().is_empty() && (body.is_some() || has_media),
        // #1704: only a remote message-like event is pinnable; state events
        // and room notices are not (Element X offers Pin on remote events only).
        can_pin: is_message_like && !is_redacted && !event_id.trim().is_empty(),
        can_permalink: permalink.is_some(),
        can_view_source: !event_id.trim().is_empty(),
        permalink,
        editable_document: None,
    }
}

pub(crate) fn matrix_to_event_permalink(room_id: &str, event_id: &str) -> Option<String> {
    if room_id.trim().is_empty() || event_id.trim().is_empty() {
        return None;
    }
    Some(format!(
        "https://matrix.to/#/{}/{}",
        percent_encode_matrix_to_component(room_id),
        percent_encode_matrix_to_component(event_id),
    ))
}

fn percent_encode_matrix_to_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'!') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(hex_digit(byte >> 4));
            encoded.push(hex_digit(byte & 0x0f));
        }
    }
    encoded
}

fn hex_digit(value: u8) -> char {
    match value {
        0..=9 => (b'0' + value) as char,
        10..=15 => (b'A' + value - 10) as char,
        _ => unreachable!(),
    }
}

pub(crate) fn message_source_for_timeline_item(
    item: &TimelineItem,
) -> Option<TimelineMessageSource> {
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    Some(TimelineMessageSource {
        event_id: event_id.clone(),
        sender: item.sender.clone(),
        timestamp_ms: item.timestamp_ms,
        body: item.body.clone(),
        in_reply_to_event_id: item.in_reply_to_event_id.clone(),
        thread_root: item.thread_root.clone(),
        is_redacted: item.is_redacted,
        is_edited: item.is_edited,
        has_media: item.media.is_some(),
        megolm_session_fingerprint: None,
        megolm_message_index: None,
        megolm_session_rotation_reason: None,
        original_json: None,
    })
}

#[cfg(test)]
mod issue_1110_tests;
#[cfg(test)]
mod sender_label_patch_tests;
#[cfg(test)]
mod tests;
