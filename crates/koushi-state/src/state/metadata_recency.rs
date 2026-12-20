//! #2605: least-recently-used order of media metadata keys, so a bounded
//! metadata map evicts the entry nobody touched for the longest time instead
//! of the alphabetically first key (which could be a just-`Ready`, visible
//! thumbnail).

use std::collections::BTreeMap;
use std::fmt;

/// Recency bookkeeping for one keyed metadata map. It is not product state:
/// two orders always compare equal and it is never serialized, so touching a
/// key never reports a state change by itself.
#[derive(Clone, Default)]
pub struct MetadataRecency {
    next: u64,
    by_key: BTreeMap<String, u64>,
    by_tick: BTreeMap<u64, String>,
}

impl MetadataRecency {
    /// Mark `key` as the most recently used.
    pub fn touch(&mut self, key: &str) {
        if let Some(tick) = self.by_key.remove(key) {
            self.by_tick.remove(&tick);
        }
        self.next = self.next.wrapping_add(1);
        self.by_key.insert(key.to_owned(), self.next);
        self.by_tick.insert(self.next, key.to_owned());
    }

    pub fn forget(&mut self, key: &str) {
        if let Some(tick) = self.by_key.remove(key) {
            self.by_tick.remove(&tick);
        }
    }

    pub fn clear(&mut self) {
        self.by_key.clear();
        self.by_tick.clear();
    }

    /// The recency rank of `key`: untracked keys (restored from a snapshot)
    /// rank oldest.
    fn rank(&self, key: &str) -> u64 {
        self.by_key.get(key).copied().unwrap_or(0)
    }

    /// The least recently used key of `keys` satisfying `eligible`.
    pub fn least_recent<'a, V>(
        &self,
        entries: impl IntoIterator<Item = (&'a String, &'a V)>,
        eligible: impl Fn(&V) -> bool,
    ) -> Option<String>
    where
        V: 'a,
    {
        entries
            .into_iter()
            .filter(|(_, value)| eligible(value))
            .min_by_key(|(key, _)| self.rank(key))
            .map(|(key, _)| key.clone())
    }

    /// Drop the bookkeeping of keys no longer in the map.
    pub fn retain<V>(&mut self, map: &BTreeMap<String, V>) {
        let stale: Vec<String> = self
            .by_key
            .keys()
            .filter(|key| !map.contains_key(*key))
            .cloned()
            .collect();
        for key in stale {
            self.forget(&key);
        }
    }
}

impl PartialEq for MetadataRecency {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for MetadataRecency {}

impl fmt::Debug for MetadataRecency {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MetadataRecency")
            .field("tracked", &self.by_key.len())
            .finish()
    }
}

/// Bound a keyed metadata map (#2605): at most `max` idle entries and, kept
/// separately, at most `max` live (in-flight) entries, each evicting its least
/// recently used entry first.
pub fn bound_metadata<V>(
    map: &mut BTreeMap<String, V>,
    recency: &mut MetadataRecency,
    max: usize,
    is_live: impl Fn(&V) -> bool,
) {
    for live in [false, true] {
        let matches = |value: &V| is_live(value) == live;
        let mut count = map.values().filter(|value| matches(value)).count();
        while count > max {
            let Some(victim) = recency.least_recent(map.iter(), matches) else {
                break;
            };
            map.remove(&victim);
            recency.forget(&victim);
            count -= 1;
        }
    }
    recency.retain(map);
}
