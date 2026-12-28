//! The room of a copy. A program that keeps an older table copies it for each
//! change. The copy has the room of its source, so the change moves no rows and
//! hashes no key but its own. A source that lost most of its rows or texts
//! passes on only what growth would have given to what is left.
use super::{
    call, check_index, is_strong, lanes_of,
    rows_v1::{
        Block, Cell, INDEXED, INT, STRING, nc_rows_change_v1, nc_rows_child_v1, nc_rows_copy_v1,
        nc_rows_equal_v1, nc_rows_place_v1, nc_rows_remove_v1, nc_rows_set_child_v1,
        nc_rows_set_text_v1, nc_rows_set_word_v1, nc_rows_swap_v1,
    },
    sequence_i64_v1::accounting,
};
use std::{iter::once, mem::ManuallyDrop};

/// `Map Int Int`, `Map String String` and `Map Int String`.
const WORDS: u64 = INT | INT << 2;
const TEXTS: u64 = STRING | STRING << 2;
const NAMES: u64 = INT | STRING << 2;

/// The descriptor of `Map Int (Map String String)`: the lanes and words of a
/// row, then kind, place and schema of each lane.
static NESTED: [u8; 16] = {
    let head = [2, 0, 3, 0];
    let key = [INT as u8, 0, 0, 0, 0, 0];
    let value = [INDEXED as u8, 1, 0, TEXTS as u8, 0, 0];
    let mut bytes = [0; 16];
    let mut at = 0;
    while at < 16 {
        bytes[at] = match at {
            0..4 => head[at],
            4..10 => key[at - 4],
            _ => value[at - 10],
        };
        at += 1;
    }
    bytes
};

fn nested() -> u64 {
    NESTED.as_ptr() as u64
}

fn owner(schema: u64, [address, count, refused]: [u64; 3]) -> Option<Block> {
    if refused != 0 {
        assert_eq!([address, count], [0, 0]);
        return None;
    }
    Some(unsafe { Block::admit(schema, true, [address, count]) }.unwrap())
}

fn copy(schema: u64, table: [u64; 2]) -> Option<Block> {
    owner(schema, call(nc_rows_copy_v1, &table))
}

/// A new table with one more entry, or without one.
fn changed(schema: u64, table: [u64; 2], key: Cell<'_>, value: Option<Cell<'_>>) -> Option<Block> {
    let mut args = table.to_vec();
    args.push(schema);
    args.extend(lanes_of(key));
    args.extend(value.map_or([0; 3], lanes_of));
    args.push(value.is_some().into());
    owner(schema, call(nc_rows_change_v1, &args))
}

/// The row of a key in a table that nobody else reads, new if it was absent.
fn place(schema: u64, table: Block, key: Cell<'_>) -> (Block, usize) {
    let mut args = ManuallyDrop::new(table).handle().to_vec();
    args.extend([0, 0, schema]);
    args.extend(lanes_of(key));
    let [address, count, row, refused] = call(nc_rows_place_v1, &args);
    assert_eq!(refused, 0);
    (owner(schema, [address, count, 0]).unwrap(), row as usize)
}

fn insert(schema: u64, table: Block, [key, value]: [Cell<'_>; 2]) -> Block {
    let (table, row) = place(schema, table, key);
    let [address, count] = table.handle();
    let [text, bytes, word] = lanes_of(value);
    let at = [address, count, row as u64, 1];
    let stored = if schema == WORDS {
        call(nc_rows_set_word_v1, &[&at[..], &[word]].concat())
    } else {
        // The words of a row, and those before the value. The arena moves if it
        // has to, but the block stays.
        let row = if schema == TEXTS { [4, 2] } else { [3, 1] };
        call(
            nc_rows_set_text_v1,
            &[&at[..], &[text, bytes], &row].concat(),
        )
    };
    assert_eq!(stored, [1]);
    table
}

/// Remove a key from a table that nobody else reads.
fn remove(schema: u64, table: Block, key: Cell<'_>) -> Block {
    let mut args = ManuallyDrop::new(table).handle().to_vec();
    args.extend(lanes_of(key));
    owner(schema, call(nc_rows_remove_v1, &args)).unwrap()
}

/// The entries that a test puts into its tables: words, or texts of this size.
struct Entries {
    schema: u64,
    texts: Vec<[String; 2]>,
}

impl Entries {
    fn new(schema: u64, count: usize, bytes: usize) -> Self {
        let text = |n| ["k", "v"].map(|name| format!("{name}{n:0bytes$}"));
        Self {
            schema,
            texts: (0..count).map(text).collect(),
        }
    }

    fn at(&self, n: usize) -> [Cell<'_>; 2] {
        if self.schema == WORDS {
            return [Cell::Word(n as i64), Cell::Word(-(n as i64))];
        }
        self.texts[n].each_ref().map(|text| Cell::Text(text))
    }

    /// The table of the first entries, made one by one as programs do.
    fn grown(&self, count: usize) -> Block {
        let empty = Block::allocate(self.schema, 0).unwrap();
        (0..count).fold(empty, |table, n| insert(self.schema, table, self.at(n)))
    }

    /// The table has exactly these entries in this order, and finds each.
    fn check(&self, table: &Block, entries: impl Iterator<Item = usize>) {
        let mut count = 0;
        for (row, n) in entries.enumerate() {
            let [key, value] = self.at(n);
            assert_eq!(table.cell(row, 0), Some(key));
            assert_eq!(table.cell(row, 1), Some(value));
            assert_eq!(table.rows().find(key), Some(row));
            count += 1;
        }
        assert_eq!(table.handle()[1], count);
    }
}

/// Rows that moved to a larger block, and keys hashed for an index.
fn work<R>(run: impl FnOnce() -> R) -> (R, [usize; 2]) {
    let before = accounting::rebuilt();
    let result = run();
    let after = accounting::rebuilt();
    (result, [after.0 - before.0, after.1 - before.1])
}

/// Whether an index may have been built again by chance: a new key can find no
/// place near its own, and then the table gets its strong hash. That is rare, but
/// not in tests, and the keys of the fast hash are random.
fn by_chance(before: &Block, after: &Block) -> bool {
    is_strong(before) != is_strong(after)
}

fn allocated<R>(run: impl FnOnce() -> R) -> (R, usize) {
    let before = accounting::traffic().1;
    let result = run();
    (result, accounting::traffic().1 - before)
}

/// Run a test and check that it leaves nothing behind.
fn balanced(test: impl FnOnce()) {
    let (made, freed, live) = accounting::counts();
    test();
    let after = accounting::counts();
    assert_eq!((after.0 - made, after.2), (after.1 - freed, live));
}

#[test]
fn a_change_of_a_copy_moves_no_rows() {
    // Texts within the block, and in an arena of their own.
    for (schema, bytes) in [(WORDS, 0), (TEXTS, 4), (TEXTS, 40)] {
        let all = Entries::new(schema, 1002, bytes);
        // None fills its block, so the source has room.
        for count in [5, 40, 100, 700, 1000] {
            balanced(|| {
                let table = all.grown(count);
                let (next, found) = work(|| {
                    let next = copy(schema, table.handle()).unwrap();
                    insert(schema, next, all.at(count))
                });
                let wrong = found != [0, 1] && !by_chance(&table, &next);
                assert!(found[0] == 0 && !wrong, "{count} entries: {found:?}");
                all.check(&next, 0..=count);
                // The helper that copies and changes at once leaves room for the
                // next change in place.
                let (next, found) = work(|| {
                    let [key, value] = all.at(count);
                    let next = changed(schema, table.handle(), key, Some(value)).unwrap();
                    insert(schema, next, all.at(count + 1))
                });
                let wrong = found != [0, 2] && !by_chance(&table, &next);
                assert!(found[0] == 0 && !wrong, "{count} entries: {found:?}");
                all.check(&next, 0..count + 2);
                // One that removes a key makes a new index, but it has room too.
                let (next, [moved, _]) = work(|| {
                    let next = changed(schema, table.handle(), all.at(1)[0], None).unwrap();
                    insert(schema, next, all.at(count))
                });
                assert_eq!(moved, 0, "{count} entries");
                all.check(&next, once(0).chain(2..=count));
                all.check(&table, 0..count);
            });
        }
    }
}

/// A full table has no room to pass on. The first copy that gets a row makes
/// it. So a program that keeps every version hashes all keys once for each
/// doubling, and not once for each change.
#[test]
fn room_is_made_once_for_each_doubling() {
    let all = Entries::new(TEXTS, 1000, 4);
    for at_once in [false, true] {
        balanced(|| {
            let empty = Block::allocate(TEXTS, 0).unwrap();
            let next = |old: Block, n| {
                let [key, value] = all.at(n);
                if at_once {
                    return changed(TEXTS, old.handle(), key, Some(value)).unwrap();
                }
                insert(TEXTS, copy(TEXTS, old.handle()).unwrap(), [key, value])
            };
            let (last, [moved, hashed]) = work(|| (0..1000).fold(empty, next));
            all.check(&last, 0..1000);
            assert!(moved <= 1023, "{moved}");
            // All of them once more if the table gets its strong hash.
            assert!(hashed <= 4 * 1000, "{hashed}");
        });
    }
    // Only the first of the two rows that a full table gets here needs new room.
    let full = all.grown(128);
    let (next, [moved, _]) = work(|| {
        let [key, value] = all.at(128);
        let next = changed(TEXTS, full.handle(), key, Some(value)).unwrap();
        insert(TEXTS, next, all.at(129))
    });
    all.check(&next, 0..130);
    assert_eq!(moved, 0);
}

/// A table that was large passes on neither its rows, nor its index, nor its
/// arena, however often it is changed while it is held.
#[test]
fn a_shrunk_table_does_not_pass_on_its_size() {
    const LARGE: usize = 2000;
    const LEFT: usize = 10;
    for (schema, bytes) in [(WORDS, 0), (TEXTS, 100)] {
        let all = Entries::new(schema, LARGE, bytes);
        balanced(|| {
            let (_, usual) = {
                let small = all.grown(LEFT);
                allocated(|| copy(schema, small.handle()).unwrap())
            };
            let left = || LARGE - LEFT..LARGE;
            let less = |table, n| remove(schema, table, all.at(n)[0]);
            let shrunk = (0..LARGE - LEFT).fold(all.grown(LARGE), less);
            let (next, bytes) = allocated(|| copy(schema, shrunk.handle()).unwrap());
            all.check(&next, left());
            assert!(bytes <= 3 * usual, "{bytes}, and {usual} if it was small");
            let ((), bytes) = allocated(|| {
                for n in 0..100 {
                    let [key, value] = all.at(n);
                    let more = insert(schema, copy(schema, shrunk.handle()).unwrap(), [key, value]);
                    all.check(&more, left().chain(once(n)));
                    let more = changed(schema, shrunk.handle(), key, Some(value)).unwrap();
                    all.check(&more, left().chain(once(n)));
                    let less = changed(schema, more.handle(), key, None).unwrap();
                    all.check(&less, left());
                }
            });
            assert!(bytes <= 100 * 9 * usual, "{bytes} for 300 of {usual}");
            all.check(&shrunk, left());
        });
    }
}

/// Used bytes of the arena, its size, and the capacity in rows.
fn room(table: &Block) -> [usize; 3] {
    let header = table.handle()[0] as *const u64;
    [2, 3, 4].map(|word| unsafe { header.add(word).read() } as usize)
}

/// A table that only grew passes on all of its room, and one that lost rows at
/// most twice what the rest needs, which is what growth gives.
#[test]
fn a_copy_has_at_most_twice_what_it_needs() {
    const COUNT: usize = 300;
    for bytes in [4, 30] {
        let all = Entries::new(TEXTS, COUNT, bytes);
        for count in [1, 2, 3, 200, COUNT] {
            let table = all.grown(count);
            let next = copy(TEXTS, table.handle()).unwrap();
            let ([used, bytes, capacity], next) = (room(&table), room(&next));
            // An arena within the block has whole words.
            let words = bytes.next_multiple_of(8);
            assert!([bytes, words].contains(&next[1]), "{bytes}, {}", next[1]);
            assert_eq!([next[0], next[2]], [used, capacity], "{count} entries");
        }
        let mut table = all.grown(COUNT);
        let [_, _, before] = room(&table);
        for n in 1..COUNT {
            table = remove(TEXTS, table, all.at(n - 1)[0]);
            let left = COUNT - n;
            assert_eq!(room(&table)[2], before, "no block shrinks in place");
            let next = copy(TEXTS, table.handle()).unwrap();
            let [used, bytes, capacity] = room(&next);
            assert_eq!(capacity, before.min(2 * left).max(4));
            assert!(bytes <= (2 * used).max(64).next_multiple_of(8));
            all.check(&next, n..COUNT);
            check_index(&next, 4);
        }
    }
}

/// An arena in the block doubles with the rows, also if they hold hardly any
/// text. A copy does not pass that on.
#[test]
fn an_arena_without_texts_is_not_passed_on() {
    let entry = |n| [Cell::Word(n), Cell::Text(if n < 3 { "one" } else { "" })];
    let put = |table, n| insert(NAMES, table, entry(n));
    let first = (0..3).fold(Block::allocate(NAMES, 0).unwrap(), put);
    let table = (3..300).fold(copy(NAMES, first.handle()).unwrap(), put);
    let [used, bytes, _] = room(&table);
    assert!(used == 9 && bytes >= 1024, "{used} of {bytes}");
    assert_eq!(room(&copy(NAMES, table.handle()).unwrap())[..2], [used, 64]);
}

/// `Map Int (Map String String)` with this many inner tables, of 1 to 8
/// entries. If `apart`, one of them is large and has its own allocation.
fn outer(all: &Entries, count: usize, apart: bool) -> Block {
    let empty = Block::allocate(nested(), 0).unwrap();
    (0..count).fold(empty, |table, n| {
        let (table, row) = place(nested(), table, Cell::Word(n as i64));
        let [address, rows] = ManuallyDrop::new(table).handle();
        let large = apart && n == 1;
        let inner = all.grown(if large { 90 } else { n % 8 + 1 });
        let at = [address, rows, row as u64, 1];
        if !large {
            let args = [&at[..], &inner.handle()].concat();
            assert_eq!(call(nc_rows_set_child_v1, &args), [1]);
            return owner(nested(), [address, rows, 0]).unwrap();
        }
        let args = [&at[..], &ManuallyDrop::new(inner).handle()].concat();
        let [address, rows, _, left, refused] = call(nc_rows_swap_v1, &args);
        assert_eq!([left, refused], [0, 0]);
        owner(nested(), [address, rows, 0]).unwrap()
    })
}

/// A view of an inner table.
fn inner(table: &Block, row: usize) -> [u64; 2] {
    let [address, count] = table.handle();
    let [child, items, present] = call(nc_rows_child_v1, &[address, count, row as u64, 1]);
    assert_eq!(present, 1);
    [child, items]
}

#[test]
fn copies_of_tables_with_tables_have_room() {
    const COUNT: usize = 50;
    let all = Entries::new(TEXTS, 100, 4);
    for apart in [false, true] {
        balanced(|| {
            let table = outer(&all, COUNT, apart);
            let same = |a: &Block, b: &Block| {
                call(nc_rows_equal_v1, &[a.handle(), b.handle()].concat()) == [1]
            };
            let (next, [moved, hashed]) = work(|| {
                let next = copy(nested(), table.handle()).unwrap();
                assert!(same(&table, &next));
                place(nested(), next, Cell::Word(-1)).0
            });
            assert_eq!(moved, 0);
            // Rows that hold collections apart are copied one by one, and get a
            // new index, with those of the inner tables.
            let chance = by_chance(&table, &next);
            assert!(chance || (hashed == 1) != apart, "{hashed}");
            assert_eq!(next.handle()[1], COUNT as u64 + 1);
            assert!(same(&table, &outer(&all, COUNT, apart)));

            // An inner table that leaves the arena has no room at first, and
            // its source stays as it was.
            for row in (0..COUNT).filter(|&row| !apart || row != 1) {
                let len = row % 8 + 1;
                let view = inner(&table, row);
                let [key, value] = all.at(99);
                let next = insert(TEXTS, copy(TEXTS, view).unwrap(), [key, value]);
                all.check(&next, (0..len).chain(once(99)));
                let next = changed(TEXTS, view, key, Some(value)).unwrap();
                let next = insert(TEXTS, next, all.at(98));
                all.check(&next, (0..len).chain([99, 98]));
                let less = changed(TEXTS, view, all.at(0)[0], None);
                all.check(&less.unwrap(), 1..len);
                all.check(&copy(TEXTS, inner(&table, row)).unwrap(), 0..len);
            }
        });
    }
}

/// Refuse each allocation of a copy in turn. It gives nothing, leaves nothing
/// behind, and the source is as it was.
#[test]
fn a_refused_copy_with_room_changes_nothing() {
    let words = Entries::new(WORDS, 101, 0);
    // An arena in the block, and one of its own.
    let [short, long] = [4, 60].map(|bytes| Entries::new(TEXTS, 101, bytes));
    type Operation<'a> = &'a dyn Fn(u64, [u64; 2], [Cell<'_>; 3]) -> Option<Block>;
    let operations: [Operation<'_>; 3] = [
        &|schema, table, _| copy(schema, table),
        &|schema, table, [_, key, value]| changed(schema, table, key, Some(value)),
        &|schema, table, [key, ..]| changed(schema, table, key, None),
    ];
    let refuse = |schema, table: [u64; 2], cells: [Cell<'_>; 3], check: &dyn Fn()| {
        let mut most = 0;
        for operation in operations {
            if schema == nested() && !std::ptr::eq(operation, operations[0]) {
                continue;
            }
            balanced(|| {
                let before = accounting::counts().0;
                drop(operation(schema, table, cells).unwrap());
                let count = accounting::counts().0 - before;
                most = most.max(count);
                for allowed in 0..count {
                    accounting::deny_after(allowed);
                    let refused = operation(schema, table, cells).is_none();
                    accounting::deny_after(usize::MAX);
                    assert!(refused, "{allowed} of {count}");
                    check();
                }
            });
        }
        most
    };
    for (all, blocks) in [(&words, 1), (&short, 1), (&long, 2)] {
        // With room, and full.
        for count in [5, 8, 20, 100] {
            let table = all.grown(count);
            let ([gone, _], [key, value]) = (all.at(2), all.at(100));
            let check = || all.check(&table, 0..count);
            let most = refuse(all.schema, table.handle(), [gone, key, value], &check);
            assert!(most <= 2 && (count != 100 || most >= blocks), "{most}");
        }
    }
    for apart in [false, true] {
        let table = outer(&short, 20, apart);
        let cells = [Cell::Word(0); 3];
        let check = || {
            for row in (0..20).filter(|&row| !apart || row != 1) {
                let view = copy(TEXTS, inner(&table, row)).unwrap();
                short.check(&view, 0..row % 8 + 1);
            }
        };
        refuse(nested(), table.handle(), cells, &check);
    }
}
