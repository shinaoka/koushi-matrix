//! Demand-driven Activity/thread preview projections (#2795).
//!
//! A preview is derived from one timeline item's content and mentions. Each
//! lookup checks a deterministic digest of the preview inputs; when the event
//! identity and digest are unchanged the cached projection is reused without
//! rebuilding text or parsing formatted mentions. Activity rows, thread-root
//! activity and thread summaries share that result. Entries are bounded per
//! timeline actor; the latest revision of an event replaces the previous one,
//! so stale revisions never accumulate.
//!
//! Preview construction (including formatted-mention parsing) is the expensive
//! part. [`PreviewProjectionCache::activity_preview`] records lookups, digested
//! bytes, computes and mention parses under `cfg(test)` so acceptance tests can
//! assert work scales with the changed rows, not the retained window.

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

#[cfg(test)]
thread_local! {
    static DIGEST_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Deterministic 64-bit FNV-1a digest of every input a preview reads.
fn activity_preview_revision(item: &TimelineItem) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    fn write(hash: &mut u64, bytes: &[u8]) {
        #[cfg(test)]
        DIGEST_BYTES.set(DIGEST_BYTES.get() + bytes.len());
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
    write(&mut hash, &(item.spoiler_spans.len() as u64).to_le_bytes());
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

/// What the lookups cost since the last [`PreviewProjectionCache::take_work`].
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PreviewWork {
    pub(crate) lookups: usize,
    pub(crate) digest_bytes: usize,
    pub(crate) computes: usize,
    pub(crate) mention_parses: usize,
}

#[derive(Default)]
pub(crate) struct PreviewProjectionCache {
    entries: HashMap<String, CacheEntry>,
    order: VecDeque<String>,
    #[cfg(test)]
    work: PreviewWork,
}

impl PreviewProjectionCache {
    pub(crate) fn activity_preview(&mut self, item: &TimelineItem) -> ActivityPreviewProjection {
        #[cfg(test)]
        {
            self.work.lookups += 1;
        }
        let TimelineItemId::Event { event_id } = &item.id else {
            return projection_for(item);
        };
        #[cfg(test)]
        DIGEST_BYTES.set(0);
        let revision = activity_preview_revision(item);
        #[cfg(test)]
        {
            self.work.digest_bytes += DIGEST_BYTES.get();
        }
        if let Some(entry) = self.entries.get(event_id)
            && entry.revision == revision
        {
            return entry.projection.clone();
        }
        let projection = projection_for(item);
        #[cfg(test)]
        {
            self.work.computes += 1;
            if item.formatted.is_some()
                && !item.mentioned_user_ids.is_empty()
                && item.spoiler_spans.is_empty()
            {
                self.work.mention_parses += 1;
            }
        }
        if let Some(entry) = self.entries.get_mut(event_id) {
            entry.revision = revision;
            entry.projection = projection.clone();
        } else {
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

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn take_work(&mut self) -> PreviewWork {
        std::mem::take(&mut self.work)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::activity_index::CanonicalActivityIndex;
    use crate::timeline::item_projection::is_attention_eligible_event;
    use crate::timeline::test_support::timeline_item;
    use koushi_protocol::event::TimelineFormattedBody;
    use koushi_protocol::ids::{AccountKey, TimelineKey};

    fn room_key() -> TimelineKey {
        TimelineKey::room(
            AccountKey("@me:example.test".to_owned()),
            "!room:example.test".to_owned(),
        )
    }

    fn mention_item(event_id: &str, body: &str) -> TimelineItem {
        let mut item = timeline_item(event_id, Some(body), "@alice:example.test", false);
        item.formatted = Some(TimelineFormattedBody {
            html: format!(
                "<a href=\"https://matrix.to/#/@bob:example.test\">Bob Example</a>: {body}"
            ),
            plain_text: format!("Bob Example: {body}"),
            code_blocks: Vec::new(),
        });
        item.mentioned_user_ids = vec!["@bob:example.test".to_owned()];
        item
    }

    fn window(size: usize) -> Vec<TimelineItem> {
        (0..size)
            .map(|index| {
                if index % 3 == 0 {
                    mention_item(&format!("$event-{index}:example.test"), "hello")
                } else {
                    timeline_item(
                        &format!("$event-{index}:example.test"),
                        Some("plain formatted body"),
                        "@alice:example.test",
                        false,
                    )
                }
            })
            .collect()
    }

    #[test]
    fn unrelated_update_reuses_every_unchanged_preview() {
        let key = room_key();
        for size in [4usize, 100] {
            let mut items = window(size);
            let mut cache = PreviewProjectionCache::default();
            let mut index = CanonicalActivityIndex::from_items(&key, &items, &mut cache)
                .expect("a room feeds Activity");
            let initial = cache.take_work();
            assert_eq!((initial.lookups, initial.computes), (size, size));
            assert_eq!(
                initial.mention_parses,
                (0..size).filter(|i| i % 3 == 0).count()
            );

            // One changed plain event. No other event, formatted mention rows
            // included, is looked up or digested.
            let changed_index = size / 2;
            let before = items[changed_index].clone();
            items[changed_index].body = Some("edited body".to_owned());
            let changed = items[changed_index].clone();
            let ranks = HashMap::new();
            let delta = index.apply_batch([&before], [&changed], &items, &ranks, &mut cache);
            let steady = cache.take_work();
            DIGEST_BYTES.set(0);
            activity_preview_revision(&changed);
            assert_eq!(
                steady,
                PreviewWork {
                    lookups: 1,
                    digest_bytes: DIGEST_BYTES.get(),
                    computes: 1,
                    mention_parses: 0,
                }
            );
            assert_eq!(delta.rows.len(), 1);
            assert_eq!(delta.rows[0].preview.as_deref(), Some("edited body"));
        }
    }

    #[test]
    fn eligibility_does_not_parse_mentions_for_a_nonempty_body() {
        let item = mention_item("$mention:example.test", "hello");
        assert!(is_attention_eligible_event(&item));
        let mut cache = PreviewProjectionCache::default();
        // The full preview path still computes the marked text once.
        let projection = cache.activity_preview(&item);
        assert_eq!(projection.preview.as_deref(), Some("@Bob Example: hello"));
        let work = cache.take_work();
        assert_eq!((work.computes, work.mention_parses), (1, 1));
        let _ = cache.activity_preview(&item);
        let work = cache.take_work();
        assert_eq!((work.computes, work.mention_parses), (0, 0));
    }

    #[test]
    fn preview_cache_is_bounded_and_revisioned() {
        let mut cache = PreviewProjectionCache::default();
        for index in 0..(PREVIEW_PROJECTION_MAX_ENTRIES + 20) {
            let item = timeline_item(
                &format!("$bounded-{index}:example.test"),
                Some("body"),
                "@alice:example.test",
                false,
            );
            cache.activity_preview(&item);
        }
        assert_eq!(cache.len(), PREVIEW_PROJECTION_MAX_ENTRIES);

        let mut item = mention_item("$revision:example.test", "hello");
        cache.activity_preview(&item);
        cache.take_work();
        item.mentioned_user_ids = vec!["@carol:example.test".to_owned()];
        let changed = cache.activity_preview(&item);
        let work = cache.take_work();
        assert_eq!((work.computes, work.mention_parses), (1, 1));
        assert_eq!(changed.preview.as_deref(), Some("Bob Example: hello"));
    }
}
