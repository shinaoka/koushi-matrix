//! Renders the display slots into display rows (#2701).
//!
//! A display row is its canonical item plus a few display-only fields. The
//! rows are described over borrowed items first, so a batch copies the payload
//! only of the rows that differ from the ones already on display.
use super::*;
use koushi_protocol::event::{ThreadSummaryDto, TimelineMedia};

/// One display row before it is copied: the item and what the display shows
/// over it.
pub(super) struct DisplayRow<'a> {
    item: &'a TimelineItem,
    metadata: TimelineDisplayMetadata,
    send_state: Option<TimelineSendState>,
    /// Fills an empty `sender_avatar`.
    own_avatar: Option<AvatarImage>,
    /// Replaces the item's own summary on a thread root.
    thread_summary: Option<ThreadSummaryDto>,
    document_version: Option<MarkdownDocumentVersion>,
}

/// Where a row of the next display comes from.
enum Placed {
    /// Already on display, at this index.
    Kept(usize),
    New(Box<TimelineItem>),
}

impl DisplayProjectionState {
    /// Brings `display_items` up to date with the slots and returns the diffs
    /// from the previous display, and whether they had to fall back to a Reset.
    ///
    /// The displayed list is only read until the next one is projected and its
    /// diffs are built; writing it is the last step.
    pub(super) fn render_display_items(
        &mut self,
        context: &DisplayProjectionContext,
        translation_ambiguous: bool,
    ) -> (Vec<TimelineDiff>, bool) {
        let displayed = &self.display_items;
        let mut displayed_by_row_id = displayed
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                Some((item.display_metadata.as_ref()?.row_id.as_str(), index))
            })
            .collect::<HashMap<_, _>>();
        let placed = project_display_rows(self, context)
            .into_iter()
            .map(|row| {
                // Taken out of the map: a displayed row is kept at most once.
                match displayed_by_row_id.remove(row.metadata.row_id.as_str()) {
                    Some(index) if row.is_shown_by(&displayed[index]) => Placed::Kept(index),
                    _ => Placed::New(Box::new(row.into_item())),
                }
            })
            .collect::<Vec<_>>();
        let next = placed
            .iter()
            .map(|row| match row {
                Placed::Kept(index) => &displayed[*index],
                Placed::New(item) => item,
            })
            .collect::<Vec<_>>();
        let result = finalize_display_projection_diffs(displayed, &next, translation_ambiguous);
        place_rows(&mut self.display_items, placed);
        result
    }
}

/// Turns `displayed` into the placed rows in place. Only the part between the
/// rows kept at both ends is rebuilt.
fn place_rows(displayed: &mut Vec<TimelineItem>, mut placed: Vec<Placed>) {
    let prefix = placed
        .iter()
        .enumerate()
        .take_while(|(at, row)| matches!(row, Placed::Kept(index) if index == at))
        .count();
    let (old_len, new_len) = (displayed.len(), placed.len());
    let suffix = placed[prefix..]
        .iter()
        .rev()
        .zip(1..=old_len - prefix)
        .take_while(|(row, back)| matches!(row, Placed::Kept(index) if *index == old_len - back))
        .count();
    let mut replaced = displayed
        .drain(prefix..old_len - suffix)
        .map(Some)
        .collect::<Vec<_>>();
    let rebuilt = placed
        .drain(prefix..new_len - suffix)
        .map(|row| match row {
            Placed::Kept(index) => replaced[index - prefix]
                .take()
                .expect("a displayed row is kept at most once"),
            Placed::New(item) => *item,
        })
        .collect::<Vec<_>>();
    displayed.splice(prefix..prefix, rebuilt);
}

impl<'a> DisplayRow<'a> {
    pub(super) fn event(item: &'a TimelineItem) -> Self {
        let (content_event_id, row_id) = match &item.id {
            TimelineItemId::Event { event_id } => (Some(event_id.clone()), event_id.clone()),
            TimelineItemId::Transaction { transaction_id } => {
                (None, format!("txn:{transaction_id}"))
            }
            TimelineItemId::Synthetic { synthetic_id } => (None, format!("syn:{synthetic_id}")),
        };
        Self {
            item,
            metadata: TimelineDisplayMetadata {
                row_id,
                kind: TimelineDisplayKind::Event,
                content_event_id: content_event_id.clone(),
                activity_event_id: content_event_id,
                display_timestamp_ms: item.timestamp_ms,
                group_count: 1,
                group_position: 0,
                group_id: None,
            },
            send_state: item.send_state.clone(),
            own_avatar: None,
            thread_summary: None,
            document_version: None,
        }
    }

    /// Overlay the thread aggregate on its actual canonical root.
    pub(super) fn thread_root(root: &ThreadRootDisplayData, item: &'a TimelineItem) -> Self {
        let aggregate = &root.aggregate;
        let root_event_id = &root.root_event_id;
        Self {
            thread_summary: Some(ThreadSummaryDto {
                reply_count: aggregate.reply_count,
                // #1259: the chip dot comes from the root's stored SDK thread-cache unread, so
                // the initial window carries it too.
                unread_count: root.unread,
                latest_event_id: aggregate.latest_event_id.clone(),
                latest_sender: aggregate.latest_sender.clone(),
                latest_sender_label: aggregate.latest_sender_label.clone(),
                latest_body_preview: aggregate.latest_body_preview.clone(),
                latest_preview_formulas: aggregate.latest_preview_formulas.clone(),
                latest_timestamp_ms: aggregate.latest_timestamp_ms,
            }),
            metadata: TimelineDisplayMetadata {
                row_id: root_event_id.clone(),
                kind: TimelineDisplayKind::ThreadRoot,
                content_event_id: Some(root_event_id.clone()),
                activity_event_id: Some(root_event_id.clone()),
                display_timestamp_ms: item.timestamp_ms,
                group_count: 1,
                group_position: 0,
                group_id: None,
            },
            ..Self::event(item)
        }
    }

    /// The one place a row's payload is copied.
    pub(super) fn into_item(self) -> TimelineItem {
        let mut item = self.item.clone();
        item.display_metadata = Some(self.metadata);
        item.send_state = self.send_state;
        item.sender_avatar = item.sender_avatar.or(self.own_avatar);
        item.thread_summary = self.thread_summary.or(item.thread_summary);
        if let Some(media) = item.media.as_mut() {
            media.document_version = self.document_version;
        }
        item
    }

    /// Whether `shown` is what [`Self::into_item`] would build. The patterns
    /// are exhaustive so that a new field cannot be left out here.
    fn is_shown_by(&self, shown: &TimelineItem) -> bool {
        let TimelineItem {
            id,
            sender,
            sender_label,
            sender_avatar,
            body,
            notice_i18n,
            notice_category,
            message_kind,
            spoiler_spans,
            timestamp_ms,
            in_reply_to_event_id,
            formatted,
            reply_quote,
            thread_root,
            thread_summary,
            media,
            poll,
            link_previews,
            remote_gifs,
            link_ranges,
            mentioned_user_ids,
            mentions_room,
            reactions,
            can_react,
            is_redacted,
            is_hidden,
            can_redact,
            is_edited,
            can_edit,
            unable_to_decrypt,
            request_state,
            actions,
            send_state,
            display_metadata,
        } = shown;
        let item = self.item;
        display_metadata.as_ref() == Some(&self.metadata)
            && *send_state == self.send_state
            && sender_avatar.as_ref() == item.sender_avatar.as_ref().or(self.own_avatar.as_ref())
            && thread_summary.as_ref()
                == self
                    .thread_summary
                    .as_ref()
                    .or(item.thread_summary.as_ref())
            && self.media_is_shown_by(media.as_ref())
            && *id == item.id
            && *sender == item.sender
            && *sender_label == item.sender_label
            && *body == item.body
            && *notice_i18n == item.notice_i18n
            && *notice_category == item.notice_category
            && *message_kind == item.message_kind
            && *spoiler_spans == item.spoiler_spans
            && *timestamp_ms == item.timestamp_ms
            && *in_reply_to_event_id == item.in_reply_to_event_id
            && *formatted == item.formatted
            && *reply_quote == item.reply_quote
            && *thread_root == item.thread_root
            && *poll == item.poll
            && *link_previews == item.link_previews
            && *remote_gifs == item.remote_gifs
            && *link_ranges == item.link_ranges
            && *mentioned_user_ids == item.mentioned_user_ids
            && *mentions_room == item.mentions_room
            && *reactions == item.reactions
            && *can_react == item.can_react
            && *is_redacted == item.is_redacted
            && *is_hidden == item.is_hidden
            && *can_redact == item.can_redact
            && *is_edited == item.is_edited
            && *can_edit == item.can_edit
            && *unable_to_decrypt == item.unable_to_decrypt
            && *request_state == item.request_state
            && *actions == item.actions
    }

    fn media_is_shown_by(&self, shown: Option<&TimelineMedia>) -> bool {
        let (Some(shown), Some(media)) = (shown, self.item.media.as_ref()) else {
            return shown.is_none() && self.item.media.is_none();
        };
        let TimelineMedia {
            source_revision,
            kind,
            filename,
            source,
            mimetype,
            size,
            width,
            height,
            thumbnail,
            document_version,
        } = shown;
        *document_version == self.document_version
            && *source_revision == media.source_revision
            && *kind == media.kind
            && *filename == media.filename
            && *source == media.source
            && *mimetype == media.mimetype
            && *size == media.size
            && *width == media.width
            && *height == media.height
            && *thumbnail == media.thumbnail
    }
}

/// Every publish boundary renders through here.
fn project_display_rows<'a>(
    state: &'a DisplayProjectionState,
    context: &DisplayProjectionContext,
) -> Vec<DisplayRow<'a>> {
    let mut rows = assemble_display_rows(state, context);
    for row in &mut rows {
        // #1846: a row's send state comes from the room's current authority
        // instead of a copied value. The authority is rebuilt per projection
        // and never stored in a row.
        row.send_state = context.send_states.derive_for_item(row.item);
        row.own_avatar = own_avatar_fallback(row.item, context);
    }
    // #2041: display-only grouping, after every row has its metadata.
    if context.room_window {
        group_consecutive_notices(&mut rows);
    }
    // #2097: annotate `.md` attachments that share an exact filename within one thread.
    annotate_markdown_document_versions(&mut rows);
    rows
}

fn assemble_display_rows<'a>(
    state: &'a DisplayProjectionState,
    context: &DisplayProjectionContext,
) -> Vec<DisplayRow<'a>> {
    let roots: HashMap<_, _> = context
        .thread_roots
        .iter()
        .map(|root| (root.root_event_id.as_str(), root))
        .collect();
    let mut rendered_ids = HashSet::new();
    state
        .slots
        .iter()
        .map(|slot| &*slot.item)
        .chain(&state.pending_items)
        .filter(|item| {
            !matches!(&item.id, TimelineItemId::Transaction { transaction_id }
            if state.suppressed_transaction_ids.contains(transaction_id))
        })
        .filter(|item| rendered_ids.insert(timeline_item_render_id(item)))
        .map(|item| {
            if context.project_thread_roots
                && let Some(root) = timeline_item_event_id(item).and_then(|id| roots.get(id))
            {
                return DisplayRow::thread_root(root, item);
            }
            DisplayRow::event(item)
        })
        .collect()
}

/// #2097: compute Rust-owned version chains for Markdown file attachments
/// sharing an exact (case-sensitive, unstripped) filename in the same thread
/// (root message included).
fn annotate_markdown_document_versions(rows: &mut [DisplayRow<'_>]) {
    let mut chains: HashMap<(String, String), Vec<(usize, String)>> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let item = row.item;
        if item.is_redacted || item.is_hidden {
            continue;
        }
        let TimelineItemId::Event { event_id } = &item.id else {
            continue;
        };
        let Some(media) = item.media.as_ref() else {
            continue;
        };
        if !is_markdown_document_media(media) {
            continue;
        }
        let thread_id = item
            .thread_root
            .as_deref()
            .unwrap_or(event_id.as_str())
            .to_owned();
        chains
            .entry((thread_id, media.filename.clone()))
            .or_default()
            .push((index, event_id.clone()));
    }

    for entries in chains.into_values() {
        if entries.len() < 2 {
            continue;
        }
        for (position, (item_index, _)) in entries.iter().enumerate() {
            let version = u32::try_from(position + 1).unwrap_or(u32::MAX);
            let previous_event_id = position.checked_sub(1).map(|prev| entries[prev].1.clone());
            rows[*item_index].document_version = Some(MarkdownDocumentVersion {
                version,
                previous_event_id,
            });
        }
    }
}

/// #2059: give a self-authored row the account avatar when the SDK had none.
///
/// The SDK's sender profile for the session user can be unavailable, pending or
/// without an avatar while the account avatar is known. Only the session user's
/// own rows take this fallback, and only when nothing else filled the slot, so a
/// room-specific avatar stays authoritative and another sender never receives it.
fn own_avatar_fallback(
    item: &TimelineItem,
    context: &DisplayProjectionContext,
) -> Option<AvatarImage> {
    let (own_user_id, own_avatar_mxc_uri) = context.own_avatar.as_ref()?;
    if item.sender.as_deref() != Some(own_user_id) || item.sender_avatar.is_some() {
        return None;
    }
    Some(AvatarImage {
        mxc_uri: own_avatar_mxc_uri.to_owned(),
        thumbnail: AvatarThumbnailState::NotRequested,
    })
}

/// #2041: how far apart two notices may be and still count as one burst.
///
/// The single source of the grouping threshold: the tests read it from here
/// instead of repeating the number.
pub(in crate::timeline) const NOTICE_GROUP_MAX_GAP_MS: u64 = 5 * 60 * 1_000;

/// #2041: collapse a run of same-kind notices into one display row plus a count.
///
/// Only the row metadata changes: every notice keeps its own row here, in the
/// canonical timeline and in the DTO stream, so search, read state, pins and
/// reactions still address the individual event. The renderer draws the head
/// row alone until the group is expanded, and Core is the one that decides
/// which rows form a group (row visibility and order are Core-owned).
fn group_consecutive_notices(rows: &mut [DisplayRow<'_>]) {
    let mut run: Vec<usize> = Vec::new();
    for index in 0..rows.len() {
        let continues = run
            .last()
            .is_some_and(|previous| notice_continues_group(rows[*previous].item, rows[index].item));
        if continues {
            run.push(index);
            continue;
        }
        apply_notice_group(rows, &run);
        run.clear();
        if notice_can_join_group(rows[index].item) {
            run.push(index);
        }
    }
    apply_notice_group(rows, &run);
}

/// Whether `item` is a notice the grouping rule may hide behind a count.
///
/// #2041: a notice whose row carries per-event work stays a row of its own —
/// an undecryptable message keeps its key-request control, a call or a poll
/// keeps its own wording, and a malformed or unsupported event keeps its
/// explanation. Everything else is a state notice, where a burst is noise.
fn notice_can_join_group(item: &TimelineItem) -> bool {
    if item.is_hidden || item.sender.is_none() || item.timestamp_ms.is_none() {
        return false;
    }
    if item.message_kind != TimelineMessageKind::Notice {
        return false;
    }
    if !matches!(item.id, TimelineItemId::Event { .. }) {
        return false;
    }
    let Some(notice) = item.notice_i18n.as_ref() else {
        return false;
    };
    // Membership lines stay one row per event (#2041/#2749), as they did
    // before they gained a localized kind.
    if notice.key.is_membership() {
        return false;
    }
    !matches!(
        notice.key,
        TimelineNoticeI18nKey::UnableToDecrypt
            | TimelineNoticeI18nKey::Call
            | TimelineNoticeI18nKey::Poll
            | TimelineNoticeI18nKey::LiveLocation
            | TimelineNoticeI18nKey::MalformedEvent
            | TimelineNoticeI18nKey::UnsupportedMessage
    )
}

/// Whether `item` repeats `previous`'s sentence close enough in time.
///
/// The grouping key is the structured notice (kind plus its parameters), never
/// the rendered body, so two different renames never collapse into one line.
/// A date divider, the read marker or any other row breaks the run before this
/// check runs, which is what keeps a group inside one day and on one side of the
/// unread divider. A repair gap is not visible here: the desktop inserts its
/// placeholder after this projection, so a group can span one.
fn notice_continues_group(previous: &TimelineItem, item: &TimelineItem) -> bool {
    if !notice_can_join_group(item) {
        return false;
    }
    if previous.sender != item.sender || previous.notice_i18n != item.notice_i18n {
        return false;
    }
    let (Some(previous_at), Some(at)) = (previous.timestamp_ms, item.timestamp_ms) else {
        return false;
    };
    at >= previous_at && at - previous_at <= NOTICE_GROUP_MAX_GAP_MS
}

fn apply_notice_group(rows: &mut [DisplayRow<'_>], run: &[usize]) {
    if run.len() < 2 {
        return;
    }
    let Some(head_event_id) = timeline_item_event_id(rows[run[0]].item) else {
        return;
    };
    let group_id = format!("notice-group:{head_event_id}");
    let count = run.len() as u32;
    for (position, index) in run.iter().copied().enumerate() {
        let metadata = &mut rows[index].metadata;
        metadata.group_count = count;
        metadata.group_position = position as u32;
        metadata.group_id = Some(group_id.clone());
    }
}
