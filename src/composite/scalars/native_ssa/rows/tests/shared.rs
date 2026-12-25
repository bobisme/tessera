//! Boxes and shared collections: the only storage with several owners. Every
//! test ends with as many live bytes as it began with.
use super::{
    call, draw,
    rows_v1::{self as rows, *},
    sequence_i64_v1::{accounting as blocks, nc_seq_i64_release_v1},
};
use std::{ptr::null_mut, sync::LazyLock};

type Handle = [u64; 2];
const EMPTY: Handle = [0, 0];

const NODE: usize = 0;
const NODES: usize = 1;
const TABLE: usize = 2;
const MIXED: usize = 3;
const GROUPS: usize = 4;
const VALUES: usize = 5;
const PARTS: usize = 6;
/// Two rows of MIXED with one key: from a join, and from a left join.
const JOINED: usize = 7;
const JOINED_LEFT: usize = 8;
/// No entry: a word span, and a sequence of texts.
const WORDS: usize = 9;
const TEXTS: usize = 10;

/// The flags and lanes of each type, a lane with its kind and child.
const TYPES: [(u64, &[(u64, usize)]); 9] = [
    // Node(tag, text, next, kids, words)
    (
        COUNTED | BOXED,
        &[
            (INT, 0),
            (STRING, 0),
            (BOX, NODE),
            (SHARED, NODES),
            (SPAN, WORDS),
        ],
    ),
    (COUNTED, &[(BOX, NODE)]),
    // Map String (Seq Node)
    (COUNTED, &[(STRING, 0), (SHARED, NODES)]),
    (
        COUNTED,
        &[
            (INT, 0),
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
        ],
    ),
    // MIXED by its first lane
    (COUNTED, &[(INT, 0), (SHARED, VALUES)]),
    (
        COUNTED,
        &[
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
        ],
    ),
    (COUNTED, &[(SHARED, NODES)]),
    (
        COUNTED,
        &[
            (INT, 0),
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
        ],
    ),
    (
        COUNTED,
        &[
            (INT, 0),
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
            (INT, 0),
            (STRING, 0),
            (SHARED, NODES),
            (BOX, NODE),
            (SHARED_INDEXED, TABLE),
            (SEQUENCE, TEXTS),
        ],
    ),
];

/// The descriptor of all types and the place of each.
static DESCRIPTOR: LazyLock<(Vec<u8>, Vec<u64>)> = LazyLock::new(|| {
    let mut places = Vec::new();
    let mut size = 0;
    for (_, lanes) in TYPES {
        places.push(size);
        size += 4 + lanes.len() as u64 * 6;
    }
    let mut bytes = Vec::new();
    let mut push = |value: u64, groups: u32| {
        assert_eq!(value >> (7 * groups), 0);
        bytes.extend((0..groups).map(|at| (value >> (7 * at)) as u8 & 127));
    };
    for (&(flags, lanes), &start) in TYPES.iter().zip(&places) {
        let width = |kind| if kind == INT { 1 } else { 2 };
        push(lanes.len() as u64, 2);
        push(lanes.iter().map(|&(kind, _)| width(kind)).sum(), 2);
        let mut at = 0;
        for (index, &(kind, child)) in lanes.iter().enumerate() {
            push(if index == 0 { kind | flags } else { kind }, 1);
            push(at, 2);
            let child = match child {
                WORDS => 0,
                TEXTS => STRING,
                _ if kind == INT || kind == STRING => 0,
                child => (1 << 20) + places[child] - start,
            };
            push(child, 3);
            at += width(kind);
        }
    }
    (bytes, places)
});

/// The descriptor words that helpers take for a type.
fn typed(ty: usize) -> [u64; 3] {
    let (bytes, places) = &*DESCRIPTOR;
    [bytes.as_ptr() as u64, bytes.len() as u64, places[ty]]
}

fn make(ty: usize, count: u64) -> Option<Handle> {
    let [a, b, entry] = typed(ty);
    published(call(nc_rows_make_v1, &[count, a, b, entry]))
}

fn published([address, count, refused]: [u64; 3]) -> Option<Handle> {
    if refused != 0 {
        assert_eq!([address, count], EMPTY);
        return None;
    }
    Some([address, count])
}

fn release(handle: Handle) {
    let none = unsafe { nc_rows_release_v1(handle.as_ptr(), null_mut(), null_mut()) };
    assert_eq!(none, 0);
}

fn copy(handle: Handle) -> Option<Handle> {
    published(call(nc_rows_copy_v1, &handle))
}

fn child([address, count]: Handle, row: usize, lane: usize) -> Handle {
    let [address, count, present] =
        call(nc_rows_child_v1, &[address, count, row as u64, lane as u64]);
    assert_eq!(present, 1);
    [address, count]
}

fn set_child([a, n]: Handle, row: usize, lane: usize, [b, m]: Handle) -> bool {
    let [stored] = call(nc_rows_set_child_v1, &[a, n, row as u64, lane as u64, b, m]);
    stored != 0
}

fn set_word([a, n]: Handle, row: usize, lane: usize, word: u64) {
    let [stored] = call(nc_rows_set_word_v1, &[a, n, row as u64, lane as u64, word]);
    assert_eq!(stored, 1);
}

/// The block, the previous value and whether that was refused.
fn swap([a, n]: Handle, row: usize, lane: usize, [b, m]: Handle) -> (Handle, Handle, bool) {
    let [a, n, b, m, refused] = call(nc_rows_swap_v1, &[a, n, row as u64, lane as u64, b, m]);
    ([a, n], [b, m], refused != 0)
}

fn grow([a, n]: Handle, ty: usize, added: u64) -> (Handle, bool) {
    let [d, bytes, entry] = typed(ty);
    let [a, n, refused] = call(nc_rows_grow_v1, &[a, n, d, bytes, entry, added]);
    ([a, n], refused != 0)
}

fn allow() {
    blocks::deny_after(usize::MAX);
}

/// Run a test and check that it leaves nothing behind and frees nothing twice.
fn balanced<R>(test: impl FnOnce() -> R) -> R {
    let (allocations, frees, live) = blocks::counts();
    let result = test();
    let after = blocks::counts();
    assert_eq!(after.0 - allocations, after.1 - frees, "live blocks");
    assert_eq!(after.2, live, "live bytes");
    result
}

/// `Node(tag, "", next, [], [])`, which adds an owner to `next`.
fn node(tag: u64, next: Handle) -> Option<Handle> {
    let block = make(NODE, 1)?;
    set_word(block, 0, 0, tag);
    assert!(set_child(block, 0, 2, next));
    Some(block)
}

/// A list of this depth, made from its end.
fn chain(depth: u64) -> Handle {
    let mut last = EMPTY;
    for tag in 0..depth {
        let next = node(tag, last).unwrap();
        release(last);
        last = next;
    }
    last
}

fn nodes(all: &[Handle]) -> Option<Handle> {
    let block = make(NODES, all.len() as u64)?;
    for (row, &node) in all.iter().enumerate() {
        assert!(set_child(block, row, 0, node));
    }
    Some(block)
}

fn tags(sequence: Handle) -> Vec<u64> {
    (0..sequence[1] as usize)
        .map(|row| match child(sequence, row, 0) {
            EMPTY => u64::MAX,
            [address, count] => call::<2>(nc_rows_word_v1, &[address, count, 0, 0])[0],
        })
        .collect()
}

/// Run on 1 MiB, the stack of a task. The first one has more.
fn with_task_stack(test: fn()) {
    let thread = std::thread::Builder::new().stack_size(1 << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

#[test]
fn deep_values_end_and_compare_without_stack() {
    fn test() {
        balanced(|| {
            let [a, b] = [chain(1_000_000), chain(1_000_000)];
            assert_eq!(alike(a, b, false), Some(true));
            // Only the last value differs.
            let mut end = a;
            for _ in 1..1_000_000 {
                end = child(end, 0, 2);
            }
            set_word(end, 0, 0, 7);
            assert_eq!(alike(a, b, false), Some(false));
            release(a);
            release(b);
        });
    }
    with_task_stack(test);
}

#[test]
fn wide_values_end_and_compare_without_stack() {
    fn test() {
        balanced(|| {
            let wide = |leaf: Option<Handle>| {
                let all = make(NODES, 1_000_000).unwrap();
                for row in 0..1_000_000 {
                    let node = leaf.unwrap_or_else(|| node(row as u64, EMPTY).unwrap());
                    assert!(set_child(all, row, 0, node));
                    if leaf.is_none() {
                        release(node);
                    }
                }
                all
            };
            let [a, b] = [wide(None), wide(None)];
            assert_eq!(alike(a, b, false), Some(true));
            release(a);
            release(b);
            // A million owners of one block.
            let leaf = node(3, EMPTY).unwrap();
            let all = wide(Some(leaf));
            release(all);
            assert_eq!(call::<2>(nc_rows_word_v1, &[leaf[0], 1, 0, 0]), [3, 1]);
            release(leaf);
        });
    }
    with_task_stack(test);
}

/// The invariant that updates in place rely on: outside a lane, a collection
/// has one owner. So a stored view is a copy, and its source can change.
#[test]
fn a_stored_view_is_a_copy_of_one_level() {
    balanced(|| {
        let leaf = node(1, EMPTY).unwrap();
        let other = node(2, EMPTY).unwrap();
        let kids = nodes(&[leaf, leaf]).unwrap();
        let parent = node(9, EMPTY).unwrap();
        assert!(set_child(parent, 0, 3, kids));
        let stored = child(parent, 0, 3);
        assert_ne!(stored[0], kids[0]);
        // What the rows hold is shared.
        assert_eq!(child(stored, 0, 0), child(kids, 0, 0));
        let (kids, taken, refused) = swap(kids, 0, 0, other);
        assert!(!refused);
        let (kids, refused) = grow(kids, NODES, 5);
        assert!(!refused);
        assert_eq!(tags(kids)[..3], [2, 1, u64::MAX]);
        assert_eq!(tags(child(parent, 0, 3)), [1, 1]);
        // Two parents share the lane, because both copies go from lane to lane.
        let both = nodes(&[parent, parent]).unwrap();
        let again = copy(both).unwrap();
        assert_eq!(child(both, 0, 0), child(again, 1, 0));
        for owner in [taken, kids, parent, leaf, both, again] {
            release(owner);
        }
    });
}

/// `Seq (Seq Node)` with two rows from one lane.
fn parts(kids: Handle) -> [Handle; 2] {
    let first = make(PARTS, 1).unwrap();
    assert!(set_child(first, 0, 0, kids));
    [first, copy(first).unwrap()]
}

#[test]
fn a_swap_copies_what_another_lane_has() {
    balanced(|| {
        let [a, b] = [1, 2].map(|tag| node(tag, EMPTY).unwrap());
        let kids = nodes(&[a, b]).unwrap();
        let [first, second] = parts(kids);
        let shared = child(first, 0, 0);
        assert_eq!(shared, child(second, 0, 0));

        // A refused copy leaves both owners as they were.
        blocks::deny_next();
        let (first, back, refused) = swap(first, 0, 0, kids);
        assert!(refused);
        assert_eq!([back, child(first, 0, 0)], [kids, shared]);

        let (first, taken, refused) = swap(first, 0, 0, EMPTY);
        assert!(!refused);
        assert_ne!(taken, shared);
        // The one who took it changes it, and the other owner reads its own.
        let (taken, node, refused) = swap(taken, 0, 0, EMPTY);
        assert!(!refused);
        assert_eq!(tags(taken), [u64::MAX, 2]);
        assert_eq!(tags(child(second, 0, 0)), [1, 2]);

        // Now that lane is the only one, so its block moves out.
        let before = blocks::counts().0;
        let (second, last, refused) = swap(second, 0, 0, EMPTY);
        assert!(!refused);
        assert_eq!((last, blocks::counts().0), (shared, before));
        assert_eq!(tags(last), [1, 2]);
        for owner in [first, second, taken, node, last, kids, a, b] {
            release(owner);
        }
    });
}

/// A copy adds its owners after its last allocation, so a refused one leaves
/// none behind: `balanced` would find their blocks.
#[test]
fn a_refused_copy_adds_no_owner() {
    balanced(|| {
        let leaf = node(1, EMPTY).unwrap();
        let kids = nodes(&[leaf, leaf]).unwrap();
        // Too long for the block itself, so a copy has two allocations.
        let text = "x".repeat(3000);
        let named = |count: u64| {
            let all = make(TABLE, count).unwrap();
            for row in 0..count {
                let (at, bytes) = (text.as_ptr() as u64, text.len() as u64);
                let args = [all[0], all[1], row, 0, at, bytes, 4, 0];
                assert_eq!(call::<1>(nc_rows_set_text_v1, &args), [1]);
                // An empty lane has no block, and gets no owner.
                if row != 1 {
                    assert!(set_child(all, row as usize, 1, kids));
                }
            }
            all
        };
        let all = named(3);
        let slice = |[a, n]: Handle| published(call(nc_rows_slice_v1, &[a, n, 0, 2]));
        let extended = |[a, n]: Handle| {
            let [a, n] = copy([a, n]).unwrap();
            let [a, n, refused] = call(nc_rows_extend_v1, &[a, n, all[0], all[1]]);
            // The first part stays with its owner.
            if refused != 0 {
                release([a, n]);
                return None;
            }
            Some([a, n])
        };
        type Operation<'a> = &'a dyn Fn(Handle) -> Option<Handle>;
        let operations: [(Operation<'_>, bool); 3] =
            [(&copy, false), (&slice, false), (&extended, true)];
        for (operation, copies) in operations {
            let made = |before: (usize, usize, usize)| blocks::counts().0 - before.0;
            let before = blocks::counts();
            let done = operation(all).unwrap();
            assert_eq!(
                done[1],
                if copies {
                    6
                } else if done[1] == 2 {
                    2
                } else {
                    3
                }
            );
            let count = made(before);
            release(done);
            assert!(count >= 2, "{count}");
            // The copy that `extended` starts from is not refused.
            for allowed in if copies { 2 } else { 0 }..count {
                blocks::deny_after(allowed);
                assert_eq!(operation(all), None, "{allowed} of {count}");
                allow();
            }
        }
        for owner in [leaf, kids, all] {
            release(owner);
        }
    });
}

/// A box never changes, so its copy is another owner and cannot be refused.
#[test]
fn a_copied_box_is_the_same_block() {
    balanced(|| {
        let list = chain(3);
        let before = blocks::counts();
        blocks::deny_next();
        let again = copy(list);
        allow();
        assert_eq!((again, blocks::counts()), (Some(list), before));
        release(list);
        assert_eq!(call::<2>(nc_rows_word_v1, &[list[0], 1, 0, 0]), [2, 1]);
        release(list);
    });
}

/// `Node(tag, "", next, [last], [])`, so that what is left of each node has to
/// be kept.
fn first_chain(depth: u64, end: u64) -> Handle {
    let kid = node(50, EMPTY).unwrap();
    let mut last = node(end, EMPTY).unwrap();
    for tag in 0..depth {
        let next = node(tag, last).unwrap();
        let kids = nodes(&[kid]).unwrap();
        assert!(set_child(next, 0, 3, kids));
        release(kids);
        release(last);
        last = next;
    }
    release(kid);
    last
}

/// Equal keys have equal hashes wherever they lie, and a refusal is no hash.
#[test]
fn hashes_follow_the_value_at_any_depth() {
    balanced(|| {
        let mut seen = std::collections::BTreeSet::new();
        for depth in [1, 2, 15, 16, 17, 18, 40, 1000] {
            let [a, b] = [first_chain(depth, 99), first_chain(depth, 99)];
            let all = nodes(&[a, b, a]).unwrap();
            let found = hashes(all, 1).unwrap();
            assert!(found.iter().all(|hash| *hash == found[0]), "{depth}");
            assert!(seen.insert(found[0]), "{depth}");
            // The last value alone changes both.
            let other = first_chain(depth, 98);
            let last = nodes(&[other]).unwrap();
            let changed = hashes(last, 1).unwrap()[0];
            assert!(
                changed[0] != found[0][0] && changed[1] != found[0][1],
                "{depth}"
            );
            blocks::deny_next();
            assert_eq!(hashes(all, 1).is_none(), depth > 16, "{depth}");
            allow();
            for owner in [a, b, all, other, last] {
                release(owner);
            }
        }
    });
}

/// Sequences below the limit differ in length alone.
#[test]
fn a_deep_prefix_is_not_equal() {
    balanced(|| {
        for depth in [1, 15, 16, 17, 30] {
            let kid = node(1, EMPTY).unwrap();
            let deep = |kids: usize| {
                let mut last = node(2, EMPTY).unwrap();
                let all = nodes(&vec![kid; kids]).unwrap();
                assert!(set_child(last, 0, 3, all));
                release(all);
                for tag in 0..depth {
                    let next = node(tag, last).unwrap();
                    release(last);
                    last = next;
                }
                last
            };
            let [a, b, c] = [2, 3, 2].map(deep);
            assert_eq!(alike(a, b, false), Some(false), "{depth}");
            assert_eq!(alike(b, a, false), Some(false), "{depth}");
            assert_eq!(alike(a, c, false), Some(true), "{depth}");
            for owner in [kid, a, b, c] {
                release(owner);
            }
        }
    });
}

/// A test whose time would double with each level fails instead of going on.
fn within_a_minute(test: fn()) {
    let (done, wait) = std::sync::mpsc::channel();
    let test = std::thread::spawn(move || {
        test();
        done.send(()).unwrap();
    });
    let result = wait.recv_timeout(std::time::Duration::from_secs(60));
    assert_ne!(
        result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout),
        "still comparing"
    );
    test.join().unwrap();
}

/// Each level holds the level below three times.
fn doubled(depth: u64, end: u64) -> Handle {
    let mut last = node(end, EMPTY).unwrap();
    for tag in 0..depth {
        let next = node(tag, last).unwrap();
        let kids = nodes(&[last, last]).unwrap();
        assert!(set_child(next, 0, 3, kids));
        release(kids);
        release(last);
        last = next;
    }
    last
}

/// On one side both children of a node are one block, and on the other they are
/// two blocks that share theirs. So a pair that is met again can have one block
/// with a single owner.
#[test]
fn either_block_of_a_pair_may_be_shared() {
    fn test() {
        balanced(|| {
            let tree = |end: u64, one: bool| {
                let mut last = node(end, EMPTY).unwrap();
                for tag in 0..60 {
                    let left = node(tag, last).unwrap();
                    let right = if one { left } else { node(tag, last).unwrap() };
                    let pair = nodes(&[left, right]).unwrap();
                    let next = node(tag, EMPTY).unwrap();
                    assert!(set_child(next, 0, 3, pair));
                    release(pair);
                    if !one {
                        release(right);
                    }
                    release(left);
                    release(last);
                    last = next;
                }
                last
            };
            let [one, two, other] = [(0, true), (0, false), (1, false)].map(|(e, o)| tree(e, o));
            for (a, b, same) in [(one, two, true), (two, one, true), (one, other, false)] {
                assert_eq!(alike(a, b, false), Some(same));
            }
            for owner in [one, two, other] {
                release(owner);
            }
        });
    }
    within_a_minute(test);
}

/// A difference is found wherever it is, and a comparison knows nothing of the
/// last one, whose blocks are gone.
#[test]
fn shared_parts_are_entered_once() {
    fn test() {
        balanced(|| {
            for depth in [3, 14, 15, 16, 17, 60, 1000] {
                for _ in 0..5 {
                    let [a, b, c] = [0, 0, 1].map(|end| doubled(depth, end));
                    let before = walks_entered();
                    assert_eq!(alike(a, b, false), Some(true));
                    // Four lanes lead from each level to the next, and nothing
                    // is forgotten when the set grows. The lanes of the outer row
                    // have a set each.
                    let looked = walks_entered() - before;
                    assert!(looked <= 8 * depth as usize, "{depth}: {looked}");
                    assert_eq!(alike(a, c, false), Some(false));
                    assert_eq!(alike(b, a, false), Some(true));
                    release(c);
                    let c = doubled(depth, 2);
                    assert_eq!(alike(b, c, false), Some(false));
                    for owner in [a, b, c] {
                        release(owner);
                    }
                }
            }
        });
    }
    within_a_minute(test);
}

/// The pairs are only an aid: without memory for them the answer is the same.
/// Values whose blocks have one owner each never ask for any.
#[test]
fn entered_pairs_need_no_memory() {
    balanced(|| {
        let [a, b, c] = [0, 0, 1].map(|end| doubled(9, end));
        FORGETFUL.set(true);
        assert_eq!(alike(a, b, false), Some(true));
        assert_eq!(alike(a, c, false), Some(false));
        FORGETFUL.set(false);
        for owner in [a, b, c] {
            release(owner);
        }
        let [a, b] = [chain(12), chain(12)];
        let before = walks_entered();
        assert_eq!(alike(a, b, false), Some(true));
        assert_eq!(walks_entered(), before);
        let [c, d] = [doubled(9, 0), doubled(9, 0)];
        assert_eq!(alike(c, d, false), Some(true));
        assert!(walks_entered() > before);
        for owner in [a, b, c, d] {
            release(owner);
        }
    });
}

#[test]
fn refused_equality_is_not_an_answer() {
    balanced(|| {
        let [a, b] = [chain(3), chain(3)];
        let [many, others] = [a, b].map(|node| nodes(&[node; 9]).unwrap());
        // This depth needs no memory.
        blocks::deny_next();
        assert_eq!(alike(many, others, false), Some(true));
        allow();
        for owner in [a, b, many, others] {
            release(owner);
        }
        let [a, b] = [first_chain(30, 99), first_chain(30, 99)];
        let [many, others] = [a, b].map(|node| nodes(&[node; 9]).unwrap());
        blocks::deny_next();
        assert_eq!(alike(many, others, false), None);
        blocks::deny_next();
        // One block is equal to itself without a look at it.
        assert_eq!(alike(many, many, false), Some(true));
        allow();
        assert_eq!(alike(many, others, false), Some(true));
        for owner in [a, b, many, others] {
            release(owner);
        }
    });
}

/// A value as the language has it.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Word(u64),
    Text(String),
    Rows(Vec<Vec<Value>>),
}

impl Value {
    fn size(&self) -> usize {
        match self {
            Self::Rows(rows) => 1 + rows.iter().flatten().map(Self::size).sum::<usize>(),
            _ => 1,
        }
    }
}

/// Read a whole collection, and check the index of every table in it.
fn read(handle: Handle, table: bool) -> Vec<Vec<Value>> {
    let view = unsafe { rows::Rows::read(handle[0], handle[1]) };
    let text = |[address, bytes]: Handle| {
        if bytes == 0 {
            return String::new();
        }
        let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, bytes as usize) };
        String::from_utf8(bytes.to_vec()).unwrap()
    };
    let row = |row| {
        if table {
            let found = view.find(view.cell(row, 0).unwrap());
            assert_eq!(found, Some(row));
        }
        let lanes = view.lanes(row).map(|(kind, words)| match kind {
            INT => Value::Word(words[0]),
            STRING => Value::Text(text(words)),
            SPAN => {
                let words =
                    (0..words[1]).map(|at| unsafe { *(words[0] as *const u64).add(at as usize) });
                Value::Rows(words.map(|word| vec![Value::Word(word)]).collect())
            }
            _ => Value::Rows(read(words, kind == SHARED_INDEXED)),
        });
        lanes.collect()
    };
    (0..handle[1] as usize).map(row).collect()
}

struct Owner {
    ty: usize,
    handle: Handle,
    value: Vec<Vec<Value>>,
}

#[derive(Default)]
struct Pool {
    owners: Vec<Owner>,
    state: u64,
    refusals: usize,
    /// Joins and left joins with rows in the result.
    joined: [usize; 2],
}

impl Pool {
    fn draw(&mut self, below: usize) -> usize {
        draw(&mut self.state, below)
    }

    fn add(&mut self, ty: usize, handle: Option<Handle>, value: Vec<Vec<Value>>) {
        match handle {
            Some(handle) => self.owners.push(Owner { ty, handle, value }),
            None => self.refusals += 1,
        }
    }

    fn pick(&mut self, ty: usize) -> Option<usize> {
        let found: Vec<_> = (0..self.owners.len())
            .filter(|&at| self.owners[at].ty == ty)
            .collect();
        (!found.is_empty()).then(|| found[self.draw(found.len())])
    }

    fn take(&mut self, ty: usize) -> Option<Owner> {
        self.pick(ty).map(|at| self.owners.swap_remove(at))
    }

    /// A view of this type, of an owner or of a lane at any depth.
    fn view(&mut self, ty: usize) -> (Handle, Vec<Vec<Value>>) {
        fn visit(
            ty: usize,
            handle: Handle,
            value: &[Vec<Value>],
            found: &mut impl FnMut(usize, Handle, &[Vec<Value>]),
        ) {
            found(ty, handle, value);
            for (row, values) in value.iter().enumerate() {
                for (lane, (&(kind, child_ty), value)) in TYPES[ty].1.iter().zip(values).enumerate()
                {
                    if let Value::Rows(value) = value
                        && matches!(kind, BOX | SHARED | SHARED_INDEXED)
                    {
                        visit(child_ty, child(handle, row, lane), value, found);
                    }
                }
            }
        }
        let mut all = vec![(EMPTY, Vec::new())];
        for owner in &self.owners {
            visit(
                owner.ty,
                owner.handle,
                &owner.value,
                &mut |found, handle, value| {
                    if found == ty {
                        all.push((handle, value.to_vec()));
                    }
                },
            );
        }
        let at = self.draw(all.len());
        all.swap_remove(at)
    }

    /// Fill a zeroed row with new values and views. Returns its value, or
    /// nothing if that was refused.
    fn fill(&mut self, ty: usize, handle: Handle, row: usize) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        for (lane, &(kind, child)) in TYPES[ty].1.iter().enumerate() {
            let value = match kind {
                INT => {
                    let word = self.draw(4) as u64;
                    set_word(handle, row, lane, word);
                    Value::Word(word)
                }
                STRING => {
                    let text = "é".repeat([0, 1, 9, 700][self.draw(4)]);
                    let words = if text.is_empty() {
                        EMPTY
                    } else {
                        [text.as_ptr() as u64, text.len() as u64]
                    };
                    let at: usize = TYPES[ty].1[..lane]
                        .iter()
                        .map(|&(kind, _)| if kind == INT { 1 } else { 2 })
                        .sum();
                    let width: usize = TYPES[ty]
                        .1
                        .iter()
                        .map(|&(kind, _)| if kind == INT { 1 } else { 2 })
                        .sum();
                    let args = [
                        handle[0],
                        handle[1],
                        row as u64,
                        lane as u64,
                        words[0],
                        words[1],
                        width as u64,
                        at as u64,
                    ];
                    if call::<1>(nc_rows_set_text_v1, &args) == [0] {
                        return None;
                    }
                    Value::Text(text)
                }
                SPAN => {
                    let words: Vec<u64> = (0..self.draw(4) as u64).collect();
                    let span = if words.is_empty() {
                        EMPTY
                    } else {
                        [words.as_ptr() as u64, words.len() as u64]
                    };
                    if !set_child(handle, row, lane, span) {
                        return None;
                    }
                    Value::Rows(words.iter().map(|&word| vec![Value::Word(word)]).collect())
                }
                SEQUENCE => Value::Rows(Vec::new()),
                _ => {
                    let (view, value) = self.view(child);
                    if !set_child(handle, row, lane, view) {
                        return None;
                    }
                    Value::Rows(value)
                }
            };
            values.push(value);
        }
        Some(values)
    }

    fn step(&mut self) {
        let sequence = [NODES, MIXED, PARTS, VALUES][self.draw(4)];
        match self.draw(16) {
            0 | 1 => {
                let Some(handle) = make(NODE, 1) else {
                    self.refusals += 1;
                    return;
                };
                match self.fill(NODE, handle, 0) {
                    Some(row) => self.add(NODE, Some(handle), vec![row]),
                    None => {
                        self.refusals += 1;
                        release(handle);
                    }
                }
            }
            2 => {
                let ty = self.draw(TYPES.len());
                if let Some(at) = self.pick(ty) {
                    let (handle, value) = (self.owners[at].handle, self.owners[at].value.clone());
                    self.add(ty, copy(handle), value);
                }
            }
            3..=5 => {
                let mut owner = self.take(sequence).unwrap_or(Owner {
                    ty: sequence,
                    handle: EMPTY,
                    value: Vec::new(),
                });
                let (handle, refused) = grow(owner.handle, sequence, 1);
                owner.handle = handle;
                if refused {
                    self.refusals += 1;
                    self.owners.push(owner);
                    return;
                }
                let row = owner.value.len();
                match self.fill(sequence, handle, row) {
                    Some(values) => {
                        owner.value.push(values);
                        self.owners.push(owner);
                    }
                    None => {
                        self.refusals += 1;
                        release(handle);
                    }
                }
            }
            6 | 7 => self.swap(),
            8 => {
                // Set a lane that has a value, perhaps to one that it owns.
                let Some(mut owner) = self.take(MIXED) else {
                    return;
                };
                let row = self.draw(owner.value.len().max(1));
                let lane = 2 + self.draw(3);
                if row < owner.value.len() {
                    self.owners.push(owner);
                    let (view, value) = self.view(TYPES[MIXED].1[lane].1);
                    owner = self.owners.pop().unwrap();
                    if set_child(owner.handle, row, lane, view) {
                        owner.value[row][lane] = Value::Rows(value);
                    } else {
                        self.refusals += 1;
                    }
                }
                self.owners.push(owner);
            }
            9 => {
                let Some(at) = self.pick(sequence) else {
                    return;
                };
                let ([address, count], mut value) =
                    (self.owners[at].handle, self.owners[at].value.clone());
                let result = match self.draw(3) {
                    0 => {
                        let start = self.draw(count as usize + 1);
                        value.drain(..start);
                        call(nc_rows_slice_v1, &[address, count, start as u64, count])
                    }
                    1 => {
                        let mask: Vec<u64> = (0..count).map(|_| self.draw(2) as u64).collect();
                        let mut keep = mask.iter();
                        value.retain(|_| *keep.next().unwrap() == 1);
                        call(
                            nc_rows_filter_v1,
                            &[address, count, mask.as_ptr() as u64, count],
                        )
                    }
                    _ => {
                        let order: Vec<u64> = (0..count * 2)
                            .map(|_| self.draw(count as usize) as u64)
                            .collect();
                        value = order
                            .iter()
                            .map(|&row| value[row as usize].clone())
                            .collect();
                        call(
                            nc_rows_pick_v1,
                            &[address, count, order.as_ptr() as u64, order.len() as u64],
                        )
                    }
                };
                self.add(sequence, published(result), value);
            }
            10 => {
                let Some(mut owner) = self.take(sequence) else {
                    return;
                };
                let (view, value) = self.view(sequence);
                let [a, n] = owner.handle;
                let [a, n, refused] = call(nc_rows_extend_v1, &[a, n, view[0], view[1]]);
                owner.handle = [a, n];
                if refused == 0 {
                    owner.value.extend(value);
                } else {
                    self.refusals += 1;
                }
                let count = owner.value.len() as u64;
                let order: Vec<u64> = (0..count).rev().collect();
                let [a, n, refused] =
                    call(nc_rows_reorder_v1, &[a, n, order.as_ptr() as u64, count]);
                owner.handle = [a, n];
                if refused == 0 {
                    owner.value.reverse();
                }
                self.owners.push(owner);
            }
            11 | 12 => self.change_table(),
            13 => self.group_or_flatten(),
            14 => self.join(),
            _ => {
                if !self.owners.is_empty() {
                    let at = self.draw(self.owners.len());
                    release(self.owners.swap_remove(at).handle);
                }
            }
        }
    }

    fn swap(&mut self) {
        let (ty, lane) = [
            (NODES, 0),
            (PARTS, 0),
            (TABLE, 1),
            (MIXED, 2),
            (MIXED, 3),
            (MIXED, 4),
        ][self.draw(6)];
        let Some(mut owner) = self.take(ty) else {
            return;
        };
        if owner.value.is_empty() {
            return self.owners.push(owner);
        }
        let row = self.draw(owner.value.len());
        let child = TYPES[ty].1[lane].1;
        let mut given = self.take(child).unwrap_or(Owner {
            ty: child,
            handle: EMPTY,
            value: Vec::new(),
        });
        // Its entries as a sequence, which has no index.
        if child == TABLE && self.draw(2) == 0 {
            let [address, count] = given.handle;
            let Some(entries) = published(call(nc_rows_slice_v1, &[address, count, 0, count]))
            else {
                self.refusals += 1;
                self.owners.extend([owner, given]);
                return;
            };
            release(given.handle);
            given.handle = entries;
        }
        let entries = given.handle;
        let (handle, taken, refused) = swap(owner.handle, row, lane, given.handle);
        owner.handle = handle;
        given.handle = taken;
        if refused {
            self.refusals += 1;
            // Entries are no table, which the pool could not know.
            if child == TABLE {
                assert_eq!(taken, entries);
                release(taken);
                return self.owners.push(owner);
            }
        } else {
            let Value::Rows(present) = &mut owner.value[row][lane] else {
                unreachable!()
            };
            std::mem::swap(present, &mut given.value);
        }
        self.owners.extend([owner, given]);
    }

    fn change_table(&mut self) {
        let mut owner = self.take(TABLE).unwrap_or(Owner {
            ty: TABLE,
            handle: EMPTY,
            value: Vec::new(),
        });
        let key = ["a", "b", "cc", "ddd"][self.draw(4)];
        let known = owner
            .value
            .iter()
            .position(|row| row[0] == Value::Text(key.into()));
        let [a, n] = owner.handle;
        let [k0, k1] = [key.as_ptr() as u64, key.len() as u64];
        if self.draw(3) == 0 {
            let [a, n, refused] = call(nc_rows_remove_v1, &[a, n, k0, k1, 0]);
            owner.handle = [a, n];
            if let Some(row) = known {
                owner.value.remove(row);
            }
            self.refusals += refused as usize;
            return self.owners.push(owner);
        }
        let [d, bytes, entry] = typed(TABLE);
        let [a, n, row, refused] = call(nc_rows_place_v1, &[a, n, d, bytes, entry, k0, k1, 0]);
        owner.handle = [a, n];
        if refused != 0 {
            self.refusals += 1;
            return self.owners.push(owner);
        }
        if known.is_none() {
            owner
                .value
                .push(vec![Value::Text(key.into()), Value::Rows(Vec::new())]);
        }
        assert_eq!(row as usize, known.unwrap_or(owner.value.len() - 1));
        self.owners.push(owner);
        let (view, value) = self.view(NODES);
        let owner = self.owners.last_mut().unwrap();
        if set_child(owner.handle, row as usize, 1, view) {
            owner.value[row as usize][1] = Value::Rows(value);
        } else {
            self.refusals += 1;
        }
    }

    fn join(&mut self) {
        let (Some(left), Some(right)) = (self.pick(MIXED), self.pick(MIXED)) else {
            return;
        };
        let optional = self.draw(2) == 1;
        let ty = if optional { JOINED_LEFT } else { JOINED };
        let (left, right) = (&self.owners[left], &self.owners[right]);
        let mut value = Vec::new();
        for row in &left.value {
            let found = right.value.iter().filter(|other| other[0] == row[0]);
            let before = value.len();
            for other in found {
                let tag = optional.then_some(Value::Word(1));
                let all = row.iter().cloned().chain(tag);
                value.push(all.chain(other[1..].iter().cloned()).collect());
            }
            if optional && value.len() == before {
                let mut all = [
                    row.clone(),
                    vec![Value::Word(0), Value::Text(String::new())],
                ];
                all[1].resize(6, Value::Rows(Vec::new()));
                value.push(all.concat());
            }
        }
        let ([a, n], [b, m]) = (left.handle, right.handle);
        let [d, bytes, entry] = typed(ty);
        let args = [a, n, b, m, d, bytes, entry, optional.into()];
        let result = published(call(nc_rows_match_v1, &args));
        self.joined[usize::from(optional)] += usize::from(result.is_some() && !value.is_empty());
        self.add(ty, result, value);
    }

    fn group_or_flatten(&mut self) {
        if let Some(at) = self.pick(PARTS) {
            let value = self.owners[at].value.iter().flatten();
            let value = value.flat_map(|part| match part {
                Value::Rows(rows) => rows.clone(),
                _ => unreachable!(),
            });
            let (value, handle) = (value.collect(), self.owners[at].handle);
            self.add(NODES, published(call(nc_rows_flatten_v1, &handle)), value);
        }
        if let Some(at) = self.pick(MIXED) {
            let mut value: Vec<Vec<Value>> = Vec::new();
            for row in &self.owners[at].value {
                let group = match value.iter().position(|group| group[0] == row[0]) {
                    Some(group) => group,
                    None => {
                        value.push(vec![row[0].clone(), Value::Rows(Vec::new())]);
                        value.len() - 1
                    }
                };
                let Value::Rows(rows) = &mut value[group][1] else {
                    unreachable!()
                };
                rows.push(row[1..].to_vec());
            }
            let [a, n] = self.owners[at].handle;
            let [d, bytes, entry] = typed(GROUPS);
            let result = call(nc_rows_group_v1, &[a, n, d, bytes, entry]);
            self.add(GROUPS, published(result), value);
        }
    }
}

/// Every helper that copies, moves or updates rows with shared lanes, against
/// plain values that share nothing. An owner that changes another shows, as all
/// are read after every step.
#[test]
fn shared_storage_is_never_visible() {
    let (mut refusals, mut compared, mut joined) = (0, [0, 0], [0, 0]);
    for seed in 0..60 {
        balanced(|| {
            let mut pool = Pool {
                state: seed,
                ..Pool::default()
            };
            for step in 0..150 {
                if pool.draw(3) == 0 {
                    let allowed = pool.draw(6);
                    blocks::deny_after(allowed);
                }
                pool.step();
                allow();
                let mut large = Vec::new();
                for (at, owner) in pool.owners.iter().enumerate() {
                    let found = read(owner.handle, matches!(owner.ty, TABLE | GROUPS));
                    assert!(
                        found == owner.value,
                        "seed {seed} step {step} type {}",
                        owner.ty
                    );
                    if owner.value.iter().flatten().map(Value::size).sum::<usize>() > 400 {
                        large.push(at);
                    }
                }
                for at in large.into_iter().rev() {
                    release(pool.owners.swap_remove(at).handle);
                }
                while pool.owners.len() > 14 {
                    let at = pool.draw(pool.owners.len());
                    release(pool.owners.swap_remove(at).handle);
                }
                for a in &pool.owners {
                    for b in pool
                        .owners
                        .iter()
                        .filter(|b| a.ty == b.ty && a.ty != TABLE && a.ty != MIXED)
                    {
                        // Tables inside compare by key, unlike their rows here.
                        if a.ty != NODE && a.ty != NODES && a.ty != PARTS {
                            continue;
                        }
                        let same = alike(a.handle, b.handle, false);
                        assert_eq!(same, Some(a.value == b.value));
                        compared[usize::from(a.value == b.value && a.handle != b.handle)] += 1;
                    }
                }
            }
            refusals += pool.refusals;
            joined = [0, 1].map(|at| joined[at] + pool.joined[at]);
            for owner in pool.owners {
                release(owner.handle);
            }
        });
    }
    assert!(
        refusals > 200 && compared.iter().all(|&n| n > 200) && joined.iter().all(|&n| n > 50),
        "{refusals} {compared:?} {joined:?}"
    );
}

/// Blocks without shared lanes have the layout they had.
#[test]
fn other_blocks_have_no_count() {
    balanced(|| {
        for (ty, extra) in [(NODE, 1), (NODES, 1)] {
            let live = blocks::counts().2;
            let block = make(ty, 1).unwrap();
            let width: usize = TYPES[ty]
                .1
                .iter()
                .map(|&(kind, _)| if kind == INT { 1 } else { 2 })
                .sum();
            assert_eq!(blocks::counts().2 - live, (6 + width + extra) * 8);
            release(block);
        }
        // One text lane, and the same through a descriptor.
        static LAYOUT: [u8; 10] = [1, 0, 2, 0, STRING as u8, 0, 0, 0, 0, 0];
        for schema in [STRING, LAYOUT.as_ptr() as u64] {
            let live = blocks::counts().2;
            let [address, count, refused] = call(nc_rows_alloc_v1, &[5, schema]);
            assert_eq!(refused, 0);
            assert_eq!(blocks::counts().2 - live, (6 + 5 * 2) * 8);
            assert_eq!(unsafe { *(address as *const u64) }, schema);
            release([address, count]);
        }
        let words = [1, 2];
        let mut span = [0; 3];
        let args = [words.as_ptr() as u64, 2];
        unsafe {
            super::sequence_i64_v1::nc_seq_i64_copy_v1(args.as_ptr(), span.as_mut_ptr(), null_mut())
        };
        unsafe { nc_seq_i64_release_v1(span.as_ptr(), null_mut(), null_mut()) };
    });
}
