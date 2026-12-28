//! Demand-driven Activity/thread preview projections (#2795).
//!
//! A preview is derived from one timeline item's content and mentions. The
//! item is immutable between batches, so the exact projection is computed once
//! per event identity and content revision and reused by every consumer
//! (Activity rows, thread-root activity, thread summaries). Entries are bounded
//! per timeline actor; the latest revision of an event replaces the previous
//! one, so stale revisions never accumulate.
//!
//! Preview construction (including formatted-mention parsing) is the expensive
//! part. [`PreviewProjectionCache::activity_preview`] records compute and visit
//! counts under `cfg(test)` so acceptance tests can assert work scales with the
//! changed rows, not the retained window.

use std::collections::{HashMap, VecDeque};

use koushi_protocol::event::{TimelineItem, TimelineItemId};
use koushi_state::PreviewFormula;

use super::item_projection::activity_preview_text;
use super::preview_formulas::preview_formulas;

/// Retained preview projections per timeline actor. Bounded independently of
/// the navigation window; eviction is FIFO by first insertion.
pub(crate) const PREVIEW_PROJECTION_MAX_ENTRIES: usize = 2048;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ActivityPreviewProjection {
    pub preview: Option<String>,
    pub formulas: Vec<PreviewFormula>,
}

impl ActivityPreviewProjection {
    pub(crate) fn eligible(&self) -> bool {
        self.preview.is_some()
    }
}

/// Deterministic 64-bit FNV-1a digest of every input a preview reads.
pub(crate) fn activity_preview_revision(item: &TimelineItem) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    fn write(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= u64::from(*byte);
            *hash = hash.wrapping_mul(PRIME);
        }
    }
    fn write_str(hash: &mut u64, value: Option<&str>) {
        match value {
            Some(value) => {
                write(hash, &[1]);
                write(hash, &(value.len() as u64).to_le_bytes());
                write(hash, value.as_bytes());
            }
            None => write(hash, &[0]),
        }
    }
    let mut hash = OFFSET;
    if let TimelineItemId::Event { event_id } = &item.id {
        write_str(&mut hash, Some(event_id));
    } else {
        write_str(&mut hash, None);
    }
    write_str(&mut hash, item.body.as_deref());
    write_str(
        &mut hash,
        item.formatted.as_ref().map(|body| body.plain_text.as_str()),
    );
    write_str(
        &mut hash,
        item.formatted.as_ref().map(|body| body.html.as_str()),
    );
    write(
        &mut hash,
        &(item.spoiler_spans.len() as u64).to_le_bytes(),
    );
    for span in &item.spoiler_spans {
        write(&mut hash, &(span.start_utf16 as u64).to_le_bytes());
        write(&mut hash, &(span.end_utf16 as u64).to_le_bytes());
    }
    write(
        &mut hash,
        &(item.mentioned_user_ids.len() as u64).to_le_bytes(),
    );
    for user_id in &item.mentioned_user_ids {
        write_str(&mut hash, Some(user_id));
    }
    write_str(
        &mut hash,
        item.media.as_ref().map(|media| media.filename.as_str()),
    );
    hash
}

fn projection_for(item: &TimelineItem) -> ActivityPreviewProjection {
    let preview = activity_preview_text(item);
    let formulas = preview
        .as_deref()
        .map(|preview| {
            preview_formulas(
                preview,
                item.formatted.as_ref().map(|body| body.html.as_str()),
            )
        })
        .unwrap_or_default();
    ActivityPreviewProjection { preview, formulas }
}

struct CacheEntry {
    revision: u64,
    projection: ActivityPreviewProjection,
}

#[derive(Default)]
pub(crate) struct PreviewProjectionCache {
    entries: HashMap<String, CacheEntry>,
    order: VecDeque<String>,
    #[cfg(test)]
    computes: usize,
    #[cfg(test)]
    hits: usize,
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    mention_parses: usize,
}

impl PreviewProjectionCache {
    pub(crate) fn activity_preview(&mut self, item: &TimelineItem) -> ActivityPreviewProjection {
        #[cfg(test)]
        {
            self.visits = self.visits.saturating_add(1);
        }
        let TimelineItemId::Event { event_id } = &item.id else {
            return projection_for(item);
        };
        let revision = activity_preview_revision(item);
        if let Some(entry) = self.entries.get(event_id) {
            if entry.revision == revision {
                #[cfg(test)]
                {
                    self.hits = self.hits.saturating_add(1);
                }
                return entry.projection.clone();
            }
        }
        let projection = projection_for(item);
        #[cfg(test)]
        {
            self.computes = self.computes.saturating_add(1);
            if item
                .formatted
                .as_ref()
                .is_some_and(|body| !item.mentioned_user_ids.is_empty() && body.plain_text.trim().is_empty())
            {
                self.mention_parses = self.mention_parses.saturating_add(1);
            }
        }
        if let Some(entry) = self.entries.get_mut(event_id) {
            entry.revision = revision;
            entry.projection = projection.clone();
        } else {
            self.order.retain(|known| known != event_id);
            self.order.push_back(event_id.clone());
            self.entries.insert(
                event_id.clone(),
                CacheEntry {
                    revision,
                    projection: projection.clone(),
                },
            );
            while self.entries.len() > PREVIEW_PROJECTION_MAX_ENTRIES {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
        }
        projection
    }

    pub(crate) fn retain_only_events<'a>(&mut self, event_ids: impl IntoIterator<Item = &'a str>) {
        let keep = event_ids.into_iter().collect::<std::collections::HashSet<_>>();
        self.entries.retain(|event_id, _| keep.contains(event_id.as_str()));
        self.order.retain(|event_id| keep.contains(event_id.as_str()));
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn take_stats(&mut self) -> (usize, usize, usize, usize) {
        let stats = (self.visits, self.hits, self.computes, self.mention_parses);
        self.visits = 0;
        self.hits = 0;
        self.computes = 0;
        self.mention_parses = 0;
        stats
    }
}
