//! Copy-on-write collection slices for large `AppState` collections.
//!
//! Each value keeps an immutable shared base plus a shared overlay of edits.
//! Cloning a state for a versioned snapshot shares both maps, so publication is
//! O(1) per collection. A mutation copies only the small overlay (bounded by a
//! compaction threshold), so comparing a live state with its published
//! snapshot can skip unchanged collections when the overlays are still shared
//! and inspect only the edited keys otherwise.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::{Index, IndexMut};
use std::sync::Arc;

#[cfg(any(test, feature = "test-hooks"))]
#[allow(dead_code)]
pub mod counters {
    use std::cell::Cell;

    thread_local! {
        static DEEP_CLONES: Cell<u64> = const { Cell::new(0) };
        static DELTA_ENTRIES_VISITED: Cell<u64> = const { Cell::new(0) };
        static DRAFT_CLONES: Cell<u64> = const { Cell::new(0) };
        static DRAFT_ENTRIES_VISITED: Cell<u64> = const { Cell::new(0) };
        static THREAD_BADGE_VISITS: Cell<u64> = const { Cell::new(0) };
        static THREAD_BADGE_ROOM_VISITS: Cell<u64> = const { Cell::new(0) };
    }

    pub fn reset() {
        DEEP_CLONES.with(|value| value.set(0));
        DELTA_ENTRIES_VISITED.with(|value| value.set(0));
        DRAFT_CLONES.with(|value| value.set(0));
        DRAFT_ENTRIES_VISITED.with(|value| value.set(0));
        THREAD_BADGE_VISITS.with(|value| value.set(0));
        THREAD_BADGE_ROOM_VISITS.with(|value| value.set(0));
    }

    pub fn record_deep_clone() {
        DEEP_CLONES.with(|value| value.set(value.get() + 1));
    }

    pub fn record_delta_visit() {
        DELTA_ENTRIES_VISITED.with(|value| value.set(value.get() + 1));
    }

    pub fn record_draft_clone() {
        DRAFT_CLONES.with(|value| value.set(value.get() + 1));
    }

    pub fn record_draft_entry_visit() {
        DRAFT_ENTRIES_VISITED.with(|value| value.set(value.get() + 1));
    }

    pub fn record_thread_badge_visit() {
        THREAD_BADGE_VISITS.with(|value| value.set(value.get() + 1));
    }

    pub fn record_thread_badge_room_visit() {
        THREAD_BADGE_ROOM_VISITS.with(|value| value.set(value.get() + 1));
    }

    pub fn deep_clones() -> u64 {
        DEEP_CLONES.with(Cell::get)
    }

    pub fn delta_entries_visited() -> u64 {
        DELTA_ENTRIES_VISITED.with(Cell::get)
    }

    pub fn draft_clones() -> u64 {
        DRAFT_CLONES.with(Cell::get)
    }

    pub fn draft_entries_visited() -> u64 {
        DRAFT_ENTRIES_VISITED.with(Cell::get)
    }

    pub fn thread_badge_visits() -> u64 {
        THREAD_BADGE_VISITS.with(Cell::get)
    }

    pub fn thread_badge_room_visits() -> u64 {
        THREAD_BADGE_ROOM_VISITS.with(Cell::get)
    }
}

#[cfg(any(test, feature = "test-hooks"))]
use counters::record_deep_clone;

const COMPACT_EDITS: usize = 64;

/// A `Vec`-like ordered slice that shares its unchanged base across clones.
pub struct SharedVec<T> {
    base: Arc<Vec<T>>,
    edits: Arc<BTreeMap<usize, T>>,
}

impl<T> Default for SharedVec<T> {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl<T> SharedVec<T> {
    pub fn new(values: Vec<T>) -> Self {
        Self {
            base: Arc::new(values),
            edits: Arc::new(BTreeMap::new()),
        }
    }

    pub fn set(&mut self, values: Vec<T>) {
        self.base = Arc::new(values);
        self.edits = Arc::new(BTreeMap::new());
    }

    pub fn len(&self) -> usize {
        self.base.len()
    }

    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        if let Some(value) = self.edits.get(&index) {
            return Some(value);
        }
        self.base.get(index)
    }

    pub fn first(&self) -> Option<&T> {
        self.get(0)
    }

    pub fn last(&self) -> Option<&T> {
        self.len().checked_sub(1).and_then(|index| self.get(index))
    }

    pub fn iter(&self) -> SharedVecIter<'_, T> {
        SharedVecIter {
            vec: self,
            index: 0,
        }
    }

    /// True when both values share the same base.
    fn shares_base(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
    }

    /// Indices whose effective value differs, or `None` when the bases differ
    /// and a full comparison is required.
    pub fn changed_indices(&self, previous: &Self) -> Option<BTreeSet<usize>>
    where
        T: PartialEq,
    {
        if !self.shares_base(previous) {
            return None;
        }
        if Arc::ptr_eq(&self.edits, &previous.edits) {
            return Some(BTreeSet::new());
        }
        let mut keys = BTreeSet::new();
        keys.extend(self.edits.keys().copied());
        keys.extend(previous.edits.keys().copied());
        let mut changed = BTreeSet::new();
        for index in keys {
            #[cfg(any(test, feature = "test-hooks"))]
            counters::record_delta_visit();
            if self.get(index) != previous.get(index) {
                changed.insert(index);
            }
        }
        Some(changed)
    }
}

impl<T: Clone> SharedVec<T> {
    fn edit_value(&self, index: usize) -> Option<T> {
        if let Some(value) = self.edits.get(&index) {
            #[cfg(any(test, feature = "test-hooks"))]
            record_deep_clone();
            return Some(value.clone());
        }
        let value = self.base.get(index)?;
        #[cfg(any(test, feature = "test-hooks"))]
        record_deep_clone();
        Some(value.clone())
    }

    fn edits_mut(&mut self) -> &mut BTreeMap<usize, T> {
        #[cfg(any(test, feature = "test-hooks"))]
        if Arc::strong_count(&self.edits) > 1 {
            for _ in self.edits.iter() {
                record_deep_clone();
            }
        }
        Arc::make_mut(&mut self.edits)
    }

    pub fn compact(&mut self) {
        let mut values = Vec::with_capacity(self.base.len());
        for index in 0..self.base.len() {
            values.push(self.edit_value(index).expect("index within base"));
        }
        self.base = Arc::new(values);
        self.edits = Arc::new(BTreeMap::new());
    }

    fn prepare_edit(&mut self, index: usize) -> Option<&mut T> {
        self.base.get(index)?;
        if self.edits.len() >= COMPACT_EDITS {
            self.compact();
        }
        if !self.edits.contains_key(&index) {
            let value = self.edit_value(index)?;
            self.edits_mut().insert(index, value);
        }
        self.edits_mut().get_mut(&index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        self.prepare_edit(index)
    }

    /// Mutable iterator over every entry. This materializes all entries into
    /// the edit overlay; it is meant for bulk passes and tests, not a
    /// single-entry update.
    pub fn iter_mut(&mut self) -> std::collections::btree_map::ValuesMut<'_, usize, T> {
        if self.edits.len() >= COMPACT_EDITS {
            self.compact();
        }
        if self.edits.len() < self.base.len() {
            let base = Arc::clone(&self.base);
            let mut missing = Vec::new();
            for (index, value) in base.iter().enumerate() {
                if !self.edits.contains_key(&index) {
                    #[cfg(any(test, feature = "test-hooks"))]
                    record_deep_clone();
                    missing.push((index, value.clone()));
                }
            }
            let edits = self.edits_mut();
            for (index, value) in missing {
                edits.insert(index, value);
            }
        }
        self.edits_mut().values_mut()
    }

    pub fn to_vec(&self) -> Vec<T> {
        let mut values = Vec::with_capacity(self.len());
        for value in self.iter() {
            #[cfg(any(test, feature = "test-hooks"))]
            record_deep_clone();
            values.push(value.clone());
        }
        values
    }

    pub fn push(&mut self, value: T) {
        let mut values = self.to_vec();
        values.push(value);
        self.set(values);
    }

    pub fn clear(&mut self) {
        self.set(Vec::new());
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut values = self.to_vec();
        values.retain(|value| keep(value));
        self.set(values);
    }

    pub fn remove(&mut self, index: usize) -> T {
        let mut values = self.to_vec();
        let removed = values.remove(index);
        self.set(values);
        removed
    }

    pub fn insert(&mut self, index: usize, value: T) {
        let mut values = self.to_vec();
        values.insert(index, value);
        self.set(values);
    }

    pub fn pop(&mut self) -> Option<T> {
        let mut values = self.to_vec();
        let value = values.pop();
        self.set(values);
        value
    }

    pub fn extend(&mut self, iter: impl IntoIterator<Item = T>) {
        let mut values = self.to_vec();
        values.extend(iter);
        self.set(values);
    }
}

impl<T: Clone> Clone for SharedVec<T> {
    fn clone(&self) -> Self {
        Self {
            base: Arc::clone(&self.base),
            edits: Arc::clone(&self.edits),
        }
    }
}

impl<T: PartialEq> PartialEq for SharedVec<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.shares_base(other) {
            if Arc::ptr_eq(&self.edits, &other.edits) {
                return true;
            }
            let mut keys = BTreeSet::new();
            keys.extend(self.edits.keys().copied());
            keys.extend(other.edits.keys().copied());
            return keys
                .into_iter()
                .all(|index| self.get(index) == other.get(index));
        }
        self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b)
    }
}

impl<T: Eq> Eq for SharedVec<T> {}

impl<T: fmt::Debug> fmt::Debug for SharedVec<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl<T> From<Vec<T>> for SharedVec<T> {
    fn from(values: Vec<T>) -> Self {
        Self::new(values)
    }
}

impl<T> Index<usize> for SharedVec<T> {
    type Output = T;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("SharedVec index out of bounds")
    }
}

impl<T: Clone> IndexMut<usize> for SharedVec<T> {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        self.prepare_edit(index)
            .expect("SharedVec index out of bounds")
    }
}

pub struct SharedVecIter<'a, T> {
    vec: &'a SharedVec<T>,
    index: usize,
}

impl<'a, T> Iterator for SharedVecIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        let value = self.vec.get(self.index)?;
        self.index += 1;
        Some(value)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.vec.len().saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl<T> ExactSizeIterator for SharedVecIter<'_, T> {}

impl<'a, T> IntoIterator for &'a SharedVec<T> {
    type Item = &'a T;
    type IntoIter = SharedVecIter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut SharedVec<T> {
    type Item = &'a mut T;
    type IntoIter = std::collections::btree_map::ValuesMut<'a, usize, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<T: Clone> Extend<T> for SharedVec<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        SharedVec::extend(self, iter);
    }
}

impl<T: Clone> std::iter::FromIterator<T> for SharedVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::new(iter.into_iter().collect())
    }
}

impl<T: PartialEq> PartialEq<Vec<T>> for SharedVec<T> {
    fn eq(&self, other: &Vec<T>) -> bool {
        self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b)
    }
}

impl<T: Serialize> Serialize for SharedVec<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for SharedVec<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<T>::deserialize(deserializer).map(Self::new)
    }
}

/// A `BTreeMap`-like map that shares its unchanged base across clones and
/// records only edited keys in a bounded overlay.
pub struct SharedMap<K, V> {
    base: Arc<BTreeMap<K, V>>,
    edits: Arc<BTreeMap<K, Option<V>>>,
}

impl<K, V> Default for SharedMap<K, V> {
    fn default() -> Self {
        Self::new(BTreeMap::new())
    }
}

impl<K, V> SharedMap<K, V> {
    pub fn new(values: BTreeMap<K, V>) -> Self {
        Self {
            base: Arc::new(values),
            edits: Arc::new(BTreeMap::new()),
        }
    }

    pub fn set(&mut self, values: BTreeMap<K, V>) {
        self.base = Arc::new(values);
        self.edits = Arc::new(BTreeMap::new());
    }
}

impl<K: Ord, V> SharedMap<K, V> {
    pub fn len(&self) -> usize {
        let mut len = self.base.len();
        for (key, value) in self.edits.iter() {
            let in_base = self.base.contains_key(key);
            match (in_base, value) {
                (true, None) => len -= 1,
                (false, Some(_)) => len += 1,
                _ => {}
            }
        }
        len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Ord + ?Sized,
    {
        if let Some(value) = self.edits.get(key) {
            return value.as_ref();
        }
        self.base.get(key)
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.get(key).is_some()
    }

    pub fn iter(&self) -> SharedMapIter<'_, K, V> {
        SharedMapIter {
            base: self.base.iter(),
            edits: self.edits.iter(),
            next_base: None,
            next_edit: None,
        }
    }

    pub fn keys(&self) -> SharedMapKeys<'_, K, V> {
        SharedMapKeys { iter: self.iter() }
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// Constant-time snapshot identity. False can also mean equal values in
    /// different allocations; use this for conservative invalidation.
    pub fn shares_snapshot(&self, other: &Self) -> bool {
        self.shares_base(other) && Arc::ptr_eq(&self.edits, &other.edits)
    }

    fn shares_base(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
    }
}

impl<K: Ord + Clone, V: Clone> SharedMap<K, V> {
    fn edits_mut(&mut self) -> &mut BTreeMap<K, Option<V>> {
        #[cfg(any(test, feature = "test-hooks"))]
        if Arc::strong_count(&self.edits) > 1 {
            for value in self.edits.values() {
                if value.is_some() {
                    record_deep_clone();
                }
            }
        }
        Arc::make_mut(&mut self.edits)
    }

    /// Fold the overlay into the base. A base no snapshot holds is edited in
    /// place, so a bulk load does not copy the whole map at every threshold.
    pub fn compact(&mut self) {
        self.edits_mut();
        let edits = std::mem::take(&mut self.edits);
        #[cfg(any(test, feature = "test-hooks"))]
        if Arc::strong_count(&self.base) > 1 {
            for _ in 0..self.base.len() {
                record_deep_clone();
            }
        }
        let base = Arc::make_mut(&mut self.base);
        for (key, value) in Arc::unwrap_or_clone(edits) {
            match value {
                Some(value) => {
                    base.insert(key, value);
                }
                None => {
                    base.remove(&key);
                }
            }
        }
    }

    /// Mutable iterator over every logical entry. This materializes all
    /// entries into the overlay; it is meant for bulk passes, not a
    /// single-entry update.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        if self.edits.len() >= COMPACT_EDITS {
            self.compact();
        }
        let keys: Vec<K> = self.keys().cloned().collect();
        let mut missing = Vec::new();
        for key in keys {
            if !self.edits.contains_key(&key)
                && let Some(value) = self.get(&key).cloned()
            {
                #[cfg(any(test, feature = "test-hooks"))]
                record_deep_clone();
                missing.push((key, value));
            }
        }
        let edits = self.edits_mut();
        for (key, value) in missing {
            edits.insert(key, Some(value));
        }
        edits
            .iter_mut()
            .filter_map(|(key, value)| value.as_mut().map(|value| (key, value)))
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let previous = self.get(&key).cloned();
        #[cfg(any(test, feature = "test-hooks"))]
        if previous.is_some() {
            record_deep_clone();
        }
        if self.edits.len() >= COMPACT_EDITS && !self.edits.contains_key(&key) {
            self.compact();
        }
        self.edits_mut().insert(key, Some(value));
        previous
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let previous = self.get(key).cloned();
        #[cfg(any(test, feature = "test-hooks"))]
        if previous.is_some() {
            record_deep_clone();
        }
        previous.as_ref()?;
        if self.edits.len() >= COMPACT_EDITS && !self.edits.contains_key(key) {
            self.compact();
        }
        let base_key = self.base.get_key_value(key).map(|(key, _)| key.clone());
        let edits = self.edits_mut();
        if let Some(base_key) = base_key {
            edits.insert(base_key, None);
        } else {
            edits.remove(key);
        }
        previous
    }

    pub fn clear(&mut self) {
        if self.base.is_empty() && self.edits.is_empty() {
            return;
        }
        self.set(BTreeMap::new());
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let keys: Vec<K> = self.keys().cloned().collect();
        for key in keys {
            let remove = match self.get(&key) {
                Some(value) => !keep(&key, value),
                None => false,
            };
            if remove {
                self.remove(&key);
            }
        }
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Ord + ?Sized,
    {
        if !self.contains_key(key) {
            return None;
        }
        if self.edits.len() >= COMPACT_EDITS {
            self.compact();
        }
        if !self.edits.contains_key(key) {
            let owned = self.base.get_key_value(key)?.0.clone();
            let value = self.get(key).cloned()?;
            #[cfg(any(test, feature = "test-hooks"))]
            record_deep_clone();
            self.edits_mut().insert(owned, Some(value));
        }
        match self.edits_mut().get_mut(key) {
            Some(Some(value)) => Some(value),
            _ => None,
        }
    }

    pub fn get_or_insert_default(&mut self, key: &K) -> &mut V
    where
        V: Default,
    {
        if !self.contains_key(key) {
            self.insert(key.clone(), V::default());
        }
        self.get_mut(key).expect("inserted above")
    }

    pub fn entry(&mut self, key: K) -> SharedMapEntry<'_, K, V> {
        let exists = self.contains_key(&key);
        SharedMapEntry {
            map: self,
            key,
            exists,
        }
    }

    /// Keys whose effective value differs, or `None` when the bases differ.
    pub fn changed_keys(&self, previous: &Self) -> Option<BTreeSet<K>>
    where
        V: PartialEq,
    {
        if !self.shares_base(previous) {
            return None;
        }
        if Arc::ptr_eq(&self.edits, &previous.edits) {
            return Some(BTreeSet::new());
        }
        let mut keys = BTreeSet::new();
        keys.extend(self.edits.keys().cloned());
        keys.extend(previous.edits.keys().cloned());
        let mut changed = BTreeSet::new();
        for key in keys {
            #[cfg(any(test, feature = "test-hooks"))]
            counters::record_delta_visit();
            if self.get(&key) != previous.get(&key) {
                changed.insert(key);
            }
        }
        Some(changed)
    }
}

impl<K: Clone, V: Clone> Clone for SharedMap<K, V> {
    fn clone(&self) -> Self {
        Self {
            base: Arc::clone(&self.base),
            edits: Arc::clone(&self.edits),
        }
    }
}

impl<K: Ord, V: PartialEq> PartialEq for SharedMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        if self.shares_base(other) {
            if Arc::ptr_eq(&self.edits, &other.edits) {
                return true;
            }
            let mut keys = BTreeSet::new();
            keys.extend(self.edits.keys());
            keys.extend(other.edits.keys());
            return keys.into_iter().all(|key| self.get(key) == other.get(key));
        }
        self.len() == other.len()
            && self.iter().zip(other.iter()).all(
                |((left_key, left_value), (right_key, right_value))| {
                    left_key == right_key && left_value == right_value
                },
            )
    }
}

impl<K: Ord, V: Eq> Eq for SharedMap<K, V> {}

impl<K: Ord + fmt::Debug, V: fmt::Debug> fmt::Debug for SharedMap<K, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Ord, V> std::iter::FromIterator<(K, V)> for SharedMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self::new(iter.into_iter().collect())
    }
}

impl<K: Ord + Clone, V: Clone> Extend<(K, V)> for SharedMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}

impl<K: Ord, V, const N: usize> From<[(K, V); N]> for SharedMap<K, V> {
    fn from(values: [(K, V); N]) -> Self {
        Self::new(BTreeMap::from(values))
    }
}

impl<K, V> From<BTreeMap<K, V>> for SharedMap<K, V> {
    fn from(values: BTreeMap<K, V>) -> Self {
        Self::new(values)
    }
}

pub struct SharedMapEntry<'a, K, V> {
    map: &'a mut SharedMap<K, V>,
    key: K,
    exists: bool,
}

impl<'a, K: Ord + Clone, V: Clone> SharedMapEntry<'a, K, V> {
    pub fn or_insert(self, default: V) -> &'a mut V {
        if !self.exists {
            self.map.insert(self.key.clone(), default);
        }
        self.map.get_mut(&self.key).expect("entry inserted")
    }

    pub fn or_insert_with(self, default: impl FnOnce() -> V) -> &'a mut V {
        if !self.exists {
            self.map.insert(self.key.clone(), default());
        }
        self.map.get_mut(&self.key).expect("entry inserted")
    }

    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }
}

pub struct SharedMapIter<'a, K, V> {
    base: std::collections::btree_map::Iter<'a, K, V>,
    edits: std::collections::btree_map::Iter<'a, K, Option<V>>,
    next_base: Option<(&'a K, &'a V)>,
    next_edit: Option<(&'a K, Option<&'a V>)>,
}

impl<'a, K: Ord, V> Iterator for SharedMapIter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.next_base.is_none() {
                self.next_base = self.base.next();
            }
            if self.next_edit.is_none() {
                self.next_edit = self.edits.next().map(|(key, value)| (key, value.as_ref()));
            }
            match (self.next_base, self.next_edit) {
                (None, None) => return None,
                (Some((base_key, base_value)), None) => {
                    self.next_base = None;
                    return Some((base_key, base_value));
                }
                (None, Some((edit_key, edit_value))) => {
                    self.next_edit = None;
                    if let Some(value) = edit_value {
                        return Some((edit_key, value));
                    }
                }
                (Some((base_key, base_value)), Some((edit_key, edit_value))) => {
                    if base_key < edit_key {
                        self.next_base = None;
                        return Some((base_key, base_value));
                    }
                    if edit_key < base_key {
                        self.next_edit = None;
                        if let Some(value) = edit_value {
                            return Some((edit_key, value));
                        }
                    } else {
                        self.next_base = None;
                        self.next_edit = None;
                        if let Some(value) = edit_value {
                            return Some((edit_key, value));
                        }
                    }
                }
            }
        }
    }
}

pub struct SharedMapKeys<'a, K, V> {
    iter: SharedMapIter<'a, K, V>,
}

impl<'a, K: Ord, V> Iterator for SharedMapKeys<'a, K, V> {
    type Item = &'a K;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next().map(|(key, _)| key)
    }
}

impl<V> Index<&str> for SharedMap<String, V> {
    type Output = V;

    fn index(&self, key: &str) -> &Self::Output {
        self.get(key).expect("SharedMap index not found")
    }
}

impl<V: Clone> IndexMut<&str> for SharedMap<String, V> {
    fn index_mut(&mut self, key: &str) -> &mut Self::Output {
        self.get_mut(&key.to_owned())
            .expect("SharedMap index not found")
    }
}

impl<'a, K: Ord + Clone, V: Clone> IntoIterator for &'a SharedMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = SharedMapIter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<K: Ord + Clone + Serialize, V: Clone + Serialize> Serialize for SharedMap<K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl<'de, K, V> Deserialize<'de> for SharedMap<K, V>
where
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        BTreeMap::<K, V>::deserialize(deserializer).map(Self::new)
    }
}

/// A value that state clones share until one of them is mutated. Unlike
/// [`SharedMap`] the first mutation after a publication copies the whole value,
/// so it is for collections that rarely change.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Shared<T: Eq>(Arc<T>);

impl<T: Eq> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T: Eq> std::ops::Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Eq + Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: Eq + fmt::Debug> fmt::Debug for Shared<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl<T: Eq + Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de, T: Eq + Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::from)
    }
}

/// Iteration over a room collection that can be either a plain slice (tests
/// and projections) or a shared `SharedVec` (live `AppState`).
pub trait RoomCollection {
    fn room_iter(&self) -> Box<dyn Iterator<Item = &crate::state::RoomSummary> + '_>;
}

impl RoomCollection for [crate::state::RoomSummary] {
    fn room_iter(&self) -> Box<dyn Iterator<Item = &crate::state::RoomSummary> + '_> {
        Box::new(self.iter())
    }
}

impl<const N: usize> RoomCollection for [crate::state::RoomSummary; N] {
    fn room_iter(&self) -> Box<dyn Iterator<Item = &crate::state::RoomSummary> + '_> {
        Box::new(self.iter())
    }
}

impl RoomCollection for Vec<crate::state::RoomSummary> {
    fn room_iter(&self) -> Box<dyn Iterator<Item = &crate::state::RoomSummary> + '_> {
        Box::new(self.iter())
    }
}

impl RoomCollection for SharedVec<crate::state::RoomSummary> {
    fn room_iter(&self) -> Box<dyn Iterator<Item = &crate::state::RoomSummary> + '_> {
        Box::new(self.iter())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn profile_snapshot_identity_changes_on_peer_update() {
        let mut state = crate::AppState::default();
        let original = state.profile.users.clone();
        assert!(original.shares_snapshot(&state.clone().profile.users));
        let peer = "@peer:example.org".to_owned();
        state.profile.users.insert(
            peer.clone(),
            crate::UserProfile {
                user_id: peer.clone(),
                display_name: None,
                display_label: "Peer".to_owned(),
                original_display_label: "Peer".to_owned(),
                mention_search_terms: vec![],
                avatar: None,
            },
        );
        assert!(!original.shares_snapshot(&state.profile.users));
        let previous = state.profile.users.clone();
        state.profile.users.get_mut(&peer).unwrap().display_label = "New label".to_owned();
        assert!(!previous.shares_snapshot(&state.profile.users));
    }
    use super::{COMPACT_EDITS, SharedMap, SharedVec};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn shared_vec_compares_effective_values_for_shared_bases() {
        let base = SharedVec::new(vec![10, 20, 30]);

        let mut left = base.clone();
        let mut right = base.clone();
        *left.get_mut(0).unwrap() = 11;
        *right.get_mut(0).unwrap() = 12;
        assert_ne!(left, right);
        assert_eq!(left.changed_indices(&right), Some(BTreeSet::from([0])));
        assert_eq!(right.changed_indices(&left), Some(BTreeSet::from([0])));

        let mut touched = base.clone();
        *touched.get_mut(1).unwrap() = 20;
        assert_eq!(touched, base);
        assert_eq!(touched.changed_indices(&base), Some(BTreeSet::new()));
        assert_eq!(base.changed_indices(&touched), Some(BTreeSet::new()));

        let mut reverted = base.clone();
        *reverted.get_mut(2).unwrap() = 99;
        assert_ne!(reverted, base);
        assert_eq!(reverted.changed_indices(&base), Some(BTreeSet::from([2])));
        *reverted.get_mut(2).unwrap() = 30;
        assert_eq!(reverted, base);
        assert_eq!(reverted.changed_indices(&base), Some(BTreeSet::new()));
    }

    #[test]
    fn shared_map_compares_effective_values_for_shared_bases() {
        let base = SharedMap::new(BTreeMap::from([("a", 1), ("b", 2), ("c", 3)]));

        let mut left = base.clone();
        let mut right = base.clone();
        left.insert("a", 10);
        right.insert("a", 20);
        assert_ne!(left, right);
        assert_eq!(left.changed_keys(&right), Some(BTreeSet::from(["a"])));
        assert_eq!(right.changed_keys(&left), Some(BTreeSet::from(["a"])));

        let mut touched = base.clone();
        *touched.get_mut("b").unwrap() = 2;
        assert_eq!(touched, base);
        assert_eq!(touched.changed_keys(&base), Some(BTreeSet::new()));
        assert_eq!(base.changed_keys(&touched), Some(BTreeSet::new()));

        let mut inserted_same = base.clone();
        assert_eq!(inserted_same.insert("c", 3), Some(3));
        assert_eq!(inserted_same, base);
        assert_eq!(inserted_same.changed_keys(&base), Some(BTreeSet::new()));

        let mut reverted = base.clone();
        reverted.insert("b", 99);
        assert_ne!(reverted, base);
        assert_eq!(reverted.changed_keys(&base), Some(BTreeSet::from(["b"])));
        reverted.insert("b", 2);
        assert_eq!(reverted, base);
        assert_eq!(reverted.changed_keys(&base), Some(BTreeSet::new()));

        let mut removed_then_restored = base.clone();
        assert_eq!(removed_then_restored.remove(&"a"), Some(1));
        assert_ne!(removed_then_restored, base);
        assert_eq!(
            removed_then_restored.changed_keys(&base),
            Some(BTreeSet::from(["a"]))
        );
        removed_then_restored.insert("a", 1);
        assert_eq!(removed_then_restored, base);
        assert_eq!(
            removed_then_restored.changed_keys(&base),
            Some(BTreeSet::new())
        );
    }

    #[test]
    fn shared_map_bulk_inserts_do_not_copy_an_unshared_base() {
        super::counters::reset();
        let mut map = SharedMap::default();
        for key in 0..2_000 {
            map.insert(key, key);
        }
        assert_eq!(map.len(), 2_000);
        assert_eq!(super::counters::deep_clones(), 0);

        // A snapshot keeps its values when the live map compacts past it.
        let snapshot = map.clone();
        for key in 0..100 {
            map.insert(key, key + 1);
        }
        for key in 1_990..2_000 {
            assert_eq!(map.remove(&key), Some(key));
        }
        assert!(snapshot.iter().all(|(key, value)| key == value));
        assert_eq!(snapshot.len(), 2_000);
        assert_eq!(map.len(), 1_990);
        assert_eq!(map.get(&0), Some(&1));
        assert_ne!(map, snapshot);
        // The shared base is copied once, not once per threshold.
        assert!(super::counters::deep_clones() < 2 * 2_000);
    }

    #[test]
    fn shared_map_remove_compacts_tombstones() {
        let entries: BTreeMap<usize, usize> = (0..80).map(|key| (key, key)).collect();
        let mut map = SharedMap::new(entries);
        for key in 0..70 {
            assert_eq!(map.remove(&key), Some(key));
        }
        assert_eq!(map.len(), 10);
        assert!(map.edits.len() < COMPACT_EDITS);
    }
}
