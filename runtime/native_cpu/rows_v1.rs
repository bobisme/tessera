//! Private ABI for every table, and for sequences with String or Rune fields:
//! `buffer<rows>`.
//!
//! A value is two words, `(block address, row count)`. An empty collection is
//! `(0, 0)` and owns nothing. A block is one owner of two allocations: four
//! header words `[schema, arena, arena length, arena capacity]` followed by
//! `count` rows of cells, and the UTF-8 arena that only the header reaches.
//! An Int or Rune cell is one word; a String cell is a byte offset and a byte
//! length in the arena, so rows hold no pointers. Zeroed cells are 0 or "".
//!
//! A table's block ends with its hash index: `slots` words, a power of two of
//! at least twice the rows, each zero or a row number plus one, found by
//! linear probing. The index is part of the block, so it has the same owner
//! and the same single allocation. It never affects order: rows keep theirs.
//! Keys come from callers, so they are hashed with SipHash under a random key
//! chosen once per process. Colliding keys cannot be prepared in advance; if
//! keys did collide, a lookup would still be exact and visit each row once.
//!
//! The collection owns copies of its bytes. Readers borrow them, writers copy
//! them in. Every allocation is fallible, and a refusal returns the empty
//! handle or leaves the written block valid, so the ordinary release of the
//! owner always suffices. Every helper returns transport status zero.
use super::{sequence_i64_v1, utf8_v1};
use std::{
    alloc, fmt,
    hash::{BuildHasher, RandomState},
    mem::ManuallyDrop,
    ptr, slice, str,
    sync::OnceLock,
};

#[cfg(test)]
use super::sequence_i64_v1::accounting;

const HEADER: usize = 4;
/// Schema bit of a block that ends with an index. Every table has one; a
/// sequence that views the rows of a table may.
const TABLE: u64 = 1 << 4;
const INT: u64 = 1;
pub(super) const RUNE: u64 = 2;
pub(super) const STRING: u64 = 3;

/// `key | value << 2` over field kinds; a zero value kind means one field.
fn kinds(schema: u64) -> [u64; 2] {
    [schema & 3, schema >> 2 & 3]
}

fn cell_width(kind: u64) -> usize {
    match kind {
        0 => 0,
        STRING => 2,
        _ => 1,
    }
}

fn row_width(schema: u64) -> usize {
    kinds(schema).map(cell_width).iter().sum()
}

/// At most half the slots are used, so a probe always meets a free one.
fn slots(count: usize) -> Option<usize> {
    if count == 0 {
        return Some(0);
    }
    count.checked_mul(2)?.checked_next_power_of_two()
}

/// Words of the rows and of the index in a block of `count` rows.
fn extents(schema: u64, count: usize) -> Option<[usize; 2]> {
    let index = if schema & TABLE == 0 {
        0
    } else {
        slots(count)?
    };
    Some([count.checked_mul(row_width(schema))?, index])
}

/// Words of a whole block.
fn block_words(schema: u64, count: usize) -> Option<usize> {
    let [rows, index] = extents(schema, count)?;
    rows.checked_add(index)?.checked_add(HEADER)
}

fn hash(key: Cell<'_>) -> u64 {
    static KEY: OnceLock<RandomState> = OnceLock::new();
    KEY.get_or_init(RandomState::new).hash_one(key)
}

/// The row that holds a key with this hash, or else the slot to put it in.
pub(super) fn probe(
    index: &[u64],
    hash: u64,
    same: impl Fn(usize) -> bool,
) -> Result<usize, usize> {
    let mask = index.len().wrapping_sub(1);
    let mut at = hash as usize & mask;
    for _ in 0..index.len() {
        match index[at] {
            0 => return Err(at),
            row if same(row as usize - 1) => return Ok(row as usize - 1),
            _ => at = (at + 1) & mask,
        }
    }
    Err(at)
}

/// One exact field value. Equality, hashing and order within a field kind are
/// those of the interpreter's `Key`: signed integers, scalar values (which
/// are nonnegative) and UTF-8 bytes. A field never mixes kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Cell<'a> {
    Word(i64),
    Text(&'a str),
}

const NONE: Cell<'static> = Cell::Word(0);

impl Cell<'_> {
    fn bytes(self) -> usize {
        match self {
            Self::Word(_) => 0,
            Self::Text(text) => text.len(),
        }
    }
}

type Row<'a> = [Cell<'a>; 2];

/// A borrowed collection.
#[derive(Clone, Copy)]
pub(super) struct Rows<'a> {
    schema: u64,
    len: usize,
    cells: &'a [u64],
    index: &'a [u64],
    arena: &'a [u8],
}

impl<'a> Rows<'a> {
    /// The private caller admits the block; generated code only forwards
    /// handles that these helpers or the launcher produced.
    unsafe fn read(address: u64, count: u64) -> Self {
        if count == 0 {
            return Self {
                schema: 0,
                len: 0,
                cells: &[],
                index: &[],
                arena: &[],
            };
        }
        let block = address as *const u64;
        let [schema, arena, used, _] = unsafe { block.cast::<[u64; HEADER]>().read() };
        let len = count as usize;
        let [words, index] = extents(schema, len).expect("runtime-owned extent");
        let cells = unsafe { block.add(HEADER) };
        Self {
            schema,
            len,
            cells: unsafe { slice::from_raw_parts(cells, words) },
            index: unsafe { slice::from_raw_parts(cells.add(words), index) },
            arena: if used == 0 {
                &[]
            } else {
                unsafe { slice::from_raw_parts(arena as *const u8, used as usize) }
            },
        }
    }

    /// The field, or `None` outside the rows, the schema or the arena.
    fn cell(self, row: usize, field: usize) -> Option<Cell<'a>> {
        if row >= self.len || field > 1 {
            return None;
        }
        let kinds = kinds(self.schema);
        let at = row * row_width(self.schema)
            + kinds[..field].iter().map(|&k| cell_width(k)).sum::<usize>();
        match *kinds.get(field)? {
            0 => None,
            STRING => {
                let start = self.cells[at] as usize;
                let bytes = self
                    .arena
                    .get(start..start.checked_add(self.cells[at + 1] as usize)?)?;
                // Only complete strings enter an arena, each at its own range.
                Some(Cell::Text(unsafe { str::from_utf8_unchecked(bytes) }))
            }
            _ => Some(Cell::Word(self.cells[at] as i64)),
        }
    }

    fn row(self, row: usize) -> Row<'a> {
        [0, 1].map(|field| self.cell(row, field).unwrap_or(NONE))
    }

    fn rows(self) -> impl Iterator<Item = Row<'a>> + Clone {
        (0..self.len).map(move |row| self.row(row))
    }

    /// The row of this key in a table.
    fn find(self, key: Cell<'_>) -> Option<usize> {
        probe(self.index, hash(key), |row| self.cell(row, 0) == Some(key)).ok()
    }
}

/// An owned block. Dropping it releases both allocations.
pub(super) struct Block([u64; 2]);

impl Drop for Block {
    fn drop(&mut self) {
        unsafe { nc_rows_release_v1(self.0.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
    }
}

fn denied() -> bool {
    #[cfg(test)]
    return accounting::deny();
    #[cfg(not(test))]
    false
}

#[allow(dead_code)] // The launcher and the private fixtures use different parts.
impl Block {
    fn allocate(schema: u64, count: usize) -> Option<Self> {
        if count == 0 {
            return Some(Self([0, 0]));
        }
        let words = block_words(schema, count)?;
        let layout = alloc::Layout::array::<u64>(words).ok()?;
        let block = if denied() {
            ptr::null_mut()
        } else {
            unsafe { alloc::alloc_zeroed(layout) }.cast::<u64>()
        };
        if block.is_null() {
            return None;
        }
        #[cfg(test)]
        accounting::acquire(layout.size());
        unsafe { block.write(schema) };
        Some(Self([block as u64, count as u64]))
    }

    /// Take a published handle, unless its words cannot describe one with
    /// this schema. A table must carry its index; a sequence may. A rejected
    /// handle is not released.
    pub(super) unsafe fn admit(schema: u64, table: bool, handle: [u64; 2]) -> Option<Self> {
        let [address, count] = handle;
        if count == 0 {
            return (address == 0).then(|| Self(handle));
        }
        if address == 0 || address % 8 != 0 {
            return None;
        }
        // Bound the plain rows before reading the header that extends them.
        let fits = |schema| {
            let words = block_words(schema, usize::try_from(count).ok()?)?;
            let bytes = alloc::Layout::array::<u64>(words).ok()?.size();
            address.checked_add(bytes as u64)
        };
        fits(schema)?;
        let [found, arena, used, capacity] = unsafe { (address as *const [u64; HEADER]).read() };
        let valid = (found == schema | TABLE || found == schema && !table)
            && fits(found).is_some()
            && used <= capacity
            && capacity <= isize::MAX as u64
            && (arena == 0) == (capacity == 0);
        // Lazy: a rejected handle must not become an owner that drops.
        valid.then(|| Self(handle))
    }

    pub(super) fn handle(&self) -> [u64; 2] {
        self.0
    }

    pub(super) fn cell(&self, row: usize, field: usize) -> Option<Cell<'_>> {
        unsafe { Rows::read(self.0[0], self.0[1]) }.cell(row, field)
    }

    /// Extend the arena, keeping its bytes. A refusal changes nothing.
    fn reserve(&mut self, extra: usize) -> bool {
        let header = self.0[0] as *mut u64;
        let [_, arena, used, capacity] = unsafe { header.cast::<[u64; HEADER]>().read() };
        if extra <= (capacity - used) as usize {
            return true;
        }
        if denied() {
            return false;
        }
        let mut bytes = ManuallyDrop::new(if capacity == 0 {
            Vec::new()
        } else {
            unsafe { Vec::from_raw_parts(arena as *mut u8, used as usize, capacity as usize) }
        });
        if bytes.try_reserve(extra).is_err() {
            return false;
        }
        #[cfg(test)]
        {
            accounting::acquire(bytes.capacity());
            if capacity != 0 {
                accounting::release(capacity as usize);
            }
        }
        unsafe {
            header.add(1).write(bytes.as_mut_ptr() as u64);
            header.add(3).write(bytes.capacity() as u64);
        }
        true
    }

    /// Copy a value into a field of this exclusively held block.
    fn set(&mut self, row: usize, field: usize, value: Cell<'_>) -> bool {
        if row >= self.0[1] as usize || field > 1 {
            return false;
        }
        let header = self.0[0] as *mut u64;
        let schema = unsafe { header.read() };
        let kinds = kinds(schema);
        let before: usize = kinds[..field].iter().map(|&k| cell_width(k)).sum();
        let cell = unsafe { header.add(HEADER + row * row_width(schema) + before) };
        match (kinds[field], value) {
            (0, _) => false,
            (STRING, Cell::Text(text)) => {
                if !self.reserve(text.len()) {
                    return false;
                }
                let [_, arena, used, _] = unsafe { header.cast::<[u64; HEADER]>().read() };
                if !text.is_empty() {
                    let end = (arena as *mut u8).wrapping_add(used as usize);
                    unsafe { ptr::copy_nonoverlapping(text.as_ptr(), end, text.len()) };
                }
                unsafe {
                    cell.write(used);
                    cell.add(1).write(text.len() as u64);
                    header.add(2).write(used + text.len() as u64);
                }
                true
            }
            (STRING, _) | (_, Cell::Text(_)) => false,
            (_, Cell::Word(word)) => {
                unsafe { cell.write(word as u64) };
                true
            }
        }
    }

    /// Copy `rows` into one block with an exact arena.
    pub(super) fn collect<'a>(
        schema: u64,
        count: usize,
        rows: impl Iterator<Item = Row<'a>> + Clone,
    ) -> Option<Self> {
        let mut block = Self::allocate(schema, count)?;
        let bytes = rows
            .clone()
            .try_fold(0usize, |n, [a, b]| n.checked_add(a.bytes() + b.bytes()))?;
        if count == 0 || bytes != 0 && !block.reserve(bytes) {
            return (count == 0).then_some(block);
        }
        let fields = 1 + usize::from(kinds(schema)[1] != 0);
        for (at, row) in rows.enumerate() {
            for (field, &value) in row[..fields].iter().enumerate() {
                if !block.set(at, field, value) {
                    return None;
                }
            }
        }
        block.fill_index(0);
        Some(block)
    }

    /// Copy a whole block, appending `new`, whose key a table must not
    /// have yet. Rows and index hold no pointers, so they copy as they are; an
    /// index is rebuilt only when the appended row needs a larger one.
    fn copy(schema: u64, rows: Rows<'_>, new: Option<Row<'_>>) -> Option<Self> {
        let count = rows.len.checked_add(usize::from(new.is_some()))?;
        let mut block = Self::allocate(schema, count)?;
        if count == 0 {
            return Some(block);
        }
        let extra = new.map_or(0, |[key, value]| key.bytes() + value.bytes());
        let bytes = rows.arena.len().checked_add(extra)?;
        if bytes != 0 && !block.reserve(bytes) {
            return None;
        }
        let header = block.0[0] as *mut u64;
        let [words, slots] = extents(schema, count)?;
        let same_index = rows.index.len() == slots;
        unsafe {
            let cells = header.add(HEADER);
            ptr::copy_nonoverlapping(rows.cells.as_ptr(), cells, rows.cells.len());
            if same_index {
                let index = cells.add(words);
                ptr::copy_nonoverlapping(rows.index.as_ptr(), index, slots);
            }
            if !rows.arena.is_empty() {
                let arena = header.add(1).read() as *mut u8;
                ptr::copy_nonoverlapping(rows.arena.as_ptr(), arena, rows.arena.len());
                header.add(2).write(rows.arena.len() as u64);
            }
        }
        if let Some(row) = new {
            let fields = 1 + usize::from(kinds(schema)[1] != 0);
            for (field, &value) in row[..fields].iter().enumerate() {
                if !block.set(rows.len, field, value) {
                    return None;
                }
            }
        }
        block.fill_index(if same_index { rows.len } else { 0 });
        Some(block)
    }

    /// Point free slots at the rows from `first` on, once their keys are in
    /// place. Earlier rows are indexed already.
    fn fill_index(&mut self, first: usize) {
        let [address, count] = self.0;
        let (rows, [words, slots]) = {
            let rows = unsafe { Rows::read(address, count) };
            let extents = [rows.cells.len(), rows.index.len()];
            (Rows { index: &[], ..rows }, extents)
        };
        if slots == 0 {
            return;
        }
        // The index follows the cells that `rows` borrows.
        let index =
            unsafe { slice::from_raw_parts_mut((address as *mut u64).add(HEADER + words), slots) };
        for row in first..rows.len {
            if let Err(slot) = probe(index, hash(rows.row(row)[0]), |_| false) {
                index[slot] = row as u64 + 1;
            }
        }
    }

    /// The table of `rows`: each key keeps its first position and takes the
    /// last value given for it.
    pub(super) fn table<'a>(
        schema: u64,
        count: usize,
        rows: impl Iterator<Item = Row<'a>>,
    ) -> Option<Self> {
        let entries = distinct(count, rows, |old, new| *old = new)?;
        Self::collect(schema | TABLE, entries.len(), entries.iter().copied())
    }
}

/// One row per key, at its first position; `merge` combines later values.
fn distinct<'a>(
    count: usize,
    rows: impl Iterator<Item = Row<'a>>,
    merge: impl Fn(&mut Cell<'a>, Cell<'a>),
) -> Option<Vec<Row<'a>>> {
    let slots = slots(count)?;
    let mut index: Vec<u64> = Vec::new();
    let mut entries: Vec<Row<'a>> = Vec::new();
    index.try_reserve_exact(slots).ok()?;
    index.resize(slots, 0);
    entries.try_reserve_exact(count).ok()?;
    for row in rows {
        match probe(&index, hash(row[0]), |at| entries[at][0] == row[0]) {
            Ok(at) => merge(&mut entries[at][1], row[1]),
            Err(slot) => {
                entries.push(row);
                index[slot] = entries.len() as u64;
            }
        }
    }
    Some(entries)
}

/// `(address, count, refused)`.
unsafe fn publish(block: Option<Block>, out: *mut u64) -> u32 {
    let words = match block {
        Some(block) => {
            let [address, count] = ManuallyDrop::new(block).0;
            [address, count, 0]
        }
        None => [0, 0, 1],
    };
    unsafe { out.cast::<[u64; 3]>().write(words) };
    0
}

unsafe fn text<'a>(address: u64, bytes: u64) -> &'a str {
    // A verified loan always views a complete string.
    unsafe { utf8_v1::text(address, bytes) }.unwrap_or_default()
}

unsafe fn field<'a>(kind: u64, [address, bytes, word]: [u64; 3]) -> Cell<'a> {
    if kind == STRING {
        Cell::Text(unsafe { text(address, bytes) })
    } else {
        Cell::Word(word as i64)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_alloc_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [count, schema] = unsafe { args.cast::<[u64; 2]>().read() };
    let block = usize::try_from(count as i64)
        .ok()
        .and_then(|count| Block::allocate(schema, count));
    unsafe { publish(block, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_copy_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    unsafe { publish(Block::copy(rows.schema, rows, None), out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_release_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    #[cfg(test)]
    accounting::release_call();
    if count != 0 {
        let block = address as *mut u64;
        let [schema, arena, used, capacity] = unsafe { block.cast::<[u64; HEADER]>().read() };
        if capacity != 0 {
            drop(unsafe {
                Vec::from_raw_parts(arena as *mut u8, used as usize, capacity as usize)
            });
            #[cfg(test)]
            accounting::release(capacity as usize);
        }
        let words = block_words(schema, count as usize).expect("runtime-owned extent");
        let layout = alloc::Layout::array::<u64>(words).expect("runtime-owned extent");
        unsafe { alloc::dealloc(block.cast(), layout) };
        #[cfg(test)]
        accounting::release(layout.size());
    }
    0
}

/// `(address, bytes, present)`: a view into the borrowed arena.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_text_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, field] = unsafe { args.cast::<[u64; 4]>().read() };
    let result = match unsafe { Rows::read(address, count) }.cell(row as usize, field as usize) {
        Some(Cell::Text("")) => [0, 0, 1],
        Some(Cell::Text(text)) => [text.as_ptr() as u64, text.len() as u64, 1],
        _ => [0, 0, 0],
    };
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_word_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, field] = unsafe { args.cast::<[u64; 4]>().read() };
    let result = match unsafe { Rows::read(address, count) }.cell(row as usize, field as usize) {
        Some(Cell::Word(word)) => [word as u64, 1],
        _ => [0, 0],
    };
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// Returns whether the bytes were copied in. A refusal leaves the block valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_set_text_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, at, value, bytes] = unsafe { args.cast::<[u64; 6]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let value = Cell::Text(unsafe { text(value, bytes) });
    unsafe { out.write(block.set(row as usize, at as usize, value).into()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_set_word_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, at, word] = unsafe { args.cast::<[u64; 5]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let value = Cell::Word(word as i64);
    unsafe { out.write(block.set(row as usize, at as usize, value).into()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_table_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    unsafe { publish(Block::table(rows.schema, rows.len, rows.rows()), out) }
}

/// Arguments: table, schema, key text, key word, value text, value word and
/// whether to insert. Unused lanes are empty. The schema types an empty table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_change_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, schema, k0, k1, k2, v0, v1, v2, insert] =
        unsafe { args.cast::<[u64; 10]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let schema = schema | TABLE;
    let kinds = kinds(schema);
    let key = unsafe { field(kinds[0], [k0, k1, k2]) };
    let value = unsafe { field(kinds[1], [v0, v1, v2]) };
    let found = table.find(key);
    let len = table.len;
    let block = if insert == 0 {
        let kept = table.rows().enumerate();
        let kept = kept.filter_map(|(at, row)| (Some(at) != found).then_some(row));
        Block::collect(schema, len - usize::from(found.is_some()), kept)
    } else {
        match found {
            None => Block::copy(schema, table, Some([key, value])),
            // Replacing text in place would leave the old bytes in the arena.
            Some(at) if kinds[1] == STRING => {
                let changed = table.rows().enumerate();
                let changed =
                    changed.map(|(row, [key, old])| [key, if row == at { value } else { old }]);
                Block::collect(schema, len, changed)
            }
            Some(at) => Block::copy(schema, table, None)
                .and_then(|mut block| (kinds[1] == 0 || block.set(at, 1, value)).then_some(block)),
        }
    };
    unsafe { publish(block, out) }
}

/// `(row, present)` for a key given as text and word lanes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_find_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, key, bytes, word] = unsafe { args.cast::<[u64; 5]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let key = unsafe { field(kinds(table.schema)[0], [key, bytes, word]) };
    let result = match table.find(key) {
        Some(row) => [row as u64, 1],
        None => [0, 0],
    };
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// Whether two sequences hold equal rows in the same order. Either may share
/// a table's block, whose index has no part in this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_same_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, a_count, b, b_count] = unsafe { args.cast::<[u64; 4]>().read() };
    let (a, b) = unsafe { (Rows::read(a, a_count), Rows::read(b, b_count)) };
    unsafe { out.write((a.len == b.len && a.rows().eq(b.rows())).into()) };
    0
}

/// Table equality ignores order; keys are unique. Both blocks need their index.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_equal_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, a_count, b, b_count] = unsafe { args.cast::<[u64; 4]>().read() };
    let (a, b) = unsafe { (Rows::read(a, a_count), Rows::read(b, b_count)) };
    let equal = a.len == b.len
        && a.rows()
            .all(|[key, value]| b.find(key).is_some_and(|at| b.row(at)[1] == value));
    unsafe { out.write(equal.into()) };
    0
}

/// Count items in first-seen order. A count cannot exceed the item count, so
/// it cannot overflow.
fn frequencies<'a>(
    kind: u64,
    count: usize,
    items: impl Iterator<Item = Cell<'a>>,
) -> Option<Block> {
    let entries = distinct(
        count,
        items.map(|item| [item, Cell::Word(1)]),
        |total, _| {
            if let Cell::Word(total) = total {
                *total += 1;
            }
        },
    )?;
    let schema = kind | INT << 2 | TABLE;
    Block::collect(schema, entries.len(), entries.iter().copied())
}

unsafe fn words<'a>(address: u64, count: u64) -> &'a [i64] {
    if count == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, count as usize) }
    }
}

/// The table of a span of Int keys, or of interleaved Int keys and values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_from_i64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, schema] = unsafe { args.cast::<[u64; 3]>().read() };
    let width = row_width(schema);
    let rows = unsafe { words(address, count) }.chunks_exact(width);
    let rows = rows.map(|row| [row[0], row.get(1).copied().unwrap_or(0)].map(Cell::Word));
    unsafe { publish(Block::table(schema, count as usize / width, rows), out) }
}

/// The rows of an all-Int table as an independent `Seq Int` span.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_to_i64_v1(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let cells = unsafe { Rows::read(address, count) }.cells;
    let span = [cells.as_ptr() as u64, cells.len() as u64];
    unsafe { sequence_i64_v1::nc_seq_i64_copy_v1(span.as_ptr(), out, fail) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_frequencies_i64_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let items = unsafe { words(address, count) }
        .iter()
        .copied()
        .map(Cell::Word);
    unsafe { publish(frequencies(INT, count as usize, items), out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_frequencies_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let items = rows.rows().map(|row| row[0]);
    unsafe { publish(frequencies(kinds(rows.schema)[0], rows.len, items), out) }
}

fn runes(text: &str) -> impl Iterator<Item = Cell<'_>> + Clone {
    text.chars().map(|rune| Cell::Word(u32::from(rune).into()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_rune_frequencies_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let text = unsafe { text(address, bytes) };
    let count = text.chars().count();
    unsafe { publish(frequencies(RUNE, count, runes(text)), out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_runes_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let runes = runes(unsafe { text(address, bytes) }).map(|rune| [rune, NONE]);
    unsafe { publish(Block::collect(RUNE, runes.clone().count(), runes), out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_words_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let words = unsafe { text(address, bytes) }
        .split(utf8_v1::whitespace as fn(char) -> bool)
        .filter(|word| !word.is_empty())
        .map(|word| [Cell::Text(word), NONE]);
    unsafe { publish(Block::collect(STRING, words.clone().count(), words), out) }
}

/// The generated caller has already reported a range outside the rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_slice_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, start, end] = unsafe { args.cast::<[u64; 4]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let (start, len) = (start as usize, end.saturating_sub(start) as usize);
    let part = rows.rows().skip(start).take(len);
    unsafe {
        publish(
            Block::collect(rows.schema & !TABLE, part.clone().count(), part),
            out,
        )
    }
}

/// Keep the rows whose 0/1 mask word is set. The caller checks the lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_filter_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, mask, words] = unsafe { args.cast::<[u64; 4]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let mask: &[u64] = if words == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(mask as *const u64, words as usize) }
    };
    let kept = rows.rows().zip(mask);
    let kept = kept.filter_map(|(row, &keep)| (keep != 0).then_some(row));
    unsafe {
        publish(
            Block::collect(rows.schema & !TABLE, kept.clone().count(), kept),
            out,
        )
    }
}

struct Json(String);

impl fmt::Write for Json {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

impl Json {
    /// The compact escapes of `serde_json`.
    fn string(&mut self, text: &str) -> fmt::Result {
        use fmt::Write;
        self.write_str("\"")?;
        for ch in text.chars() {
            match ch {
                '"' => self.write_str("\\\"")?,
                '\\' => self.write_str("\\\\")?,
                '\u{8}' => self.write_str("\\b")?,
                '\u{c}' => self.write_str("\\f")?,
                '\n' => self.write_str("\\n")?,
                '\r' => self.write_str("\\r")?,
                '\t' => self.write_str("\\t")?,
                '\0'..='\u{1f}' => write!(self, "\\u{:04x}", u32::from(ch))?,
                _ => self.write_char(ch)?,
            }
        }
        self.write_str("\"")
    }

    fn cell(&mut self, kind: u64, cell: Cell<'_>) -> fmt::Result {
        use fmt::Write;
        match cell {
            Cell::Text(text) => self.string(text),
            Cell::Word(word) if kind == RUNE => {
                let rune = char::from_u32(word as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
                self.string(rune.encode_utf8(&mut [0; 4]))
            }
            Cell::Word(word) => write!(self, "{word}"),
        }
    }

    fn sorted(schema: u64, entries: &[Row<'_>]) -> Result<String, fmt::Error> {
        use fmt::Write;
        let kinds = kinds(schema);
        let mut json = Self(String::new());
        json.write_str("[")?;
        for (at, &[key, value]) in entries.iter().enumerate() {
            if at != 0 {
                json.write_str(",")?;
            }
            if kinds[1] == 0 {
                json.cell(kinds[0], key)?;
            } else {
                json.write_str("[")?;
                json.cell(kinds[0], key)?;
                json.write_str(",")?;
                json.cell(kinds[1], value)?;
                json.write_str("]")?;
            }
        }
        json.write_str("]")?;
        Ok(json.0)
    }
}

/// `(address, bytes, refused)`: the canonical JSON of a table, by key order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_sorted_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let mut entries: Vec<Row<'_>> = Vec::new();
    let mut result = [0, 0, 1];
    if entries.try_reserve_exact(table.len).is_ok() {
        entries.extend(table.rows());
        entries.sort_unstable_by_key(|row| row[0]);
        if let Ok(json) = Json::sorted(table.schema, &entries) {
            let words = [json.as_ptr() as u64, json.len() as u64];
            unsafe {
                utf8_v1::nc_utf8_copy_v1(words.as_ptr(), result.as_mut_ptr(), ptr::null_mut())
            };
            result[2] = u64::from(result[2] != 0);
        }
    }
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// The exact, left-to-right pieces between a nonempty separator.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_split_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes, separator, separator_bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let (text, separator) = unsafe { (text(address, bytes), text(separator, separator_bytes)) };
    let pieces = text.split(separator).map(|piece| [Cell::Text(piece), NONE]);
    unsafe { publish(Block::collect(STRING, pieces.clone().count(), pieces), out) }
}

/// The UTF-8 byte offset of every scalar and of the end, as a `Seq Int` span.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_offsets_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let text = unsafe { text(address, bytes) };
    let count = text.chars().count() as u64 + 1;
    unsafe { sequence_i64_v1::nc_seq_i64_alloc_v1(&raw const count, out, fail) };
    let span = unsafe { out.read() } as *mut i64;
    if !span.is_null() {
        let offsets = text.char_indices().map(|(at, _)| at).chain([text.len()]);
        for (i, at) in offsets.enumerate() {
            unsafe { span.add(i).write(at as i64) };
        }
    }
    0
}

/// `(address, bytes, refused)`: the String cells of a one-field collection,
/// concatenated in the order they were written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_concat_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let arena = unsafe { Rows::read(address, count) }.arena;
    let words = [arena.as_ptr() as u64, arena.len() as u64];
    unsafe { utf8_v1::nc_utf8_copy_v1(words.as_ptr(), out, ptr::null_mut()) };
    let refused = unsafe { out.add(2) };
    unsafe { refused.write(u64::from(refused.read() != 0)) };
    0
}

/// Write the interpreter's text of a scalar into a String cell. Returns
/// whether it was stored; a refusal leaves the block valid.
unsafe fn format_cell(args: *const u64, out: *mut u64, value: impl fmt::Display) -> u32 {
    use fmt::Write;
    let [address, count, row, field] = unsafe { args.cast::<[u64; 4]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let mut text = Json(String::new());
    let stored = write!(text, "{value}").is_ok()
        && block.set(row as usize, field as usize, Cell::Text(&text.0));
    unsafe { out.write(stored.into()) };
    0
}

macro_rules! format_cells {
    ($($name:ident: $word:ident => $value:expr;)*) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
            let $word = unsafe { args.add(4).read() };
            unsafe { format_cell(args, out, $value) }
        }
    )*};
}

format_cells! {
    nc_rows_format_i64_v1: word => word as i64;
    nc_rows_format_bool_v1: word => word != 0;
    nc_rows_format_rune_v1: word =>
        char::from_u32(word as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    nc_rows_format_f32_v1: word => f32::from_bits(word as u32);
    nc_rows_format_f64_v1: word => f64::from_bits(word);
}
