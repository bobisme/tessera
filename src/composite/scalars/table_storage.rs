use super::runtime::Nominal;
use crate::shared::Arc;
use std::collections::HashMap;

pub(super) const FREQUENCY_OVERFLOW: &str = "frequency count overflow";

pub(super) fn increment_frequency(count: &mut i64) -> Result<(), &'static str> {
    *count = count.checked_add(1).ok_or(FREQUENCY_OVERFLOW)?;
    Ok(())
}

/// Immutable exact key identity. Ordering is used only when explicitly sorting.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Key {
    Int(i64),
    Bool(bool),
    Rune(char),
    String(Arc<str>),
    Bytes(Arc<[u8]>),
    Tuple(Vec<Key>),
    Record(Vec<(Arc<str>, Key)>),
    Seq(Vec<Key>),
    Variant(Nominal, Arc<str>, Vec<Key>),
}

/// The hash index is only for lookup; iteration always follows `entries`.
#[derive(Clone, Debug)]
pub(crate) struct Table<V> {
    positions: HashMap<Arc<Key>, usize>,
    entries: Vec<(Arc<Key>, V)>,
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self {
            positions: HashMap::new(),
            entries: Vec::new(),
        }
    }
}

impl<V: PartialEq> PartialEq for Table<V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}

impl<V> Table<V> {
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&Key, &V)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_ref(), value))
    }

    pub(super) fn entry_at(&self, index: usize) -> Option<(&Key, &V)> {
        self.entries
            .get(index)
            .map(|(key, value)| (key.as_ref(), value))
    }

    pub(super) fn sorted(&self) -> Vec<(&Key, &V)> {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_unstable_by_key(|(key, _)| *key);
        entries
    }

    pub(super) fn get(&self, key: &Key) -> Option<&V> {
        self.positions.get(key).map(|&i| &self.entries[i].1)
    }

    pub(super) fn map_values<U>(self, mut transform: impl FnMut(V) -> U) -> Table<U> {
        Table {
            positions: self.positions,
            entries: self
                .entries
                .into_iter()
                .map(|(key, value)| (key, transform(value)))
                .collect(),
        }
    }

    pub(super) fn get_or_insert(&mut self, key: Key, value: V) -> &mut V {
        let key = Arc::new(key);
        let position = self
            .positions
            .entry(key.clone())
            .or_insert(self.entries.len());
        if *position == self.entries.len() {
            self.entries.push((key, value));
        }
        &mut self.entries[*position].1
    }

    pub(super) fn insert(&mut self, key: Key, value: V) {
        if let Some(&i) = self.positions.get(&key) {
            self.entries[i].1 = value;
        } else {
            self.get_or_insert(key, value);
        }
    }

    pub(super) fn remove(&mut self, key: &Key) {
        if let Some(i) = self.positions.remove(key) {
            self.entries.remove(i);
            for (key, _) in &self.entries[i..] {
                *self.positions.get_mut(key).expect("indexed entry") -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_increment_keeps_the_last_valid_count_on_overflow() {
        let mut count = i64::MAX - 1;
        assert_eq!(increment_frequency(&mut count), Ok(()));
        assert_eq!(increment_frequency(&mut count), Err(FREQUENCY_OVERFLOW));
        assert_eq!(count, i64::MAX);
    }

    #[test]
    fn independent_hash_seeds_and_insertions_do_not_affect_equality_or_sorting() {
        let mut left = Table::default();
        let mut right = Table::default();
        left.insert(Key::Int(7), "seven");
        left.insert(Key::Int(1), "one");
        right.insert(Key::Int(1), "one");
        right.insert(Key::Int(7), "seven");
        assert_eq!(left, right);
        assert!(!left.iter().eq(right.iter()));
        assert_eq!(left.sorted(), right.sorted());
        left.insert(Key::Int(7), "changed");
        assert_ne!(left, right);
        assert_eq!(left.iter().next(), Some((&Key::Int(7), &"changed")));
        left.remove(&Key::Int(7));
        left.insert(Key::Int(7), "seven");
        assert_eq!(left, right);
        assert!(left.iter().eq(right.iter()));
    }
}
