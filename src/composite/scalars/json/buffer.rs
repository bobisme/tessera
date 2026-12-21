use super::Scalar;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// `len` is part of the value: reads never expose a newer snapshot. The
/// usual, unbranched append can share storage; appending to an older prefix
/// forks it. No document traversal or parsing state lives in this buffer.
#[derive(Clone, Default)]
pub(crate) struct Buffer {
    storage: Arc<Mutex<Storage>>,
    len: usize,
}

#[derive(Default, PartialEq)]
struct Storage {
    items: Vec<Scalar>,
    keys: HashMap<Arc<str>, usize>,
}

impl Storage {
    fn prefix(&self, len: usize) -> Self {
        Self {
            items: self.items[..len].to_vec(),
            keys: self
                .keys
                .iter()
                .filter(|&(_, &index)| index < len)
                .map(|(key, &index)| (key.clone(), index))
                .collect(),
        }
    }
}

impl Buffer {
    pub(in crate::composite::scalars) fn push(
        &self,
        value: Scalar,
        key: Option<Arc<str>>,
    ) -> Option<Self> {
        let mut storage = self.storage.lock().unwrap();
        if let Some(key) = &key
            && storage.keys.get(key).is_some_and(|&index| index < self.len)
        {
            return None;
        }
        let append = |storage: &mut Storage| {
            if let Some(key) = key {
                storage.keys.insert(key, self.len);
            }
            storage.items.push(value);
        };
        let backing = if storage.items.len() == self.len {
            append(&mut storage);
            self.storage.clone()
        } else {
            let mut fork = storage.prefix(self.len);
            append(&mut fork);
            Arc::new(Mutex::new(fork))
        };
        Some(Self {
            storage: backing,
            len: self.len + 1,
        })
    }

    pub(in crate::composite::scalars) fn read<T>(&self, reader: impl FnOnce(&[Scalar]) -> T) -> T {
        let storage = self.storage.lock().unwrap();
        reader(&storage.items[..self.len])
    }
    fn snapshot(&self) -> Storage {
        self.storage.lock().unwrap().prefix(self.len)
    }
}

impl PartialEq for Buffer {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && (Arc::ptr_eq(&self.storage, &other.storage) || self.snapshot() == other.snapshot())
    }
}

impl std::fmt::Debug for Buffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Debug output must be independent of sibling workers and appends.
        formatter
            .debug_struct("Buffer")
            .field("len", &self.len)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_snapshots_hide_later_appends_and_allow_forks() {
        let seed = Buffer::default();
        let first = seed.push(Scalar::Int(1), Some("a".into())).unwrap();
        let second = first.push(Scalar::Int(2), Some("b".into())).unwrap();
        assert!(second.push(Scalar::Int(3), Some("b".into())).is_none());
        let fork = first.push(Scalar::Int(3), Some("b".into())).unwrap();
        assert_eq!(first.read(<[Scalar]>::to_vec), [Scalar::Int(1)]);
        assert_eq!(
            second.read(<[Scalar]>::to_vec),
            [Scalar::Int(1), Scalar::Int(2)]
        );
        assert_eq!(
            fork.read(<[Scalar]>::to_vec),
            [Scalar::Int(1), Scalar::Int(3)]
        );
    }

    #[test]
    fn concurrent_appends_to_a_shared_prefix_do_not_leak_between_copies() {
        let prefix = Buffer::default()
            .push(Scalar::Int(0), Some("prefix".into()))
            .unwrap();
        let workers = 8;
        let barrier = std::sync::Barrier::new(workers);
        std::thread::scope(|scope| {
            for worker in 0..workers {
                let source = prefix.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    let item = Scalar::Int(worker as i64 + 1);
                    barrier.wait();
                    let fork = source.push(item.clone(), Some("shared".into())).unwrap();
                    barrier.wait();
                    assert!(fork.push(Scalar::Unit, Some("shared".into())).is_none());
                    assert_eq!(fork.read(<[Scalar]>::to_vec), [Scalar::Int(0), item]);
                    assert_eq!(source.read(<[Scalar]>::to_vec), [Scalar::Int(0)]);
                });
            }
        });
    }

    #[test]
    fn snapshots_with_different_key_indexes_are_not_equal() {
        let seed = Buffer::default();
        let left = seed.push(Scalar::Unit, Some("left".into())).unwrap();
        let right = seed.push(Scalar::Unit, Some("right".into())).unwrap();
        assert_ne!(left, right);
        assert_eq!(left, seed.push(Scalar::Unit, Some("left".into())).unwrap());
    }
}
