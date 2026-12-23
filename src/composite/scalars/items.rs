//! The items of a `Seq`. A sequence that was appended to shares storage with
//! spare room, so appending to its newest version writes only the new items.
//! Every version keeps its own length and never sees items added after it.
//! An item that holds an older version would keep the storage alive, so only
//! element types that cannot do that grow in place (`grows.rs`).
use crate::shared::Arc;
use std::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    ops::Deref,
    sync::atomic::{AtomicUsize, Ordering},
};

/// A vector of this many items is kept as it is instead of being copied.
pub(super) const LONG: usize = 64;

pub(crate) enum Items<T> {
    Exact(Arc<[T]>),
    /// The first `len` items of the storage, all written.
    Shared(Arc<Storage<T>>, usize),
}

pub(crate) struct Storage<T> {
    cells: Box<[UnsafeCell<MaybeUninit<T>>]>,
    /// Cells taken by some append. Whoever advances this from its own length
    /// may write the cells in between; every other append must copy.
    taken: AtomicUsize,
    /// Cells written, which `drop` releases.
    written: AtomicUsize,
    /// The element type that it grows at.
    mark: u64,
}

// SAFETY: a cell is written once, by the append that took it, before any
// `Items` that covers it exists. After that it is only read, until the drop.
unsafe impl<T: Send + Sync> Send for Storage<T> {}
unsafe impl<T: Send + Sync> Sync for Storage<T> {}

impl<T> Storage<T> {
    fn new(room: usize, mark: u64) -> Self {
        #[cfg(test)]
        live::change(1);
        Self {
            cells: (0..room)
                .map(|_| UnsafeCell::new(MaybeUninit::uninit()))
                .collect(),
            taken: AtomicUsize::new(0),
            written: AtomicUsize::new(0),
            mark,
        }
    }

    /// Write `count` items after the first `len`, unless there is no room or
    /// another append already continued from there.
    fn extend(
        &self,
        len: usize,
        count: usize,
        mut items: impl Iterator<Item = T>,
    ) -> Option<usize> {
        let end = len
            .checked_add(count)
            .filter(|&end| end <= self.cells.len())?;
        self.taken
            .compare_exchange(len, end, Ordering::Relaxed, Ordering::Relaxed)
            .ok()?;
        for cell in &self.cells[len..end] {
            let item = items.next().expect("counted items");
            // SAFETY: the exchange gave this call the only access to the cell.
            unsafe { (*cell.get()).write(item) };
        }
        // A panic above leaves `written` behind, which only leaks.
        self.written.store(end, Ordering::Release);
        Some(end)
    }
}

impl<T> Drop for Storage<T> {
    fn drop(&mut self) {
        #[cfg(test)]
        live::change(-1);
        let written = *self.written.get_mut();
        for cell in &mut self.cells[..written] {
            // SAFETY: the first `written` cells hold items.
            unsafe { cell.get_mut().assume_init_drop() };
        }
    }
}

impl<T> Deref for Items<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        match self {
            Self::Exact(items) => items,
            Self::Shared(storage, len) => {
                debug_assert!(*len <= storage.cells.len());
                // SAFETY: a version covers only cells of its storage, which
                // are written and never change again, and both wrappers have
                // the layout of `T`.
                unsafe { std::slice::from_raw_parts(storage.cells.as_ptr().cast(), *len) }
            }
        }
    }
}

impl<T> Items<T> {
    /// The items, if nothing else can read them.
    pub(super) fn get_mut(&mut self) -> Option<&mut [T]> {
        match self {
            Self::Exact(items) => Arc::get_mut(items),
            Self::Shared(storage, len) => {
                let cells = &mut Arc::get_mut(storage)?.cells[..*len];
                // SAFETY: these cells are written, both wrappers have the
                // layout of `T`, and nothing else can read this storage.
                Some(unsafe { &mut *(std::ptr::from_mut(cells) as *mut [T]) })
            }
        }
    }
}

impl<T: Clone> Items<T> {
    /// This sequence and then `count` more items. Items of the type that
    /// `mark` names must not be able to hold a sequence of that type.
    pub(super) fn append(&self, mark: u64, count: usize, items: impl Iterator<Item = T>) -> Self {
        if count == 0 {
            // Taking no cells would not keep other appends away.
            return self.clone();
        }
        let mut items = items;
        if let Self::Shared(storage, len) = self
            && storage.mark == mark
            && let Some(end) = storage.extend(*len, count, &mut items)
        {
            return Self::Shared(storage.clone(), end);
        }
        let len = self.len() + count;
        let storage = Storage::new(len + len / 2 + 2, mark);
        let end = storage.extend(0, len, self.iter().cloned().chain(items));
        Self::Shared(Arc::new(storage), end.expect("new storage has room"))
    }
}

impl<T> Clone for Items<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Exact(items) => Self::Exact(items.clone()),
            Self::Shared(storage, len) => Self::Shared(storage.clone(), *len),
        }
    }
}

impl<T: PartialEq> PartialEq for Items<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Items<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl<T> From<Arc<[T]>> for Items<T> {
    fn from(items: Arc<[T]>) -> Self {
        Self::Exact(items)
    }
}

impl<T> From<Vec<T>> for Items<T> {
    /// A long vector becomes the storage, without a copy of its items. It is
    /// full, so nothing is ever added to it.
    fn from(items: Vec<T>) -> Self {
        let len = items.len();
        if len < LONG || len < items.capacity() {
            return Self::Exact(items.into());
        }
        let cells = Box::into_raw(items.into_boxed_slice());
        // SAFETY: both wrappers have the layout of `T`, and every item is
        // initialized and owned by this box alone.
        let cells = unsafe { Box::from_raw(cells as *mut [UnsafeCell<MaybeUninit<T>>]) };
        #[cfg(test)]
        live::change(1);
        let storage = Storage {
            cells,
            taken: AtomicUsize::new(len),
            written: AtomicUsize::new(len),
            mark: 0,
        };
        Self::Shared(Arc::new(storage), len)
    }
}

impl<T: Clone> From<&[T]> for Items<T> {
    fn from(items: &[T]) -> Self {
        Self::Exact(items.into())
    }
}

impl<T, const N: usize> From<[T; N]> for Items<T> {
    fn from(items: [T; N]) -> Self {
        Self::Exact(items.into())
    }
}

impl<T> FromIterator<T> for Items<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self::Exact(items.into_iter().collect())
    }
}

/// Counts the storages of this thread, to find those that are never freed.
#[cfg(test)]
pub(crate) mod live {
    use std::cell::Cell;

    thread_local!(static LIVE: Cell<isize> = const { Cell::new(0) });

    pub(super) fn change(by: isize) {
        LIVE.with(|live| live.set(live.get() + by));
    }

    pub(crate) fn count() -> isize {
        LIVE.with(Cell::get)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc as Token;

    fn grown(items: &[i64]) -> Items<i64> {
        items.iter().fold(Vec::new().into(), |all: Items<_>, &x| {
            all.append(0, 1, std::iter::once(x))
        })
    }

    /// Whether an append continued in the storage of `from`. A test of what
    /// happens in shared storage proves nothing if there was no room.
    fn shares<T>(from: &Items<T>, to: &Items<T>) -> bool {
        from.as_ptr() == to.as_ptr()
    }

    #[test]
    fn older_versions_keep_their_items_and_forks_do_not_meet() {
        let base = grown(&[1, 2, 3, 4]);
        let left = base.append(0, 2, [5, 6].into_iter());
        let right = base.append(0, 1, [7].into_iter());
        let again = left.append(0, 1, [8].into_iter());
        assert!(shares(&base, &left) && shares(&left, &again));
        assert!(!shares(&base, &right));
        assert_eq!(*base, [1, 2, 3, 4]);
        assert_eq!(*left, [1, 2, 3, 4, 5, 6]);
        assert_eq!(*right, [1, 2, 3, 4, 7]);
        assert_eq!(*again, [1, 2, 3, 4, 5, 6, 8]);
        assert_eq!(base, vec![1, 2, 3, 4].into());
        assert!(shares(&base, &base.append(0, 0, [].into_iter())));
        assert!(grown(&[]).append(0, 0, [].into_iter()).is_empty());
    }

    #[test]
    fn byte_chunks_compare_by_content() {
        use crate::composite::scalars::runtime::{Chunks, Scalar};
        let build = |chunks: &[&str]| {
            let chunks = chunks.iter().map(|x| Scalar::Bytes(x.as_bytes().into()));
            Chunks(chunks.fold(Vec::new().into(), |all: Items<_>, chunk| {
                all.append(0, 1, std::iter::once(chunk))
            }))
        };
        assert_eq!(build(&["ab", "c"]), build(&["a", "bc"]));
        assert_eq!(build(&["abc"]), build(&["a", "b", "c"]));
        assert_ne!(build(&["ab", "c"]), build(&["ab", "d"]));
        assert_ne!(build(&["ab"]), build(&["ab", "c"]));
    }

    #[test]
    fn appending_copies_a_bounded_number_of_items_for_each() {
        let mut items: Items<usize> = Vec::new().into();
        let mut moves = 0;
        let count = if cfg!(miri) { 300 } else { 100_000 };
        for n in 0..count {
            let before = items.as_ptr();
            items = items.append(0, 1, std::iter::once(n));
            moves += usize::from(items.as_ptr() != before);
        }
        assert!(items.iter().copied().eq(0..count));
        assert!(moves < 40, "{moves}");
    }

    #[test]
    fn a_long_vector_is_not_copied() {
        for len in [0, 1, 63, 64, 65, 1000] {
            let token = Token::new(());
            let vector = vec![token.clone(); len];
            let (address, room) = (vector.as_ptr(), vector.capacity());
            let mut items: Items<_> = vector.into();
            assert_eq!((items.len(), room), (len, len));
            assert_eq!(items.as_ptr() == address, len >= 64);
            assert_eq!(items.get_mut().map(|items| items.len()), Some(len));
            let copy = items.clone();
            assert!(items.get_mut().is_none());
            let more = copy.append(0, 1, std::iter::once(token.clone()));
            assert_eq!((items.len(), more.len()), (len, len + 1));
            drop((items, copy, more));
            assert_eq!(Token::strong_count(&token), 1);
        }
        let mut spare = Vec::with_capacity(1000);
        spare.extend(0..100);
        assert!(Items::from(spare).iter().copied().eq(0..100));
    }

    #[test]
    fn storage_grows_only_at_the_type_it_was_made_for() {
        let items = grown(&[1, 2, 3, 4]);
        let wider = items.append(1, 1, [5].into_iter());
        assert!(!shares(&items, &wider));
        assert_eq!(*wider, [1, 2, 3, 4, 5]);
        // The same append at its own type had room.
        assert!(shares(&items, &items.append(0, 1, [5].into_iter())));
    }

    #[test]
    fn every_item_is_dropped_once() {
        let token = Token::new(());
        let one = || std::iter::once(token.clone());
        let mut items: Items<Token<()>> = vec![token.clone()].into();
        let mut kept = Vec::new();
        for _ in 0..50 {
            items = items.append(0, 1, one());
            kept.push(items.append(0, 1, one()));
            kept.push(items.append(0, 1, one()));
        }
        drop(items);
        assert_eq!(kept[99].len(), 52);
        drop(kept);
        assert_eq!(Token::strong_count(&token), 1);
    }

    #[test]
    fn an_iterator_that_panics_leaves_older_versions_usable() {
        let token = Token::new(());
        let empty: Items<Token<()>> = Vec::new().into();
        // This storage has room, so the failed append took cells in it.
        let base = empty.append(0, 1, std::iter::once(token.clone()));
        let bad = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            base.append(0, 1, std::iter::from_fn(|| panic!("no item")))
        }));
        assert!(bad.is_err());
        let next = base.append(0, 1, std::iter::once(token.clone()));
        assert!(!shares(&base, &next));
        assert_eq!((base.len(), next.len()), (1, 2));
        drop((empty, base, next));
        assert_eq!(Token::strong_count(&token), 1);
    }

    #[test]
    fn concurrent_appends_to_one_version_stay_apart() {
        for _ in 0..if cfg!(miri) { 3 } else { 2000 } {
            let base = grown(&[0, 1, 2, 3]);
            let shared = AtomicUsize::new(0);
            let barrier = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for worker in 0..4 {
                    let (base, barrier, shared) = (base.clone(), &barrier, &shared);
                    scope.spawn(move || {
                        barrier.wait();
                        let mut mine = base.append(0, 1, std::iter::once(worker * 10));
                        let first = usize::from(shares(&base, &mine));
                        shared.fetch_add(first, Ordering::Relaxed);
                        for step in 1..5 {
                            mine = mine.append(0, 1, std::iter::once(worker * 10 + step));
                        }
                        let own = (0..5).map(|step| worker * 10 + step);
                        assert!(mine.iter().copied().eq((0..4).chain(own)));
                        assert_eq!(*base, [0, 1, 2, 3]);
                    });
                }
            });
            assert_eq!(shared.into_inner(), 1, "one append may take the room");
        }
    }
}
