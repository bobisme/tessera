use super::runtime::Nominal;
use crate::shared::Arc;
use std::{
    collections::{HashMap, hash_map::RandomState},
    hash::BuildHasher,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

pub(super) const FREQUENCY_OVERFLOW: &str = "frequency count overflow";

pub(super) fn increment_frequency(count: &mut i64) -> Result<(), &'static str> {
    *count = count.checked_add(1).ok_or(FREQUENCY_OVERFLOW)?;
    Ok(())
}

/// Immutable exact key identity. Ordering is used only when explicitly sorting.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Key {
    Int(crate::integer::Integer),
    Bool(bool),
    Rune(char),
    String(Arc<str>),
    Bytes(Arc<[u8]>),
    Tuple(Vec<Key>),
    Record(Vec<(Arc<str>, Key)>),
    Seq(Vec<Key>),
    Variant(Nominal, Arc<str>, Vec<Key>),
}

/// Entries in the order of their insertion.
///
/// A table starts flat: a hash index over a list. Copying that for each update
/// is quadratic when something still holds the older table, for example the arm
/// of a `match` that may refuse the update. So a flat table is copied once, and
/// the next copy in the same line is a tree. Tables that are trees share all
/// but the path to the entry that changed, so any older one can be kept.
#[derive(Debug)]
pub(crate) struct Table<V>(Form<V>);

#[derive(Debug)]
enum Form<V> {
    Flat(Flat<V>),
    Tree(Tree<V>),
}

#[derive(Debug)]
struct Flat<V> {
    /// Only for lookup. Iteration always follows `entries`.
    positions: HashMap<Arc<Key>, usize>,
    entries: Vec<(Arc<Key>, V)>,
    /// This is a copy, or was copied.
    copied: AtomicBool,
    /// The same entries, made for the first copy that is a tree.
    tree: OnceLock<Tree<V>>,
}

/// Copying a table of fewer entries costs about as much as a path in a tree.
/// Tests of whole programs use small tables, and should meet trees too.
const SMALL: usize = if cfg!(test) { 4 } else { 64 };

impl<V> Flat<V> {
    fn new(positions: HashMap<Arc<Key>, usize>, entries: Vec<(Arc<Key>, V)>, copied: bool) -> Self {
        Self {
            positions,
            entries,
            copied: AtomicBool::new(copied),
            tree: OnceLock::new(),
        }
    }
}

impl<V> Default for Table<V> {
    fn default() -> Self {
        Self(Form::Flat(Flat::new(HashMap::new(), Vec::new(), false)))
    }
}

impl<V: Clone> Clone for Table<V> {
    fn clone(&self) -> Self {
        Self(match &self.0 {
            Form::Tree(tree) => Form::Tree(tree.clone()),
            Form::Flat(flat) => {
                if flat.entries.len() >= SMALL && flat.copied.swap(true, Relaxed) {
                    let tree = || Tree::new(flat.entries.iter().cloned());
                    Form::Tree(flat.tree.get_or_init(tree).clone())
                } else {
                    #[cfg(test)]
                    copies::add(flat.entries.len());
                    let (positions, entries) = (flat.positions.clone(), flat.entries.clone());
                    Form::Flat(Flat::new(positions, entries, true))
                }
            }
        })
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
        match &self.0 {
            Form::Flat(flat) => flat.entries.len(),
            Form::Tree(tree) => tree.live,
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&Key, &V)> {
        let (flat, tree) = match &self.0 {
            Form::Flat(flat) => (flat.entries.as_slice(), None),
            Form::Tree(tree) => (&[][..], Some(tree)),
        };
        flat.iter()
            .chain(tree.into_iter().flat_map(Tree::entries))
            .map(|(key, value)| (key.as_ref(), value))
    }

    pub(super) fn sorted(&self) -> Vec<(&Key, &V)> {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_unstable_by_key(|(key, _)| *key);
        entries
    }

    pub(super) fn get(&self, key: &Key) -> Option<&V> {
        match &self.0 {
            Form::Flat(flat) => flat.positions.get(key).map(|&i| &flat.entries[i].1),
            Form::Tree(tree) => {
                let at = tree.find(tree.hasher.hash_one(key), key)?;
                tree.entries.get(at).as_ref().map(|(_, value)| value)
            }
        }
    }
}

impl<V: Clone> Table<V> {
    pub(super) fn map_values<U>(self, mut transform: impl FnMut(V) -> U) -> Table<U> {
        let (positions, entries) = match self.0 {
            Form::Flat(flat) => (flat.positions, flat.entries),
            Form::Tree(tree) => {
                let entries: Vec<_> = tree.entries().cloned().collect();
                let keys = entries.iter().enumerate();
                (
                    keys.map(|(i, (key, _))| (key.clone(), i)).collect(),
                    entries,
                )
            }
        };
        let entries = entries.into_iter();
        let entries = entries.map(|(key, value)| (key, transform(value)));
        Table(Form::Flat(Flat::new(positions, entries.collect(), false)))
    }

    /// The form to change. A flat table with a tree goes on as that tree, so
    /// that the tree is not made again for the next copy.
    fn form(&mut self) -> &mut Form<V> {
        if let Form::Flat(flat) = &mut self.0
            && let Some(tree) = flat.tree.take()
        {
            self.0 = Form::Tree(tree);
        }
        &mut self.0
    }

    pub(super) fn get_or_insert(&mut self, key: Key, value: V) -> &mut V {
        match self.form() {
            Form::Flat(flat) => {
                let key = Arc::new(key);
                let position = flat
                    .positions
                    .entry(key.clone())
                    .or_insert(flat.entries.len());
                if *position == flat.entries.len() {
                    flat.entries.push((key, value));
                }
                &mut flat.entries[*position].1
            }
            Form::Tree(tree) => {
                let hash = tree.hasher.hash_one(&key);
                let at = match tree.find(hash, &key) {
                    Some(at) => at,
                    None => tree.push(hash, (Arc::new(key), value)),
                };
                tree.value(at)
            }
        }
    }

    pub(super) fn insert(&mut self, key: Key, value: V) {
        let place = match self.form() {
            Form::Flat(flat) => match flat.positions.get(&key) {
                Some(&i) => Some(&mut flat.entries[i].1),
                None => None,
            },
            Form::Tree(tree) => {
                let hash = tree.hasher.hash_one(&key);
                match tree.find(hash, &key) {
                    Some(at) => Some(tree.value(at)),
                    None => {
                        tree.push(hash, (Arc::new(key), value));
                        return;
                    }
                }
            }
        };
        match place {
            Some(place) => *place = value,
            None => {
                self.get_or_insert(key, value);
            }
        }
    }

    pub(super) fn remove(&mut self, key: &Key) {
        match self.form() {
            Form::Flat(flat) => {
                if let Some(i) = flat.positions.remove(key) {
                    flat.entries.remove(i);
                    for (key, _) in &flat.entries[i..] {
                        *flat.positions.get_mut(key).expect("indexed entry") -= 1;
                    }
                }
            }
            Form::Tree(tree) => tree.remove(key),
        }
    }
}

/// Entries by position, and an index of positions by the hash of the key.
/// Cloning it copies two references. A change copies the nodes on its path
/// that something else holds too.
#[derive(Clone, Debug)]
struct Tree<V> {
    hasher: RandomState,
    index: Arc<Node>,
    /// A removed entry leaves None, so the others keep their positions.
    entries: Tiers<Option<(Arc<Key>, V)>>,
    live: usize,
}

impl<V> Tree<V> {
    fn entries(&self) -> impl Iterator<Item = &(Arc<Key>, V)> {
        self.entries.iter().flatten()
    }

    fn find(&self, hash: u64, key: &Key) -> Option<usize> {
        let found = self.index.find(hash).iter().find(|(other, at)| {
            *other == hash
                && matches!(self.entries.get(*at), Some((held, _)) if held.as_ref() == key)
        });
        found.map(|&(_, at)| at)
    }
}

impl<V: Clone> Tree<V> {
    fn new(entries: impl Iterator<Item = (Arc<Key>, V)>) -> Self {
        let mut tree = Self {
            hasher: RandomState::new(),
            index: Arc::new(Node::Leaf(Vec::new())),
            entries: Tiers::default(),
            live: 0,
        };
        for entry in entries {
            #[cfg(test)]
            copies::add(1);
            tree.push(tree.hasher.hash_one(&entry.0), entry);
        }
        tree
    }

    fn value(&mut self, at: usize) -> &mut V {
        let entry = self.entries.get_mut(at).as_mut();
        &mut entry.expect("indexed entry").1
    }

    /// Add an entry whose key is absent.
    fn push(&mut self, hash: u64, entry: (Arc<Key>, V)) -> usize {
        let at = self.entries.len;
        Node::add(&mut self.index, 0, (hash, at));
        self.entries.push(Some(entry));
        self.live += 1;
        at
    }

    fn remove(&mut self, key: &Key) {
        let hash = self.hasher.hash_one(key);
        let Some(at) = self.find(hash, key) else {
            return;
        };
        Node::remove(&mut self.index, (hash, at));
        *self.entries.get_mut(at) = None;
        self.live -= 1;
        if self.entries.len > 2 * self.live + SMALL {
            *self = Self::new(self.entries().cloned());
        }
    }
}

const BITS: u32 = 4;
const WIDTH: usize = 1 << BITS;

/// The hashes and positions of keys, split by the next bits of the hash.
#[derive(Clone, Debug)]
enum Node {
    Leaf(Vec<(u64, usize)>),
    /// One node for each value of the bits.
    Branch(Vec<Arc<Node>>),
}

impl Node {
    fn child(hash: u64, shift: u32) -> usize {
        (hash >> shift) as usize % WIDTH
    }

    /// The leaf where this hash belongs.
    fn find(&self, hash: u64) -> &[(u64, usize)] {
        let (mut node, mut shift) = (self, 0);
        loop {
            match node {
                Self::Leaf(items) => return items,
                Self::Branch(nodes) => node = &nodes[Self::child(hash, shift)],
            }
            shift += BITS;
        }
    }

    fn add(node: &mut Arc<Self>, shift: u32, item: (u64, usize)) {
        let node = Arc::make_mut(node);
        if let Self::Leaf(items) = node {
            // Equal hashes have no bits left to split by.
            if items.len() < WIDTH || shift >= u64::BITS {
                items.push(item);
                return;
            }
            let mut split = vec![Vec::new(); WIDTH];
            for item in items.drain(..) {
                split[Self::child(item.0, shift)].push(item);
            }
            let leaf = |items| Arc::new(Self::Leaf(items));
            *node = Self::Branch(split.into_iter().map(leaf).collect());
        }
        if let Self::Branch(nodes) = node {
            Self::add(&mut nodes[Self::child(item.0, shift)], shift + BITS, item);
        }
    }

    fn remove(mut node: &mut Arc<Self>, item: (u64, usize)) {
        let mut shift = 0;
        loop {
            match Arc::make_mut(node) {
                Self::Leaf(items) => return items.retain(|other| *other != item),
                Self::Branch(nodes) => node = &mut nodes[Self::child(item.0, shift)],
            }
            shift += BITS;
        }
    }
}

/// A list in pieces of `WIDTH` items, below as many tiers as it needs.
#[derive(Clone, Debug)]
struct Tiers<T> {
    len: usize,
    /// How far to shift a position for the first step from the root.
    shift: u32,
    root: Arc<Piece<T>>,
}

#[derive(Debug)]
enum Piece<T> {
    Items(Vec<T>),
    Pieces(Vec<Arc<Piece<T>>>),
}

impl<T: Clone> Clone for Piece<T> {
    /// With room, since a copy is often made to add an item.
    fn clone(&self) -> Self {
        fn roomy<T: Clone>(items: &[T]) -> Vec<T> {
            let mut copy = Vec::with_capacity(WIDTH);
            copy.extend_from_slice(items);
            copy
        }
        match self {
            Self::Items(items) => Self::Items(roomy(items)),
            Self::Pieces(pieces) => Self::Pieces(roomy(pieces)),
        }
    }
}

impl<T> Default for Tiers<T> {
    fn default() -> Self {
        Self {
            len: 0,
            shift: 0,
            root: Arc::new(Piece::Items(Vec::new())),
        }
    }
}

impl<T> Tiers<T> {
    /// The items that share a piece with this position.
    fn piece(&self, at: usize) -> &[T] {
        let (mut piece, mut shift) = (&self.root, self.shift);
        loop {
            match piece.as_ref() {
                Piece::Items(items) => return items,
                Piece::Pieces(pieces) => piece = &pieces[(at >> shift) % WIDTH],
            }
            shift -= BITS;
        }
    }

    fn get(&self, at: usize) -> &T {
        &self.piece(at)[at % WIDTH]
    }

    fn iter(&self) -> impl Iterator<Item = &T> {
        (0..self.len)
            .step_by(WIDTH)
            .flat_map(|at| self.piece(at).iter())
    }
}

impl<T: Clone> Tiers<T> {
    fn get_mut(&mut self, at: usize) -> &mut T {
        let (mut piece, mut shift) = (&mut self.root, self.shift);
        loop {
            match Arc::make_mut(piece) {
                Piece::Items(items) => return &mut items[at % WIDTH],
                Piece::Pieces(pieces) => piece = &mut pieces[(at >> shift) % WIDTH],
            }
            shift -= BITS;
        }
    }

    fn push(&mut self, item: T) {
        let at = self.len;
        if at >> self.shift == WIDTH {
            self.root = Arc::new(Piece::Pieces(vec![self.root.clone()]));
            self.shift += BITS;
        }
        self.len += 1;
        let (mut piece, mut shift) = (&mut self.root, self.shift);
        loop {
            match Arc::make_mut(piece) {
                Piece::Items(items) => return items.push(item),
                Piece::Pieces(pieces) => {
                    let next = (at >> shift) % WIDTH;
                    shift -= BITS;
                    if next == pieces.len() {
                        pieces.push(Arc::new(if shift == 0 {
                            Piece::Items(Vec::new())
                        } else {
                            Piece::Pieces(Vec::new())
                        }));
                    }
                    piece = &mut pieces[next];
                }
            }
        }
    }
}

/// Counts the entries that this thread copied with a whole table.
#[cfg(test)]
pub(crate) mod copies {
    use std::cell::Cell;

    thread_local!(static COPIED: Cell<usize> = const { Cell::new(0) });

    pub(super) fn add(entries: usize) {
        COPIED.with(|copied| copied.set(copied.get() + entries));
    }

    pub(crate) fn take() -> usize {
        COPIED.with(|copied| copied.replace(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(value: i64) -> Key {
        Key::Int(value.into())
    }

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
        left.insert(int(7), "seven");
        left.insert(int(1), "one");
        right.insert(int(1), "one");
        right.insert(int(7), "seven");
        assert_eq!(left, right);
        assert!(!left.iter().eq(right.iter()));
        assert_eq!(left.sorted(), right.sorted());
        left.insert(int(7), "changed");
        assert_ne!(left, right);
        assert_eq!(left.iter().next(), Some((&int(7), &"changed")));
        left.remove(&int(7));
        left.insert(int(7), "seven");
        assert_eq!(left, right);
        assert!(left.iter().eq(right.iter()));
    }

    /// Random changes to a line of tables, with older ones kept and changed
    /// again. A list of pairs says what each must hold, in order.
    #[test]
    fn kept_tables_hold_their_own_entries_in_order() {
        type Model = Vec<(i64, i64)>;
        fn check(table: &Table<i64>, model: &Model, keys: i64) {
            assert_eq!(table.len(), model.len());
            let held = table.iter().map(|(key, value)| match key {
                Key::Int(key) => (key.word_or_error().unwrap(), *value),
                _ => unreachable!(),
            });
            assert!(held.eq(model.iter().copied()));
            for key in 0..keys {
                let value = model.iter().find(|(k, _)| *k == key).map(|(_, v)| v);
                assert_eq!(table.get(&int(key)), value);
            }
        }
        let mut seed = 1_u64;
        let mut below = |n: i64| {
            seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (seed >> 33) as i64 % n
        };
        let mut trees = 0;
        let rounds = if cfg!(miri) { 2 } else { 24 };
        for round in 0..rounds {
            let keys = [40, 90, 600, 1500][round % 4];
            let mut line: Vec<(Arc<Table<i64>>, Model)> = vec![Default::default()];
            for step in 0..keys * 2 {
                let back = match below(12) {
                    recent @ 0..3 => recent as usize % line.len(),
                    _ => 0,
                };
                let from = line.len() - 1 - back;
                // Sometimes nothing else holds the table.
                let (mut table, mut model) = if below(3) == 0 {
                    line.remove(from)
                } else {
                    line[from].clone()
                };
                let key = below(keys);
                let place = model.iter().position(|(k, _)| *k == key);
                let changed = Arc::make_mut(&mut table);
                match below(if round % 3 == 0 { 3 } else { 9 }) {
                    0 => {
                        changed.remove(&int(key));
                        place.map(|at| model.remove(at));
                    }
                    1 => {
                        *changed.get_or_insert(int(key), 0) += 1;
                        match place {
                            Some(at) => model[at].1 += 1,
                            None => model.push((key, 1)),
                        }
                    }
                    _ => {
                        changed.insert(int(key), step);
                        match place {
                            Some(at) => model[at].1 = step,
                            None => model.push((key, step)),
                        }
                    }
                }
                line.push((table, model));
                if line.len() > 6 {
                    line.remove(below(4) as usize);
                }
            }
            for (table, model) in &line {
                check(table, model, keys);
                trees += usize::from(matches!(table.0, Form::Tree(_)));
                let doubled = table.as_ref().clone().map_values(|x| x * 2);
                let model = model.iter().map(|&(k, v)| (k, v * 2)).collect();
                check(&doubled, &model, keys);
            }
            for pair in line.windows(2) {
                let [a, b] = [&pair[0].1, &pair[1].1];
                let same = a.len() == b.len() && a.iter().all(|entry| b.contains(entry));
                assert_eq!(pair[0].0 == pair[1].0, same);
            }
        }
        assert!(trees > rounds, "{trees}");
    }

    #[test]
    fn equal_hashes_share_a_leaf() {
        let mut index = Arc::new(Node::Leaf(Vec::new()));
        for at in 0..100 {
            Node::add(&mut index, 0, (7, at));
        }
        assert_eq!(index.find(7).len(), 100);
        Node::remove(&mut index, (7, 50));
        assert!(!index.find(7).contains(&(7, 50)));
        assert_eq!(index.find(7).len(), 99);
    }

    #[test]
    fn keeping_every_older_table_copies_few_entries() {
        copies::take();
        let count = if cfg!(miri) { 200 } else { 5000 };
        let mut line = vec![Arc::new(Table::default())];
        for i in 0..count {
            let mut next = line[line.len() - 1].clone();
            Arc::make_mut(&mut next).insert(int(i), i);
            line.push(next);
        }
        assert!(line.iter().enumerate().all(|(i, table)| table.len() == i));
        // Copies of small tables, and one tree.
        let copied = copies::take();
        assert!(copied < 2500, "{copied}");
        // A table that changes between its copies becomes a tree only once.
        let mut table = Table::default();
        for i in 0..1000 {
            table.insert(int(i), i);
        }
        for i in 0..1000 {
            let mut other = table.clone();
            other.insert(int(-1), i);
            table.insert(int(i), -i);
            assert_eq!((other.len(), table.len()), (1001, 1000));
        }
        assert_eq!(copies::take(), 2000);
    }
}
