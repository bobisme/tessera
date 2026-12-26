//! The items of a `Seq`. A sequence that was appended to shares storage with
//! spare room, so appending to its newest version writes only the new items.
//! Every version keeps its own length and never sees items added after it.
//! A list without its last items is such a version too. The storage still has
//! those items, so an append to it copies, unless nothing else holds the
//! storage: then `cut` drops them first.
//! An item that holds an older version would keep the storage alive, so only
//! element types that cannot do that grow in place (`grows.rs`).
//! Whole numbers that follow each other are kept as the first one and a count.
//! Reading them as a slice makes the list, so code that may meet a long range
//! uses `len`, `nth`, `values` and `part`, or checks the length before.
use crate::shared::Arc;
use std::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    ops::{Deref, Range},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// A vector of this many items is kept as it is instead of being copied.
pub(super) const LONG: usize = 64;

/// The most items of a list that is made from a range: 3 GB of values. Building
/// a longer range took over 22 GB before ranges were kept as two numbers.
pub(super) const LONGEST: usize = 1 << 26;

/// `{:#}` writes the first and last number of a range longer than this.
pub(super) const SHOWN: usize = 1 << 16;

/// Copying a shorter list costs less than a look at what else holds it. Tests
/// of whole programs use short lists.
const WORTH_CUTTING: usize = if cfg!(test) { 2 } else { LONG };

pub(crate) enum Items<T> {
    Exact(Arc<[T]>),
    /// The first `len` items of the storage, all written.
    Shared(Arc<Storage<T>>, usize),
    Range(Arc<Run<T>>),
}

/// The numbers from `start` on, at least one. All of them fit in an i64.
pub(crate) struct Run<T> {
    start: i64,
    len: usize,
    item: fn(i64) -> T,
    /// Made when something reads the numbers as a slice.
    list: OnceLock<Box<[T]>>,
}

impl<T> Run<T> {
    fn at(&self, index: usize) -> T {
        (self.item)(self.start + index as i64)
    }

    /// The numbers as a list. Not inlined, because lists are read everywhere.
    #[cold]
    #[inline(never)]
    fn list(&self) -> &[T] {
        self.list.get_or_init(|| {
            // The evaluator reports this before it gets here.
            assert!(
                self.len <= LONGEST,
                "a list of {} numbers is too long",
                self.len
            );
            (0..self.len).map(|index| self.at(index)).collect()
        })
    }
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

/// The same box, whose cells can be written while others read their neighbours.
fn wrapped<T>(cells: Box<[MaybeUninit<T>]>) -> Box<[UnsafeCell<MaybeUninit<T>>]> {
    // SAFETY: `UnsafeCell` has the layout of what it holds.
    unsafe { Box::from_raw(Box::into_raw(cells) as *mut [UnsafeCell<MaybeUninit<T>>]) }
}

impl<T> Storage<T> {
    fn new(room: usize, mark: u64) -> Self {
        #[cfg(test)]
        live::change(1);
        Self {
            cells: wrapped(Box::new_uninit_slice(room)),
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
            Self::Range(run) => run.list(),
        }
    }
}

impl<T> Items<T> {
    /// `len` numbers from `start` on, or None if one does not fit in an i64.
    pub(super) fn range(start: i64, len: usize, item: fn(i64) -> T) -> Option<Self> {
        let Some(last) = len.checked_sub(1) else {
            return Some(Self::Exact([].into()));
        };
        start.checked_add(i64::try_from(last).ok()?)?;
        let list = OnceLock::new();
        Some(Self::Range(Arc::new(Run {
            start,
            len,
            item,
            list,
        })))
    }

    /// The first number and the count, if this is a range.
    pub(super) fn as_range(&self) -> Option<(i64, usize)> {
        match self {
            Self::Range(run) => Some((run.start, run.len)),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Exact(items) => items.len(),
            Self::Shared(_, len) => *len,
            Self::Range(run) => run.len,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether both are the same storage, not only equal.
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Range(a), Self::Range(b)) => Arc::ptr_eq(a, b),
            (Self::Range(_), _) | (_, Self::Range(_)) => false,
            _ => std::ptr::eq(&**self, &**other),
        }
    }

    /// Whether copying this list is worth a look at what else holds it.
    pub(super) fn is_long_and_shared(&self) -> bool {
        matches!(self, Self::Shared(_, len) if *len >= WORTH_CUTTING)
    }

    /// Whether an append at this mark has to copy a long list only because
    /// the storage goes on after it.
    pub(super) fn is_cut_short(&self, mark: u64) -> bool {
        matches!(self, Self::Shared(storage, len) if *len >= WORTH_CUTTING
            && storage.mark == mark
            && storage.taken.load(Ordering::Relaxed) != *len)
    }

    /// Drop what the storage has after this list, if nothing else holds it.
    pub(super) fn cut(&mut self) {
        if let Self::Shared(storage, len) = self
            && let Some(storage) = Arc::get_mut(storage)
        {
            #[cfg(test)]
            live::cut();
            let written = std::mem::replace(storage.written.get_mut(), *len);
            *storage.taken.get_mut() = *len;
            for cell in storage.cells.get_mut(*len..written).unwrap_or_default() {
                // SAFETY: the first `written` cells held items. No version
                // that covers this one is left, and `written` no longer
                // counts it, so nothing reads or drops it again.
                unsafe { cell.get_mut().assume_init_drop() };
            }
        }
    }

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
            Self::Range(_) => None,
        }
    }
}

/// See [`Items::values`]. A list costs the same as its own iterator.
pub(super) struct Values<'a, T> {
    list: std::slice::Iter<'a, T>,
    run: Option<&'a Run<T>>,
    next: usize,
}

impl<T: Clone> Iterator for Values<'_, T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        if let Some(item) = self.list.next() {
            return Some(item.clone());
        }
        let run = self.run.filter(|run| self.next < run.len)?;
        self.next += 1;
        Some(run.at(self.next - 1))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.run.map_or(self.list.len(), |run| run.len - self.next);
        (len, Some(len))
    }
}

impl<T: Clone> Items<T> {
    /// The items on their own, copied if they lie in a storage.
    pub(super) fn shared(&self) -> Arc<[T]> {
        match self {
            Self::Exact(items) => items.clone(),
            _ => (**self).into(),
        }
    }

    /// The item at an offset.
    #[inline]
    pub(super) fn nth(&self, index: usize) -> Option<T> {
        match self {
            Self::Range(run) => (index < run.len).then(|| run.at(index)),
            _ => self.get(index).cloned(),
        }
    }

    /// Every item, without a list of them.
    #[inline]
    pub(super) fn values(&self) -> Values<'_, T> {
        match self {
            Self::Range(run) => Values {
                list: [].iter(),
                run: Some(run),
                next: 0,
            },
            _ => Values {
                list: self.iter(),
                run: None,
                next: 0,
            },
        }
    }

    /// The items in a range of offsets, if all of them exist. The first ones
    /// share the storage, unless that would keep more than twice the room.
    pub(super) fn part(&self, part: Range<usize>) -> Option<Self> {
        let Self::Range(run) = self else {
            if part == (0..self.len()) {
                return Some(self.clone());
            }
            if let Self::Shared(storage, len) = self
                && part.start == 0
                && part.end <= *len
                && part.end >= storage.cells.len() / 2
            {
                return Some(Self::Shared(storage.clone(), part.end));
            }
            let items = self.get(part)?;
            #[cfg(test)]
            live::copied(items.len());
            // The copy can be shared by the next part of it.
            return Some(if items.len() < LONG {
                items.into()
            } else {
                items.to_vec().into()
            });
        };
        if part.start > part.end || part.end > run.len {
            return None;
        }
        // An empty part at the end may start after the largest number.
        let start = run.start.saturating_add(part.start as i64);
        Self::range(start, part.len(), run.item)
    }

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
        #[cfg(test)]
        live::copied(self.len());
        let storage = Storage::new(len + len / 2 + 2, mark);
        let end = storage.extend(0, len, self.iter().cloned().chain(items));
        Self::Shared(Arc::new(storage), end.expect("new storage has room"))
    }
}

/// The storage of bytes that an append made. See [`Items::followed_by`].
const GROWN: u64 = 1;

impl<T: Copy> Storage<T> {
    /// [`Self::extend`] with a copy of a slice. Whether there was room.
    fn extend_from(&self, len: usize, items: &[T]) -> bool {
        let Some(end) = len
            .checked_add(items.len())
            .filter(|&end| end <= self.cells.len())
        else {
            return false;
        };
        let (from, to) = (Ordering::Relaxed, Ordering::Relaxed);
        if self.taken.compare_exchange(len, end, from, to).is_err() {
            return false;
        }
        // SAFETY: the exchange gave this call the only access to these cells,
        // and what is read was written before, so the two do not overlap.
        unsafe {
            let cells = self.cells.as_ptr().add(len);
            UnsafeCell::raw_get(cells)
                .cast::<T>()
                .copy_from_nonoverlapping(items.as_ptr(), items.len());
        }
        self.written.store(end, Ordering::Release);
        true
    }
}

/// A `String` or `Bytes`, whose items are bytes.
impl<T: Copy> Items<T> {
    /// These items and then more. Most values are extended once or never, so
    /// the first append makes a copy without spare room. The next one takes the
    /// value for one that grows. A second append to the same version copies.
    pub(super) fn followed_by(&self, more: &[T]) -> Self {
        if more.is_empty() {
            return self.clone();
        }
        let len = self.len() + more.len();
        let mut room = len;
        let grown = |storage: &Storage<T>| {
            #[cfg(test)]
            if live::copies_always() {
                return false;
            }
            storage.mark == GROWN
        };
        if let Self::Shared(storage, end) = self
            && grown(storage)
        {
            if storage.extend_from(*end, more) {
                return Self::Shared(storage.clone(), len);
            }
            if storage.taken.load(Ordering::Relaxed) == *end {
                room += len / 2;
            }
        }
        #[cfg(test)]
        live::copied(self.len());
        if len < LONG {
            return Self::Exact([self, more].concat().into());
        }
        let storage = Storage::new(room, GROWN);
        let written = storage.extend_from(0, self) && storage.extend_from(self.len(), more);
        debug_assert!(written);
        Self::Shared(Arc::new(storage), len)
    }
}

impl<T> Clone for Items<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Exact(items) => Self::Exact(items.clone()),
            Self::Shared(storage, len) => Self::Shared(storage.clone(), *len),
            Self::Range(run) => Self::Range(run.clone()),
        }
    }
}

impl<T: PartialEq> PartialEq for Items<T> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Range(a), Self::Range(b)) => (a.start, a.len) == (b.start, b.len),
            (Self::Range(run), list) | (list, Self::Range(run)) => {
                run.len == list.len()
                    && list
                        .iter()
                        .enumerate()
                        .all(|(index, item)| run.at(index) == *item)
            }
            _ => **self == **other,
        }
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Items<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Range(run) if run.len > LONGEST => {
                write!(f, "{} numbers from {}", run.len, run.start)
            }
            _ => (**self).fmt(f),
        }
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

    thread_local! {
        static LIVE: Cell<isize> = const { Cell::new(0) };
        /// Items copied by appends and slices, and lists that were cut.
        static WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    }

    thread_local! {
        /// Whether every append to a text or to bytes copies.
        static ALWAYS: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) fn always_copy(always: bool) {
        ALWAYS.set(always);
    }

    pub(super) fn copies_always() -> bool {
        ALWAYS.get()
    }

    pub(super) fn copied(items: usize) {
        let [copied, cut] = WORK.get();
        WORK.set([copied + items, cut]);
    }

    pub(super) fn cut() {
        let [copied, cut] = WORK.get();
        WORK.set([copied, cut + 1]);
    }

    pub(crate) fn take_work() -> [usize; 2] {
        WORK.replace([0; 2])
    }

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
    fn a_range_is_the_list_of_its_numbers() {
        for (start, len) in [
            (0, 0),
            (7, 0),
            (i64::MIN, 0),
            (3, 1),
            (-2, 5),
            (i64::MAX - 2, 3),
        ] {
            let range = Items::range(start, len, |n| n).unwrap();
            let list: Vec<i64> = (0..len as i64).map(|n| start + n).collect();
            let exact = Items::from(list.clone());
            assert!(range == exact && exact == range && range == range.clone());
            assert!(range.values().eq(list.iter().copied()));
            assert_eq!((range.len(), range.is_empty()), (len, len == 0));
            for from in 0..=len + 1 {
                assert_eq!(range.nth(from), list.get(from).copied());
                for to in 0..=len + 1 {
                    let part = range.part(from..to);
                    assert_eq!(part.is_some(), list.get(from..to).is_some(), "{from}..{to}");
                    assert_eq!(part, exact.part(from..to), "{from}..{to}");
                }
            }
            // Only now is there a list.
            assert_eq!(*range, *list);
        }
        assert_ne!(Items::range(1, 3, |n| n), Items::range(2, 3, |n| n));
        assert_ne!(Items::range(1, 3, |n| n).unwrap(), vec![1, 2, 4].into());
        // Two empty ranges are equal wherever they start.
        assert_eq!(Items::range(1, 0, |n| n), Items::range(2, 0, |n| n));
        assert!(Items::range(i64::MAX, 2, |n| n).is_none());
        let long = Items::range(0, i64::MAX as usize, |n| n).unwrap();
        assert_eq!(long.part(5..long.len()).unwrap().nth(0), Some(5));
    }

    #[test]
    fn a_list_without_its_last_items_shares_until_it_is_too_short() {
        let numbers: Vec<i64> = (0..1000).collect();
        let long = Items::from(numbers.clone());
        let (mut items, mut moves) = (long.clone(), 0);
        for len in (0..1000).rev() {
            let next = items.part(0..len).unwrap();
            moves += usize::from(!shares(&items, &next));
            assert_eq!(*next, numbers[..len]);
            items = next;
        }
        // Halved four times, and then each short list is a copy.
        assert!((64..75).contains(&moves), "{moves}");
        assert_eq!(*long, *numbers);
        // A small part of a long list does not keep all of it.
        assert!(!shares(&long, &long.part(0..499).unwrap()));
        assert!(!shares(&long, &long.part(1..1000).unwrap()));
        assert!(long.part(0..1001).is_none());
    }

    #[test]
    fn an_append_after_a_cut_reuses_only_what_nothing_else_holds() {
        let token = Token::new(());
        let one = |n: i64| std::iter::once((n, token.clone()));
        let numbers = |items: &Items<(i64, Token<()>)>| -> Vec<i64> {
            items.iter().map(|(n, _)| *n).collect()
        };
        let mut items: Items<_> = Vec::new().into();
        for n in 0..100 {
            items = items.append(5, 1, one(n));
        }
        let mut short = items.part(0..98).unwrap();
        assert!(short.is_cut_short(5) && !short.is_cut_short(6) && !items.is_cut_short(5));
        // The whole list is held, so its items stay and the append copies.
        short.cut();
        let copy = short.append(5, 1, one(-1));
        assert!(!shares(&items, &copy));
        assert_eq!(numbers(&items), (0..100).collect::<Vec<_>>());
        assert_eq!(copy.len(), 99);
        drop((items, copy));
        assert_eq!(Token::strong_count(&token), 101);
        short.cut();
        assert_eq!(Token::strong_count(&token), 99);
        let next = short.append(5, 1, one(-2));
        assert!(shares(&short, &next) && !next.is_cut_short(5));
        assert_eq!(numbers(&next)[96..], [96, 97, -2]);
        assert_eq!(numbers(&short)[96..], [96, 97]);
        drop((short, next));
        assert_eq!(Token::strong_count(&token), 1);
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
