//! Private ABI for every table, and for sequences whose elements are not Int
//! words: `buffer<rows>`.
//!
//! A value is two words, `(block address, row count)`. An empty collection is
//! `(0, 0)` and owns nothing. A block is one owner of two allocations: the
//! header words `[schema, arena, arena length, arena capacity, row capacity,
//! wasted arena bytes]` followed by the rows, and the arena that only the
//! header reaches. A block made with few bytes of text or nested rows keeps
//! its arena behind its index instead, in the same allocation, until the arena
//! has to grow; [`ROOM`] has its size. A row holds the lanes of its element in order. A String
//! or Bytes lane is a byte offset and a byte length in the arena; a nested
//! collection is a byte offset and a count; anything else is one word. Offsets start at
//! the arena, so rows hold no pointers and a growing arena moves no cell.
//! Zeroed cells are 0, "" or the empty collection.
//!
//! A nested collection lies in the same arena: `Seq Int` and its kin as bare
//! words, any other as `[schema, distance back to the arena]` and its rows.
//! The distance survives a move, so the address of those words and the count
//! are a borrowed handle that every reader accepts.
//!
//! A large nested collection that an update moved into a block keeps its own
//! allocation. Its lane then holds the address, marked by [`APART`], and the
//! block releases it. Only [`nc_rows_swap_v1`] and its twin make such lanes,
//! and only in the rows of a root. A copy always lays them out in its arena, so
//! it shares no storage with its source.
//!
//! Values of recursive types are the exception. A variant that can reach itself
//! without a collection between is a *box*: a block of one row, whose lane is
//! [`BOX`]. A collection whose rows can hold such a collection again, as in
//! `Array(Seq Json)`, is never laid out in an arena either; its lanes are
//! [`SHARED`] and [`SHARED_INDEXED`]. Neither is one whose rows have any of these
//! three lanes, at any depth. The type alone decides this
//! (`descriptor::recursive` and `descriptor::encode`).
//! All three hold a marked address and a count of rows, like a lane apart, and
//! blocks with such lanes in their own rows count their owners ([`owners`]). So
//! an arena never holds a counted address, and bytes in it need no visit.
//!
//! - Lane to lane, a copy adds an owner, after the last allocation of the copy:
//!   a refused one adds none.
//! - A box is never updated after its construction, so a copy of one adds an
//!   owner wherever it goes.
//! - An owner of a *collection* outside a lane is always the only one, because
//!   updates in place start from it. So storing a view copies the block, but
//!   not what its lanes share, and [`nc_rows_swap_v1`] takes a block out of a
//!   lane only if no other lane has it, and otherwise a copy.
//!
//! All tasks run on one thread, so the count is an ordinary word. Each owner is
//! a lane of two words or a handle that a task holds. Memory ends long before
//! 64 bits do, so the count needs no check.
//!
//! Generated code reads any lane, and writes a word lane, without a call. A
//! change of the headers or lanes also changes `LaneAccess` in
//! `src/native_ssa/rows.rs` and both of its expansions.
//!
//! A table's rows are followed by its hash index: `slots` words, a power of
//! two of at least twice the row capacity, each zero or a row number plus one,
//! found by linear probing. The index is part of the block, so it has the same
//! owner and the same allocation. It never affects order: rows keep theirs.
//!
//! Keys come from callers, who may choose them to collide. Every hash has a
//! random key that is chosen once per process. A table starts with a fast one,
//! and each of its rows then lies less than [`WALK`] slots after the place its
//! hash names, so a lookup gives up there. A row that finds no free slot that
//! near rebuilds the index with SipHash, once and in place, and marks the table
//! [`STRONG`]. It stays so when it grows or is copied. Only adding a row can do
//! this; a lookup never writes. Either hash gives the same results.
//!
//! The collection owns copies of its bytes. Readers borrow them, writers copy
//! them in. An update that takes its owner extends it in place, and doubles a
//! full allocation. Every allocation is fallible, and a refusal returns the
//! empty handle or leaves the written block valid, so the ordinary release of
//! the owner always suffices. Every helper returns transport status zero.
use super::{sequence_i64_v1, utf8_v1};
use std::{
    alloc, cell,
    cmp::Ordering::{self, Equal},
    fmt,
    hash::{BuildHasher, DefaultHasher, Hasher, RandomState},
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::Range,
    ptr, slice, str,
    sync::OnceLock,
};

#[cfg(test)]
use super::sequence_i64_v1::accounting;

const HEADER: usize = 6;
const NESTED_HEADER: usize = 2;
/// Schema bit of rows that an index follows. Every table has one; a sequence
/// that views the rows of a table may.
const TABLE: u64 = 1 << 62;
/// Schema bit of a collection inside another one's arena.
const NESTED: u64 = 1 << 63;
/// Schema bit of a table whose index uses SipHash. It means nothing without
/// [`TABLE`].
const STRONG: u64 = 1 << 60;
/// How many slots from its place a row of any other table can lie. At most half
/// the slots are used, so a run of this length has a chance below 1e-10 for
/// each key. Tests take a small one, so that they use both hashes.
pub(super) const WALK: usize = if cfg!(test) { 6 } else { 128 };
/// Schema bit of a root block that may hold collections apart.
const HOLDS: u64 = 1 << 61;
/// Schema bits of a root block: the words of the allocation that follow the
/// index, where its first arena lies. Descriptors have 47-bit addresses.
const ROOM: u64 = 0xfff << ROOM_AT;
const ROOM_AT: u32 = 48;
/// The largest arena that a new block keeps in its own allocation, in bytes.
const INSIDE: usize = 2048;
/// Bit of the first word of a lane whose collection has its own allocation.
const APART: u64 = 1 << 63;
/// A nested collection below this many bytes moves into the arena.
const SMALL: usize = 512;
pub(super) const INT: u64 = 1;
pub(super) const RUNE: u64 = 2;
pub(super) const STRING: u64 = 3;
pub(super) const F32: u64 = 4;
pub(super) const F64: u64 = 5;
/// A nested word span: `Seq Int`, `Seq Bool` or `Seq (Int, Int)`.
pub(super) const SPAN: u64 = 6;
pub(super) const SEQUENCE: u64 = 7;
pub(super) const INDEXED: u64 = 8;
/// The word of an I/O failure, whose low half stands for the error alone.
pub(super) const ERROR: u64 = 9;
/// Stored as a String, but its bytes need not be UTF-8.
pub(super) const BYTES: u64 = 10;
/// A value of a recursive type: a block with one row.
pub(super) const BOX: u64 = 11;
/// A sequence or table whose rows have shared lanes.
pub(super) const SHARED: u64 = 12;
pub(super) const SHARED_INDEXED: u64 = 13;
/// The bits of a kind in a descriptor.
const KIND: u64 = 15;
/// Bit beside the kind of an entry's first lane: some lanes are shared, so its
/// blocks count their owners.
pub(super) const COUNTED: u64 = 64;
/// The same for the row of a box.
pub(super) const BOXED: u64 = 32;
/// Bit beside the kind of a lane of a table's key that another one follows.
pub(super) const CONTINUES: u64 = 16;
/// Bias of the child offsets in a descriptor, which are signed.
const BIAS: u64 = 1 << 20;

/// One lane of a row: its kind, its first word and the schema of a nested
/// collection.
#[derive(Clone, Copy)]
struct Lane {
    kind: u64,
    at: usize,
    child: u64,
}

/// `key | value << 2` for rows of one or two Int, Rune or String fields; a
/// zero value kind means one field. Any other schema is the address of a
/// descriptor entry: its lane count, its row width, and for each lane its
/// kind, first word and child, as little-endian groups of seven bits. A child
/// is a small schema or an entry relative to this one. The launcher's
/// `descriptor::encode` writes them, and they outlive every block.
fn kinds(schema: u64) -> [u64; 2] {
    [schema & 3, schema >> 2 & 3]
}

fn entry(schema: u64) -> Option<u64> {
    let entry = schema & !(TABLE | STRONG | NESTED | HOLDS | ROOM);
    (entry >= 16).then_some(entry)
}

fn number(entry: u64, at: usize, bytes: usize) -> u64 {
    (0..bytes).rev().fold(0, |n, i| {
        n << 7 | u64::from(unsafe { (entry as *const u8).add(at + i).read() })
    })
}

fn shared(kind: u64) -> bool {
    matches!(kind, BOX | SHARED | SHARED_INDEXED)
}

/// Whether a lane holds the handle of a collection or box.
fn nested(kind: u64) -> bool {
    matches!(kind, SPAN | SEQUENCE | INDEXED) || shared(kind)
}

/// Whether a lane holds rows, whose values may lie deep.
fn walked(kind: u64) -> bool {
    matches!(kind, SEQUENCE | INDEXED) || shared(kind)
}

/// Whether such a lane holds a table.
fn tables(kind: u64) -> bool {
    matches!(kind, INDEXED | SHARED_INDEXED)
}

/// [`COUNTED`] and [`BOXED`] of these rows.
fn flags(schema: u64) -> u64 {
    match entry(schema) {
        Some(entry) if number(entry, 0, 2) != 0 => number(entry, 4, 1) & (COUNTED | BOXED),
        _ => 0,
    }
}

fn cell_width(kind: u64) -> usize {
    match kind {
        0 => 0,
        STRING | BYTES | SPAN | SEQUENCE | INDEXED | BOX | SHARED | SHARED_INDEXED => 2,
        _ => 1,
    }
}

fn row_width(schema: u64) -> usize {
    match entry(schema) {
        Some(entry) => number(entry, 2, 2) as usize,
        None => kinds(schema).map(cell_width).iter().sum(),
    }
}

fn lane_count(schema: u64) -> usize {
    match entry(schema) {
        Some(entry) => number(entry, 0, 2) as usize,
        None => kinds(schema).iter().filter(|&&kind| kind != 0).count(),
    }
}

fn lane(schema: u64, index: usize) -> Option<Lane> {
    if index >= lane_count(schema) {
        return None;
    }
    Some(match entry(schema) {
        Some(entry) => {
            let at = 4 + index * 6;
            Lane {
                kind: number(entry, at, 1) & KIND,
                at: number(entry, at + 1, 2) as usize,
                child: match number(entry, at + 3, 3) {
                    small @ 0..16 => small,
                    offset => entry + offset - BIAS,
                },
            }
        }
        None => {
            let kinds = kinds(schema);
            Lane {
                kind: kinds[index],
                at: kinds[..index].iter().map(|&kind| cell_width(kind)).sum(),
                child: 0,
            }
        }
    })
}

/// The kind of the first lane, which is a table's key unless that is
/// [`composite`].
fn key_kind(schema: u64) -> u64 {
    lane(schema, 0).map_or(0, |lane| lane.kind)
}

/// Whether the key of this table is anything but one word or String. Such a
/// key is hashed and compared lane by lane.
fn composite(schema: u64) -> bool {
    entry(schema).is_some_and(|entry| {
        let first = number(entry, 4, 1);
        first & CONTINUES != 0 || !simple(first & KIND)
    })
}

/// Whether a key of one lane of this kind is a [`Cell`] for [`Rows::find`].
fn simple(kind: u64) -> bool {
    kind != BYTES && !nested(kind)
}

/// How many lanes of a row are the key of its table.
fn key_lanes(schema: u64) -> usize {
    let continues = |entry, index: usize| number(entry, 4 + index * 6, 1) & CONTINUES != 0;
    entry(schema).map_or(1, |entry| {
        1 + (0..lane_count(schema))
            .take_while(|&index| continues(entry, index))
            .count()
    })
}

fn lanes(schema: u64) -> impl Iterator<Item = Lane> {
    (0..lane_count(schema)).filter_map(move |index| lane(schema, index))
}

/// Where the texts and bytes of a row are, and its shared lanes, if it has few
/// and no collections in the arena. Such rows are copied as they are. Then each
/// text gets its new place, and each shared block one more owner.
struct Texts {
    /// Words of the row. A descriptor has 14 bits for them, and most copies are
    /// so small that making this counts.
    at: [u16; 8],
    count: usize,
    shared: [u16; 8],
    owned: usize,
}

impl Texts {
    fn of(schema: u64) -> Option<Self> {
        let mut texts = Self {
            at: [0; 8],
            count: 0,
            shared: [0; 8],
            owned: 0,
        };
        for lane in lanes(schema) {
            match lane.kind {
                STRING | BYTES => {
                    *texts.at.get_mut(texts.count)? = lane.at as u16;
                    texts.count += 1;
                }
                kind if shared(kind) => {
                    *texts.shared.get_mut(texts.owned)? = lane.at as u16;
                    texts.owned += 1;
                }
                kind if nested(kind) => return None,
                _ => {}
            }
        }
        Some(texts)
    }

    fn places(&self) -> impl Iterator<Item = usize> {
        self.at[..self.count].iter().map(|&at| usize::from(at))
    }

    /// Forget the lanes before this word of the row.
    fn skip(&mut self, words: usize) {
        for (places, count) in [
            (&mut self.at, &mut self.count),
            (&mut self.shared, &mut self.owned),
        ] {
            let before = places[..*count]
                .iter()
                .filter(|&&at| usize::from(at) < words)
                .count();
            places.copy_within(before.., 0);
            *count -= before;
        }
    }

    /// Add an owner to each shared block of a copied row that starts here. The
    /// caller has reserved all memory for its copy: nothing may fail afterwards,
    /// or the owners would stay.
    #[inline]
    unsafe fn share(&self, cells: *const u64) {
        for &at in &self.shared[..self.owned] {
            unsafe { share(cells.add(usize::from(at)).cast::<[u64; 2]>().read()) };
        }
    }

    /// The bytes of the texts in the row that starts here.
    unsafe fn bytes(&self, cells: *const u64) -> usize {
        let bytes = |at: usize| unsafe { cells.add(at + 1).read() } as usize;
        self.places().map(bytes).sum()
    }
}

/// At most half the slots are used, so a probe always meets a free one.
fn slots(count: usize) -> Option<usize> {
    if count == 0 {
        return Some(0);
    }
    count.checked_mul(2)?.checked_next_power_of_two()
}

/// Words of the rows and of the index of `capacity` rows.
fn extents(schema: u64, capacity: usize) -> Option<[usize; 2]> {
    let index = if schema & TABLE == 0 {
        0
    } else {
        slots(capacity)?
    };
    Some([capacity.checked_mul(row_width(schema))?, index])
}

/// Whether a root block with this header word counts its owners. All such
/// blocks have [`HOLDS`], so others need no look at their descriptor.
fn counted(schema: u64) -> bool {
    schema & HOLDS != 0 && flags(schema) & COUNTED != 0
}

/// Layout of the header, rows, index and room of a block that is not
/// [`counted`].
fn plain_layout(schema: u64, capacity: usize) -> Option<alloc::Layout> {
    let [rows, index] = extents(schema, capacity)?;
    let room = (schema & ROOM) >> ROOM_AT;
    let words = rows.checked_add(index)?.checked_add(HEADER)?;
    alloc::Layout::array::<u64>(words.checked_add(room as usize)?).ok()
}

/// Layout of any block. The count of owners lies between the index and room.
fn block_layout(schema: u64, capacity: usize) -> Option<alloc::Layout> {
    let layout = plain_layout(schema, capacity)?;
    if !counted(schema) {
        return Some(layout);
    }
    alloc::Layout::from_size_align(layout.size().checked_add(8)?, 8).ok()
}

/// Layout of a new block with a descriptor. Marks a [`counted`] one.
#[inline(never)]
fn described_layout(schema: &mut u64, capacity: usize) -> Option<alloc::Layout> {
    if flags(*schema) & COUNTED != 0 {
        *schema |= HOLDS;
    }
    block_layout(*schema, capacity)
}

/// The word that counts the owners of a block besides the first, so it starts
/// as zero. Only for blocks that are [`counted`].
///
/// The count is not atomic, although tasks share these blocks: all tasks of a
/// program run on one thread, and one of them at a time. With more threads it
/// would have to be.
unsafe fn owners(address: u64) -> *mut u64 {
    let block = address as *mut u64;
    let [schema, _, _, _, capacity, _] = unsafe { block.cast::<[u64; HEADER]>().read() };
    debug_assert!(counted(schema));
    let [rows, index] = extents(schema, capacity as usize).expect("runtime-owned extent");
    unsafe { block.add(HEADER + rows + index) }
}

/// Add an owner to the block of a shared lane, or of a box.
unsafe fn share([address, count]: [u64; 2]) -> [u64; 2] {
    if count == 0 {
        return [0, 0];
    }
    unsafe { *owners(address & !APART) += 1 };
    [address | APART, count]
}

/// A view of one zero row, which reads as inert lanes. It needs no memory of
/// its own and lasts until the next one: a release reads its lanes when it
/// begins. The compiler allows at most 256 of them (`aggregate.rs`).
#[allow(dead_code)] // Only launchers with tasks call it.
pub(super) fn zero_view(schema: u64) -> [u64; 2] {
    const WORDS: usize = HEADER + 2048;
    struct Zero(std::cell::UnsafeCell<[u64; WORDS]>);
    // SAFETY: a program has one thread, and nothing else writes to this.
    unsafe impl Sync for Zero {}
    static ZERO: Zero = Zero(std::cell::UnsafeCell::new([0; WORDS]));
    if row_width(schema) > WORDS - HEADER {
        return [0, 0];
    }
    let block = ZERO.0.get().cast::<u64>();
    unsafe {
        block.write(schema);
        block.add(4).write(1);
    }
    [block as u64, 1]
}

/// Whether the arena of a block lies in this allocation of the block.
fn inside(block: u64, arena: u64, layout: alloc::Layout) -> bool {
    arena.wrapping_sub(block) < layout.size() as u64
}

/// Resize an arena, whose nested collections need word alignment. An arena of
/// zero bytes is null. `None` leaves the old one as it was.
unsafe fn resize_arena(arena: *mut u8, old: usize, new: usize) -> Option<*mut u8> {
    let layout = |bytes| alloc::Layout::from_size_align(bytes, 8).ok();
    if new == 0 {
        if old != 0 {
            unsafe { alloc::dealloc(arena, layout(old)?) };
            #[cfg(test)]
            accounting::release(old);
        }
        return Some(ptr::null_mut());
    }
    let target = layout(new)?;
    if denied() {
        return None;
    }
    let bytes = unsafe {
        if old == 0 {
            alloc::alloc(target)
        } else {
            alloc::realloc(arena, layout(old)?, new)
        }
    };
    if bytes.is_null() {
        return None;
    }
    #[cfg(test)]
    {
        accounting::acquire(new);
        if old != 0 {
            accounting::copied(old.min(new));
            accounting::release(old);
        }
    }
    Some(bytes)
}

/// Both halves of a product, so that every bit of the hash depends on all bits
/// of both factors.
fn mix(a: u64, b: u64) -> u64 {
    let wide = u128::from(a) * u128::from(b);
    wide as u64 ^ (wide >> 64) as u64
}

#[inline(always)]
fn random_keys() -> &'static (RandomState, [u64; 2]) {
    static KEYS: OnceLock<(RandomState, [u64; 2])> = OnceLock::new();
    KEYS.get_or_init(|| {
        let random = RandomState::new();
        let keys = [0u8, 1].map(|n| random.hash_one(n) | 1);
        (random, keys)
    })
}

/// The hash of a key in a table that is [`STRONG`], or in any other. The
/// fast one ends with a second product, because numbers at equal distances often
/// lie in long runs after only one.
pub(super) fn hash(key: Cell<'_>, strong: bool) -> u64 {
    let (random, [first, second]) = random_keys();
    if strong {
        return random.hash_one(key);
    }
    let bytes = match key {
        Cell::Word(word) => return mix(mix(word as u64 ^ first, *second), *first),
        Cell::Text(text) => text.as_bytes(),
        Cell::Bytes(bytes) => bytes,
    };
    let (words, rest) = bytes.as_chunks::<8>();
    let mut state = *first;
    for word in words {
        state = mix(state ^ u64::from_le_bytes(*word), *second);
    }
    let last = rest
        .iter()
        .fold(0, |last, &byte| last << 8 | u64::from(byte));
    // The length is in the other factor. Next to `last` it could cancel out, and
    // keys would then collide whatever the random key is.
    mix(mix(state ^ last, second ^ bytes.len() as u64), *first)
}

/// What a composite key adds to its hash.
trait State {
    fn word(&mut self, word: u64);
    /// Bytes and their count, so that no two keys give the same words because
    /// a text ends elsewhere.
    fn bytes(&mut self, bytes: &[u8]);
    fn end(&self) -> u64;
}

impl State for DefaultHasher {
    fn word(&mut self, word: u64) {
        self.write_u64(word);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.write_u64(bytes.len() as u64);
        self.write(bytes);
    }

    fn end(&self) -> u64 {
        self.finish()
    }
}

/// The steps of the fast [`hash`], one after the other.
struct Fast {
    state: u64,
    factor: u64,
}

impl State for Fast {
    fn word(&mut self, word: u64) {
        self.state = mix(self.state ^ word, self.factor);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.word(u64::from_le_bytes(*word));
        }
        let last = rest
            .iter()
            .fold(0, |last, &byte| last << 8 | u64::from(byte));
        self.state = mix(self.state ^ last, self.factor ^ bytes.len() as u64);
    }

    fn end(&self) -> u64 {
        mix(self.state, self.factor.rotate_left(32) | 1)
    }
}

/// Add one lane of a key. Equal keys give the same words wherever their rows
/// lie. `depth` collections and boxes are around it.
fn hash_lane(rows: Rows<'_>, row: usize, lane: Lane, state: &mut dyn State, depth: usize) {
    match lane.kind {
        INT | RUNE => state.word(rows.word(row, lane.at)),
        STRING | BYTES => state.bytes(rows.bytes(row, lane.at)),
        SPAN => {
            let [address, count] = rows.handle(row, lane.at);
            state.word(count);
            for &word in unsafe { words(address, count) } {
                state.word(word as u64);
            }
        }
        SEQUENCE | SHARED | BOX => {
            if depth == NESTING {
                return hash_deep(rows.handle(row, lane.at), state);
            }
            let items = rows.child(row, lane.at);
            state.word(items.len as u64);
            for item in 0..items.len {
                for lane in lanes(items.schema) {
                    hash_lane(items, item, lane, state, depth + 1);
                }
            }
        }
        // Floats, failures and tables are no keys.
        _ => unreachable!("a lane that no key has"),
    }
}

/// The keys of rows that have several lanes, or one that is no word or String.
/// They are the first lanes of the rows.
struct Keys<'a> {
    rows: Rows<'a>,
    lanes: usize,
}

impl<'a> Keys<'a> {
    fn at(&self, row: usize) -> Lanes<'_, 'a> {
        Lanes { of: self, row }
    }

    fn lanes(&self) -> impl Iterator<Item = Lane> {
        lanes(self.rows.schema).take(self.lanes)
    }

    fn width(&self) -> usize {
        self.lanes().map(|lane| cell_width(lane.kind)).sum()
    }

    /// Arena bytes that a copy of this key may need.
    fn bytes(&self, row: usize) -> usize {
        self.lanes()
            .map(|lane| self.rows.lane_bytes(row, lane))
            .sum()
    }
}

/// A key of rows with other storage may have the same lanes.
#[derive(Clone, Copy)]
struct Lanes<'k, 'a> {
    of: &'k Keys<'a>,
    row: usize,
}

/// What a table or a group looks up.
trait Key: Copy {
    fn hash(self, strong: bool) -> u64;
    fn same(self, other: Self) -> bool;
}

impl Key for Cell<'_> {
    #[inline(always)]
    fn hash(self, strong: bool) -> u64 {
        hash(self, strong)
    }

    #[inline(always)]
    fn same(self, other: Self) -> bool {
        self == other
    }
}

impl Key for Lanes<'_, '_> {
    /// Tables of entries with another layout are built with this for any key, but
    /// [`Rows::find`] looks up a simple one by the hash of its cell.
    fn hash(self, strong: bool) -> u64 {
        if self.of.lanes == 1 && simple(key_kind(self.of.rows.schema)) {
            return hash(self.of.rows.key(self.row), strong);
        }
        let (random, [first, second]) = random_keys();
        let (mut slow, mut fast);
        let state: &mut dyn State = if strong {
            slow = random.build_hasher();
            &mut slow
        } else {
            fast = Fast {
                state: *first,
                factor: *second,
            };
            &mut fast
        };
        for lane in self.of.lanes() {
            hash_lane(self.of.rows, self.row, lane, state, 0);
        }
        state.end()
    }

    fn same(self, other: Self) -> bool {
        let (rows, others) = (self.of.rows.only(self.row), other.of.rows.only(other.row));
        rows.same_lanes(others, false, self.of.lanes)
    }
}

/// Whether two layouts have the same key, for assertions.
fn same_key(a: u64, b: u64) -> bool {
    let kinds = |schema| lanes(schema).take(key_lanes(schema)).map(|lane| lane.kind);
    kinds(a).eq(kinds(b))
}

/// The slots where a key with this hash can be, in order.
fn places(slots: usize, hash: u64, strong: bool) -> impl Iterator<Item = usize> {
    let mask = slots.wrapping_sub(1);
    let walk = if strong { slots } else { slots.min(WALK) };
    (0..walk).map(move |step| (hash as usize).wrapping_add(step) & mask)
}

/// The row that holds a key with this hash, or else the slot to put it in.
/// Without either, no row holds the key, and adding it needs the strong hash.
pub(super) fn probe(
    index: &[u64],
    hash: u64,
    strong: bool,
    same: impl Fn(usize) -> bool,
) -> Result<usize, Option<usize>> {
    for at in places(index.len(), hash, strong) {
        match index[at] {
            0 => return Err(Some(at)),
            row if same(row as usize - 1) => return Ok(row as usize - 1),
            _ => {}
        }
    }
    Err(None)
}

/// Point free slots at rows that hold different keys. Returns whether each
/// found one; the strong hash always does.
fn point(index: &mut [u64], strong: bool, rows: impl Iterator<Item = (usize, u64)>) -> bool {
    for (row, hash) in rows {
        let Some(slot) = places(index.len(), hash, strong).find(|&at| index[at] == 0) else {
            return false;
        };
        index[slot] = row as u64 + 1;
    }
    true
}

/// One exact lane that is not a nested collection; an F64 is its bits.
/// Equality, hashing and order of Int, Rune and String are those of the
/// interpreter's `Key`: signed integers, scalar values (which are
/// nonnegative) and UTF-8 bytes. A lane never mixes kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Cell<'a> {
    Word(i64),
    Text(&'a str),
    Bytes(&'a [u8]),
}

const NONE: Cell<'static> = Cell::Word(0);

impl Cell<'_> {
    fn bytes(self) -> usize {
        match self {
            Self::Word(_) => 0,
            Self::Text(text) => text.len(),
            Self::Bytes(bytes) => bytes.len(),
        }
    }
}

type Row<'a> = [Cell<'a>; 2];

/// The waste of a nested collection, which shares its arena.
const UNKNOWN: usize = usize::MAX;

/// A borrowed collection.
#[derive(Clone, Copy)]
pub(super) struct Rows<'a> {
    schema: u64,
    len: usize,
    capacity: usize,
    cells: *const u64,
    arena: *const u8,
    /// Arena bytes in use; zero for a nested collection, which cannot tell.
    used: usize,
    nested: bool,
    /// Arena bytes in use that belong to no lane, or [`UNKNOWN`].
    waste: usize,
    /// Whether some lanes may be [`APART`].
    holds: bool,
    borrow: PhantomData<&'a [u64]>,
}

impl<'a> Rows<'a> {
    /// The private caller admits the block; generated code only forwards
    /// handles that these helpers or the launcher produced.
    pub(super) unsafe fn read(address: u64, count: u64) -> Self {
        let empty = Self {
            schema: 0,
            len: 0,
            capacity: 0,
            cells: ptr::null(),
            arena: ptr::null(),
            used: 0,
            nested: false,
            waste: UNKNOWN,
            holds: false,
            borrow: PhantomData,
        };
        if count == 0 {
            return empty;
        }
        let block = address as *const u64;
        let len = count as usize;
        let schema = unsafe { block.read() };
        if schema & NESTED != 0 {
            let distance = unsafe { block.add(1).read() } as usize;
            return Self {
                schema: schema & !NESTED,
                len,
                capacity: len,
                cells: unsafe { block.add(NESTED_HEADER) },
                arena: unsafe { block.cast::<u8>().sub(distance) },
                nested: true,
                ..empty
            };
        }
        let [_, arena, used, _, capacity, waste] = unsafe { block.cast::<[u64; HEADER]>().read() };
        Self {
            schema: schema & !(HOLDS | ROOM),
            holds: schema & HOLDS != 0,
            len,
            capacity: capacity as usize,
            cells: unsafe { block.add(HEADER) },
            arena: arena as *const u8,
            used: used as usize,
            waste: waste as usize,
            ..empty
        }
    }

    /// Borrowed words as rows of Int fields.
    fn words(words: &'a [i64], schema: u64) -> Self {
        let len = words.len() / row_width(schema);
        Self {
            schema,
            len,
            capacity: len,
            cells: words.as_ptr().cast(),
            arena: ptr::null(),
            used: 0,
            nested: true,
            waste: UNKNOWN,
            holds: false,
            borrow: PhantomData,
        }
    }

    #[allow(dead_code)]
    pub(super) fn len(self) -> usize {
        self.len
    }

    fn index(self) -> &'a [u64] {
        let [words, index] = extents(self.schema, self.capacity).expect("runtime-owned extent");
        if index == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(self.cells.add(words), index) }
        }
    }

    pub(super) fn word(self, row: usize, at: usize) -> u64 {
        unsafe { self.cells.add(row * row_width(self.schema) + at).read() }
    }

    fn lane(self, row: usize, index: usize) -> Option<Lane> {
        (row < self.len).then(|| lane(self.schema, index))?
    }

    /// What lies `start` bytes into the arena. [`given_key`] has an arena at
    /// address zero, and LLVM drops every load through null plus an offset, also
    /// one from `wrapping_add`. So this adds integers.
    fn place(self, start: u64) -> *const u8 {
        let base = self.arena.expose_provenance();
        ptr::with_exposed_provenance(base.wrapping_add(start as usize))
    }

    /// The address of `size` arena bytes, or `None` outside a root's arena.
    fn within(self, start: u64, size: u64) -> Option<*const u8> {
        let end = start.checked_add(size)?;
        (self.nested || end <= self.used as u64).then(|| self.place(start))
    }

    fn checked_bytes(self, row: usize, at: usize) -> Option<&'a [u8]> {
        let bytes = self.word(row, at + 1);
        if bytes == 0 {
            return Some(&[]);
        }
        let start = self.within(self.word(row, at), bytes)?;
        Some(unsafe { slice::from_raw_parts(start, bytes as usize) })
    }

    /// The contents of a String or Bytes lane.
    fn bytes(self, row: usize, at: usize) -> &'a [u8] {
        self.checked_bytes(row, at).unwrap_or_default()
    }

    /// The text of a String lane, and of no other.
    fn text(self, row: usize, at: usize) -> &'a str {
        // Only complete strings enter such a lane, each at its own range.
        unsafe { str::from_utf8_unchecked(self.bytes(row, at)) }
    }

    /// The String field of every row, with a separator between two. `room`
    /// makes an empty vector for that many bytes, or `None` if it cannot.
    #[allow(dead_code)] // Test fixtures may leave out the only caller.
    pub(super) fn join(
        self,
        separator: &str,
        room: impl FnOnce(usize) -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        let size = (0..self.len).try_fold(0_usize, |size, row| {
            size.checked_add(self.text(row, 0).len())
        })?;
        let between = separator.len().checked_mul(self.len.saturating_sub(1))?;
        let size = size.checked_add(between)?;
        let mut joined = room(size)?;
        let mut arena = Arena {
            base: joined.as_mut_ptr(),
            used: 0,
        };
        for row in 0..self.len {
            let before = if row == 0 { "" } else { separator };
            for piece in [before, self.text(row, 0)] {
                // SAFETY: `size` is the sum of what is copied.
                unsafe { arena.bytes(piece.as_ptr(), piece.len()) };
            }
        }
        debug_assert_eq!(arena.used, size);
        unsafe { joined.set_len(size) };
        Some(joined)
    }

    /// The Bytes field of every row.
    #[allow(dead_code)] // Test fixtures may leave out the only caller.
    pub(super) fn chunks(self) -> impl Iterator<Item = &'a [u8]> + Clone {
        (0..self.len).map(move |row| self.bytes(row, 0))
    }

    /// The word of every row that has one word and nothing else.
    #[allow(dead_code)] // Test fixtures may leave out the only caller.
    pub(super) fn single_words(self) -> &'a [u64] {
        if self.len == 0 {
            return &[];
        }
        assert_eq!(row_width(self.schema), 1);
        unsafe { slice::from_raw_parts(self.cells, self.len) }
    }

    /// The Rune field of every row as UTF-8. `None` when the allocator refuses.
    #[allow(dead_code)] // Test fixtures may leave out the only caller.
    pub(super) fn runes(self) -> Option<Vec<u8>> {
        let runes = (0..self.len).map(|row| {
            char::from_u32(self.word(row, 0) as u32).unwrap_or(char::REPLACEMENT_CHARACTER)
        });
        let size = runes
            .clone()
            .try_fold(0_usize, |size, rune| size.checked_add(rune.len_utf8()));
        let mut text = Vec::new();
        text.try_reserve_exact(size?).ok()?;
        for rune in runes {
            text.extend_from_slice(rune.encode_utf8(&mut [0; 4]).as_bytes());
        }
        Some(text)
    }

    /// The String, Bytes or word lane, or `None` outside the rows or the schema.
    pub(super) fn cell(self, row: usize, index: usize) -> Option<Cell<'a>> {
        let lane = self.lane(row, index)?;
        match lane.kind {
            STRING => {
                self.checked_bytes(row, lane.at)?;
                Some(Cell::Text(self.text(row, lane.at)))
            }
            BYTES => self.checked_bytes(row, lane.at).map(Cell::Bytes),
            kind if nested(kind) => None,
            _ => Some(Cell::Word(self.word(row, lane.at) as i64)),
        }
    }

    /// The borrowed handle of a nested collection.
    fn handle(self, row: usize, at: usize) -> [u64; 2] {
        match self.word(row, at + 1) {
            0 => [0, 0],
            count => match self.word(row, at) {
                apart if apart & APART != 0 => [apart & !APART, count],
                start => [self.place(start) as u64, count],
            },
        }
    }

    /// Whether this lane holds a collection with its own allocation.
    fn apart(self, row: usize, lane: Lane) -> bool {
        self.holds && nested(lane.kind) && self.word(row, lane.at) & APART != 0
    }

    /// Release the collections of a row that have their own allocation.
    #[cold]
    unsafe fn release_apart(self, row: usize) {
        for lane in lanes(self.schema).filter(|&lane| self.apart(row, lane)) {
            unsafe { release_nested(lane.kind, self.handle(row, lane.at)) };
        }
    }

    /// Arena bytes that this lane occupies, with their padding.
    fn stored_bytes(self, row: usize, lane: Lane) -> usize {
        if self.apart(row, lane) {
            0
        } else {
            self.lane_bytes(row, lane)
        }
    }

    fn stored(self, row: usize) -> usize {
        let bytes = |lane| self.stored_bytes(row, lane);
        lanes(self.schema).map(bytes).sum()
    }

    fn child(self, row: usize, at: usize) -> Self {
        let [address, count] = self.handle(row, at);
        unsafe { Self::read(address, count) }
    }

    /// The kind and words of each lane of a row, as generated code holds them.
    /// A word lane has a zero second word.
    #[allow(dead_code)] // Only the launcher renders rows.
    pub(super) fn lanes(self, row: usize) -> impl Iterator<Item = (u64, [u64; 2])> {
        lanes(self.schema).map(move |lane| {
            let words = match lane.kind {
                STRING | BYTES => loan(self.bytes(row, lane.at)),
                kind if nested(kind) => self.handle(row, lane.at),
                _ => [self.word(row, lane.at), 0],
            };
            (lane.kind, words)
        })
    }

    /// One of [`Self::lanes`], or `None` after the last.
    #[allow(dead_code)] // Only the writer of nested values reads so.
    pub(super) fn lane_words(self, row: usize, index: usize) -> Option<[u64; 2]> {
        let lane = self.lane(row, index)?;
        Some(match lane.kind {
            STRING | BYTES => loan(self.bytes(row, lane.at)),
            kind if nested(kind) => self.handle(row, lane.at),
            _ => [self.word(row, lane.at), 0],
        })
    }

    /// The first two lanes, for rows without nested collections.
    fn row(self, row: usize) -> Row<'a> {
        [0, 1].map(|field| self.cell(row, field).unwrap_or(NONE))
    }

    fn rows(self) -> impl Iterator<Item = Row<'a>> + Clone {
        (0..self.len).map(move |row| self.row(row))
    }

    fn key(self, row: usize) -> Cell<'a> {
        self.cell(row, 0).unwrap_or(NONE)
    }

    /// The row of this key in a table.
    pub(super) fn find(self, key: Cell<'_>) -> Option<usize> {
        let strong = self.schema & STRONG != 0;
        let same = |row| self.key(row) == key;
        probe(self.index(), hash(key, strong), strong, same).ok()
    }

    /// The keys of these rows as those of a table with this many key lanes.
    fn keys(self, lanes: usize) -> Keys<'a> {
        Keys { rows: self, lanes }
    }

    /// The number of the last row of each [`composite`] key, as a pair with an
    /// unused word, in the order of the first rows. For tables that are read
    /// from JSON, whose code every program contains, so it has only one hash.
    fn last_of_keys(self) -> Option<Vec<[Cell<'a>; 2]>> {
        let keys = self.keys(key_lanes(self.schema));
        let mut index = Vec::new();
        let slots = slots(self.len)?;
        index.try_reserve_exact(slots).ok()?;
        index.resize(slots, 0u64);
        let mut last: Vec<[Cell<'a>; 2]> = Vec::new();
        last.try_reserve_exact(self.len).ok()?;
        for row in 0..self.len {
            let key = keys.at(row);
            let same = |at: usize| {
                let [_, Cell::Word(at)] = last[at] else {
                    unreachable!("rows are numbered")
                };
                key.same(keys.at(at as usize))
            };
            let numbered = [Cell::Word(0), Cell::Word(row as i64)];
            match probe(&index, key.hash(true), true, same) {
                Ok(at) => last[at] = numbered,
                Err(slot) => {
                    index[slot?] = last.len() as u64 + 1;
                    last.push(numbered);
                }
            }
        }
        Some(last)
    }

    /// [`Self::find`] for a [`composite`] key.
    fn find_lanes(self, key: Lanes<'_, '_>) -> Option<usize> {
        let strong = self.schema & STRONG != 0;
        let keys = self.keys(key.of.lanes);
        let same = |row| key.same(keys.at(row));
        probe(self.index(), key.hash(strong), strong, same).ok()
    }

    /// Arena bytes that a copy of this lane may need, with its padding.
    fn lane_bytes(self, row: usize, lane: Lane) -> usize {
        match lane.kind {
            STRING | BYTES => self.word(row, lane.at + 1) as usize,
            SPAN => match self.word(row, lane.at + 1) as usize {
                0 => 0,
                count => 7 + count * 8,
            },
            SEQUENCE | INDEXED => self.child(row, lane.at).nested_bytes(lane.kind == INDEXED),
            _ => 0,
        }
    }

    fn nested_bytes(self, table: bool) -> usize {
        if self.len == 0 {
            return 0;
        }
        let schema = self.schema & !TABLE | if table { TABLE } else { 0 };
        let [rows, index] = extents(schema, self.len).expect("no larger than its source");
        let bytes = (NESTED_HEADER + rows + index) * 8 + 7;
        bytes + self.payload()
    }

    /// Arena bytes that a copy of every row may need.
    fn payload(self) -> usize {
        if let Some(texts) = Texts::of(self.schema) {
            if self.waste == 0 {
                return self.used;
            }
            let rows = self.flat_rows(0..self.len);
            return rows.map(|cells| unsafe { texts.bytes(cells) }).sum();
        }
        (0..self.len).map(|row| self.row_bytes(row)).sum()
    }

    /// Arena bytes that a copy of these rows may need. `texts` are the lanes
    /// of rows without collections in the arena.
    fn picked_bytes(
        self,
        mut picks: impl Iterator<Item = usize>,
        texts: Option<&Texts>,
    ) -> Option<usize> {
        match texts {
            Some(texts) => self.flat_rows(picks).try_fold(0usize, |bytes, cells| {
                bytes.checked_add(unsafe { texts.bytes(cells) })
            }),
            None => picks.try_fold(0usize, |bytes, row| bytes.checked_add(self.row_bytes(row))),
        }
    }

    /// Whether to copy these rows with the whole arena rather than text by
    /// text: the lanes with texts, and the bytes that are waste in the copy.
    fn in_bulk(self, picks: &Range<usize>) -> Option<(Texts, usize)> {
        let left = self.len - picks.len();
        if self.waste == UNKNOWN || left > self.len / 8 {
            return None;
        }
        let texts = Texts::of(self.schema)?;
        let others = self.flat_rows((0..picks.start).chain(picks.end..self.len));
        let others: usize = others.map(|cells| unsafe { texts.bytes(cells) }).sum();
        let waste = self.waste + others;
        (waste <= self.used / 8).then_some((texts, waste))
    }

    /// The first word of each of these rows.
    fn flat_rows(self, picks: impl Iterator<Item = usize>) -> impl Iterator<Item = *const u64> {
        let width = row_width(self.schema);
        picks.map(move |row| unsafe { self.cells.add(row * width) })
    }

    fn row_bytes(self, row: usize) -> usize {
        lanes(self.schema)
            .map(|lane| self.lane_bytes(row, lane))
            .sum()
    }

    /// Equality of one lane. The schema decides how nested collections
    /// compare: tables by key, sequences in order. `count` is that of
    /// [`Self::same_lanes`].
    fn same_lane(self, row: usize, other: Self, at: usize, lane: Lane, count: usize) -> bool {
        let cells = [self.word(row, lane.at), other.word(at, lane.at)];
        match lane.kind {
            STRING | BYTES => self.bytes(row, lane.at) == other.bytes(at, lane.at),
            F32 => {
                let [a, b] = cells.map(|word| f32::from_bits(word as u32));
                a == b
            }
            F64 => {
                let [a, b] = cells.map(f64::from_bits);
                a == b
            }
            // Where a failure happened is no part of its value.
            ERROR => cells[0] as u32 == cells[1] as u32,
            SPAN => {
                let span = |[address, count]: [u64; 2]| unsafe { words(address, count) };
                span(self.handle(row, lane.at)) == span(other.handle(at, lane.at))
            }
            SEQUENCE | INDEXED if !(FLAT..=WHOLE - NESTING).contains(&count) => {
                let table = lane.kind == INDEXED;
                let depth = depth(count);
                self.child(row, lane.at).same_lanes(
                    other.child(at, lane.at),
                    table,
                    WHOLE - depth - 1,
                )
            }
            kind if walked(kind) => {
                count == FLAT || {
                    let sides = [self.handle(row, lane.at), other.handle(at, lane.at)];
                    same_walked(sides, kind, depth(count))
                }
            }
            _ => cells[0] == cells[1],
        }
    }

    fn same(self, other: Self, table: bool) -> bool {
        ptr::eq(self.cells, other.cells) && self.len == other.len
            || self.same_lanes(other, table, WHOLE)
    }

    /// The row of `other` that this row has to equal: the one with the same
    /// number, or in a table with the same key.
    #[inline(never)]
    fn partner(self, row: usize, other: Self, table: bool) -> Option<usize> {
        if !table {
            Some(row)
        } else if composite(self.schema) {
            other.find_lanes(self.keys(key_lanes(self.schema)).at(row))
        } else {
            other.find(self.key(row))
        }
    }

    /// One row as a sequence of its own.
    fn only(self, row: usize) -> Self {
        let at = row * row_width(self.schema);
        Self {
            len: 1,
            cells: unsafe { self.cells.add(at) },
            ..self
        }
    }

    /// Equality of the first `count` lanes of each row, or of [`WHOLE`] ones. The only function that
    /// compares lanes, since it contains the code for each kind.
    fn same_lanes(self, other: Self, table: bool, count: usize) -> bool {
        if self.len != other.len {
            return false;
        }
        let composite = table && composite(self.schema);
        let keys = self.keys(if composite { key_lanes(self.schema) } else { 1 });
        (0..self.len).all(|row| {
            let at = if !table {
                Some(row)
            } else if composite {
                other.find_lanes(keys.at(row))
            } else {
                other.find(self.key(row))
            };
            at.is_some_and(|at| {
                let mut lanes = lanes(self.schema).take(count);
                lanes.all(|lane| self.same_lane(row, other, at, lane, count))
            })
        })
    }
}

/// How many collections and boxes inside each other are compared or hashed by
/// recursion. The depth of a value may be anything, but a task has a small
/// stack. What lies deeper has its place on a list in the heap. The compiler
/// knows this number (`layouts::NESTING`): only types that nest deeper can meet
/// a refusal here.
const NESTING: usize = 16;

/// What the walks over deep values keep between calls.
struct Walks {
    /// Whether memory for a deep value was refused. Its comparison or hash then
    /// gave some answer, so every helper that looks up such keys or compares such
    /// values takes this and reports it, which ends the program. A copy of a table
    /// may leave it to the next one of them, because nothing else reads an index.
    refused: cell::Cell<bool>,
    entered: cell::Cell<Entered>,
}

impl Walks {
    const fn new() -> Self {
        Self {
            refused: cell::Cell::new(false),
            entered: cell::Cell::new(Entered {
                places: Vec::new(),
                count: 0,
            }),
        }
    }
}

/// The pairs of shared blocks that a comparison has entered. It ends at the first
/// difference, so it need not enter a pair again. Without this, equal values made
/// by `t ← Node(t, t)` take twice the time for each level.
///
/// Only a pair of which one block has a second owner is kept. Any other is held by
/// one lane on each side, so it is met again only if the pair around it is, and
/// the outermost pair that is met again has a block with two owners.
#[derive(Default)]
struct Entered {
    /// Open addressing; at most half of the places are used.
    places: Vec<[u64; 2]>,
    count: usize,
}

impl Entered {
    /// The place of this pair, or a free one.
    fn place(&self, pair: [u64; 2]) -> usize {
        let mask = self.places.len() - 1;
        let mut at = mix(pair[0] ^ random_keys().1[0], pair[1] | 1) as usize & mask;
        while self.places[at] != [0; 2] && self.places[at] != pair {
            at = (at + 1) & mask;
        }
        at
    }

    /// Whether the comparison has entered this pair. If not, it does now.
    fn enter(&mut self, pair: [u64; 2]) -> bool {
        #[cfg(test)]
        ENTERED.set(ENTERED.get() + 1);
        if self.count * 2 >= self.places.len() && !self.grow() {
            // Only time depends on this, so a refusal is no failure.
            return false;
        }
        let at = self.place(pair);
        let known = self.places[at] == pair;
        self.places[at] = pair;
        self.count += usize::from(!known);
        known
    }

    fn grow(&mut self) -> bool {
        let count = (self.places.len() * 2).max(16);
        let mut places = Vec::new();
        #[cfg(test)]
        if FORGETFUL.get() {
            return false;
        }
        if places.try_reserve_exact(count).is_err() {
            return false;
        }
        places.resize(count, [0; 2]);
        let old = std::mem::replace(&mut self.places, places);
        for pair in old.into_iter().filter(|pair| *pair != [0; 2]) {
            let at = self.place(pair);
            self.places[at] = pair;
        }
        true
    }
}

/// All tasks run on one thread.
#[cfg(not(test))]
fn walks<R>(with: impl FnOnce(&Walks) -> R) -> R {
    struct Single(Walks);
    unsafe impl Sync for Single {}
    static WALKS: Single = Single(Walks::new());
    with(&WALKS.0)
}

/// Each test has a thread of its own.
#[cfg(test)]
fn walks<R>(with: impl FnOnce(&Walks) -> R) -> R {
    thread_local! {
        static WALKS: Walks = const { Walks::new() };
    }
    WALKS.with(with)
}

#[cfg(test)]
thread_local! {
    static ENTERED: cell::Cell<usize> = const { cell::Cell::new(0) };
    /// Whether every set of pairs is refused. This is no failure, so it is apart
    /// from the refusals that tests count.
    pub(super) static FORGETFUL: cell::Cell<bool> = const { cell::Cell::new(false) };
}

/// How often a pair was looked up.
#[cfg(test)]
pub(super) fn walks_entered() -> usize {
    ENTERED.get()
}

fn refuse() {
    walks(|walks| walks.refused.set(true));
}

fn refused() -> bool {
    walks(|walks| walks.refused.replace(false))
}

/// What is left of a collection or box, or of two that are equal so far.
struct Left {
    sides: [[u64; 2]; 2],
    /// Whether they are tables.
    table: bool,
    row: usize,
    lane: usize,
}

impl Left {
    fn all(sides: [[u64; 2]; 2], table: bool) -> Self {
        let (row, lane) = (0, 0);
        Self {
            sides,
            table,
            row,
            lane,
        }
    }

    /// The next lane that holds rows, with the number of its row. Rows without
    /// one are passed over, and `enter` sees each row before its first lane.
    #[inline(never)]
    fn next(
        &mut self,
        rows: Rows<'_>,
        enter: &mut dyn FnMut(usize) -> bool,
    ) -> Option<Result<(usize, Lane), ()>> {
        while self.row < rows.len {
            if self.lane == 0 && !enter(self.row) {
                return Some(Err(()));
            }
            while let Some(lane) = rows.lane(self.row, self.lane) {
                self.lane += 1;
                if walked(lane.kind) {
                    return Some(Ok((self.row, lane)));
                }
            }
            self.row += 1;
            self.lane = 0;
        }
        None
    }

    /// Put this on the list, unless its last lane was entered. So a chain through
    /// the last lanes needs one place, whatever its length.
    #[inline(never)]
    fn keep(self, open: &mut Vec<Self>, rows: Rows<'_>) -> bool {
        if self.row + 1 == rows.len && self.lane == lane_count(rows.schema) {
            return true;
        }
        if open.len() == open.capacity() && (denied() || open.try_reserve(1).is_err()) {
            refuse();
            return false;
        }
        open.push(self);
        true
    }
}

/// How many rows are around the lanes of [`Rows::same_lanes`]. The lanes of a key
/// are few, and begin at the top.
fn depth(count: usize) -> usize {
    if count < FLAT { 0 } else { WHOLE - count }
}

/// Equality of two shared collections or boxes, or of any at the limit.
#[inline(never)]
fn same_walked(sides: [[u64; 2]; 2], kind: u64, depth: usize) -> bool {
    // A key may differ while the comparison around it goes on, so each has pairs
    // of its own. Whatever holds a shared lane is in one itself.
    let outer = (depth == 0).then(|| walks(|walks| walks.entered.take()));
    let same = known(sides, kind) || {
        if depth == NESTING {
            same_deep(sides, tables(kind))
        } else {
            let [a, b] = sides.map(|[address, count]| unsafe { Rows::read(address, count) });
            a.same_lanes(b, tables(kind), WHOLE - depth - 1)
        }
    };
    if let Some(outer) = outer {
        walks(|walks| walks.entered.set(outer));
    }
    same
}

/// Whether two collections or boxes need no look: one block is equal to itself,
/// as no value of the language is unequal to itself, and a pair is entered once.
fn known(sides: [[u64; 2]; 2], kind: u64) -> bool {
    let [[a, count], [b, other]] = sides;
    if a == b && count == other {
        return true;
    }
    if !shared(kind) || count == 0 || count != other {
        return false;
    }
    let shared = unsafe { *owners(a) != 0 || *owners(b) != 0 };
    shared && enter([a | u64::from(tables(kind)), b])
}

/// A block is compared as a table or as a sequence, never as both, but the number
/// tells them apart anyway.
#[inline(never)]
fn enter(pair: [u64; 2]) -> bool {
    walks(|walks| {
        let mut entered = walks.entered.take();
        let known = entered.enter(pair);
        walks.entered.set(entered);
        known
    })
}

/// All lanes of a row, for [`Rows::same_lanes`]. Inside other rows the number is
/// less by their depth, which saves an argument in the innermost loop.
const WHOLE: usize = usize::MAX;
/// All lanes but those that hold rows.
const FLAT: usize = WHOLE - NESTING - 1;

/// Equality of two collections or boxes at any depth.
#[cold]
#[inline(never)]
fn same_deep(sides: [[u64; 2]; 2], table: bool) -> bool {
    let mut open = vec![];
    let mut left = Left::all(sides, table);
    loop {
        let [a, b] = left
            .sides
            .map(|[address, count]| unsafe { Rows::read(address, count) });
        if a.len != b.len {
            return false;
        }
        let table = left.table;
        // Tables are looked up again after each lane that was entered.
        let next = left.next(a, &mut |row| {
            a.partner(row, b, table)
                .is_some_and(|other| a.only(row).same_lanes(b.only(other), false, FLAT))
        });
        match next {
            None => {}
            Some(Err(())) => return false,
            Some(Ok((row, lane))) => {
                let Some(other) = a.partner(row, b, table) else {
                    return false;
                };
                let sides = [a.handle(row, lane.at), b.handle(other, lane.at)];
                if !known(sides, lane.kind) {
                    if !left.keep(&mut open, a) {
                        return false;
                    }
                    left = Left::all(sides, tables(lane.kind));
                }
                continue;
            }
        }
        match open.pop() {
            Some(last) => left = last,
            None => return true,
        }
    }
}

/// Add a sequence or box at any depth to a hash: of each row the lanes that hold
/// no rows, and then the others.
#[cold]
#[inline(never)]
fn hash_deep(value: [u64; 2], state: &mut dyn State) {
    let mut open = vec![];
    let start = |value| Left::all([value, [0, 0]], false);
    state.word(value[1]);
    let mut left = start(value);
    loop {
        let [address, count] = left.sides[0];
        let rows = unsafe { Rows::read(address, count) };
        let next = left.next(rows, &mut |row| {
            for lane in lanes(rows.schema).filter(|lane| !walked(lane.kind)) {
                hash_lane(rows, row, lane, state, 0);
            }
            true
        });
        if let Some(Ok((row, lane))) = next {
            let value = rows.handle(row, lane.at);
            state.word(value[1]);
            if value[1] != 0 {
                if !left.keep(&mut open, rows) {
                    return;
                }
                left = start(value);
            }
            continue;
        }
        match open.pop() {
            Some(last) => left = last,
            None => return,
        }
    }
}

/// Equality of two values as their handles, or `None` after a refusal.
#[cfg(test)]
pub(super) fn alike(a: [u64; 2], b: [u64; 2], table: bool) -> Option<bool> {
    let [a, b] = [a, b].map(|[address, count]| unsafe { Rows::read(address, count) });
    let same = a.same(b, table);
    (!refused()).then_some(same)
}

/// Both hashes of the first `lanes` lanes of each row, or `None` after a
/// refusal.
#[cfg(test)]
pub(super) fn hashes([address, count]: [u64; 2], lanes: usize) -> Option<Vec<[u64; 2]>> {
    let keys = unsafe { Rows::read(address, count) }.keys(lanes);
    let hash = |row| [false, true].map(|strong| keys.at(row).hash(strong));
    let all = (0..count as usize).map(hash).collect();
    (!refused()).then_some(all)
}

unsafe fn release_nested(kind: u64, handle: [u64; 2]) {
    let release = if kind == SPAN {
        sequence_i64_v1::nc_seq_i64_release_v1
    } else {
        nc_rows_release_v1
    };
    unsafe { release(handle.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
}

/// Copy a text. Most are too short to be worth a call to the C library.
#[inline]
unsafe fn copy_bytes(from: *const u8, to: *mut u8, count: usize) {
    /// The first and last `N` bytes, which may overlap, read before any write.
    #[inline]
    unsafe fn ends<const N: usize>(from: *const u8, to: *mut u8, count: usize) {
        let last = count - N;
        unsafe {
            let head = from.cast::<[u8; N]>().read();
            let tail = from.add(last).cast::<[u8; N]>().read();
            to.cast::<[u8; N]>().write(head);
            to.add(last).cast::<[u8; N]>().write(tail);
        }
    }
    unsafe {
        match count {
            0 => {}
            1 => to.write(from.read()),
            2..4 => ends::<2>(from, to, count),
            4..8 => ends::<4>(from, to, count),
            8..=16 => ends::<8>(from, to, count),
            17..=32 => ends::<16>(from, to, count),
            _ => ptr::copy_nonoverlapping(from, to, count),
        }
    }
}

/// Reserved arena space under construction.
struct Arena {
    base: *mut u8,
    used: usize,
}

impl Arena {
    /// Copy bytes to the end and return their offset.
    unsafe fn bytes(&mut self, source: *const u8, count: usize) -> u64 {
        let start = self.used;
        if count != 0 {
            unsafe { copy_bytes(source, self.base.add(start), count) };
            self.used += count;
            #[cfg(test)]
            accounting::copied(count);
        }
        start as u64
    }

    /// Zeroed, aligned words at the end, and their offset.
    unsafe fn open(&mut self, words: usize) -> (*mut u64, u64) {
        let start = self.used.next_multiple_of(8);
        self.used = start + words * 8;
        let cells = unsafe { self.base.add(start) }.cast::<u64>();
        unsafe { ptr::write_bytes(cells, 0, words) };
        (cells, start as u64)
    }

    /// Lay out a nested collection and return its zeroed rows and offset.
    unsafe fn nested(&mut self, schema: u64, count: usize) -> (*mut u64, u64) {
        debug_assert_eq!(flags(schema), 0, "shared lanes in an arena");
        let [rows, index] = extents(schema, count).expect("measured extent");
        unsafe {
            let (header, start) = self.open(NESTED_HEADER + rows + index);
            header.write(schema | NESTED);
            header.add(1).write(start);
            (header.add(NESTED_HEADER), start)
        }
    }

    /// Copy the lane at word `at` of `row` into `cell`, laid out as `lane`.
    unsafe fn lane(&mut self, cell: *mut u64, lane: Lane, source: Rows<'_>, row: usize, at: usize) {
        let pair = match lane.kind {
            STRING | BYTES => {
                let bytes = source.bytes(row, at);
                let start = unsafe { self.bytes(bytes.as_ptr(), bytes.len()) };
                [start, bytes.len() as u64]
            }
            SPAN => unsafe { self.span(source.handle(row, at)) },
            SEQUENCE | INDEXED => unsafe { self.collection(lane, source.child(row, at)) },
            kind if shared(kind) => unsafe {
                share([source.word(row, at), source.word(row, at + 1)])
            },
            _ => {
                unsafe { cell.write(source.word(row, at)) };
                #[cfg(test)]
                accounting::copied(8);
                return;
            }
        };
        unsafe { cell.cast::<[u64; 2]>().write(pair) };
    }

    unsafe fn span(&mut self, [address, count]: [u64; 2]) -> [u64; 2] {
        if count == 0 {
            return [0, 0];
        }
        self.used = self.used.next_multiple_of(8);
        let start = unsafe { self.bytes(address as *const u8, count as usize * 8) };
        [start, count]
    }

    unsafe fn collection(&mut self, lane: Lane, source: Rows<'_>) -> [u64; 2] {
        if source.len == 0 {
            return [0, 0];
        }
        let schema = lane.child | if lane.kind == INDEXED { TABLE } else { 0 };
        unsafe {
            let (cells, start) = self.nested(schema, source.len);
            if let Some(texts) = Texts::of(source.schema) {
                let all = 0..source.len;
                // Its size was measured without waste.
                if source.waste == 0 {
                    self.whole(cells, source, all, &texts);
                } else {
                    self.flat(cells, source, all, &texts);
                }
            } else {
                for row in 0..source.len {
                    self.row(cells.add(row * row_width(schema)), schema, source, row);
                }
            }
            let header = cells.sub(NESTED_HEADER);
            index_rows(header, cells, schema, self.base, source.len, source.len, 0);
            [start, source.len as u64]
        }
    }

    /// Copy rows without collections in the arena: the words of each row, then
    /// the bytes of its texts, and an owner for each shared block.
    unsafe fn flat(
        &mut self,
        cells: *mut u64,
        source: Rows<'_>,
        picks: impl Iterator<Item = usize>,
        texts: &Texts,
    ) {
        let width = row_width(source.schema);
        for (at, from) in source.flat_rows(picks).enumerate() {
            unsafe {
                let to = cells.add(at * width);
                ptr::copy_nonoverlapping(from, to, width);
                #[cfg(test)]
                accounting::copied((width - texts.count * 2) * 8);
                for at in texts.places() {
                    let text = source.place(from.add(at).read());
                    let start = self.bytes(text, from.add(at + 1).read() as usize);
                    to.add(at).write(start);
                }
                texts.share(to);
            }
        }
    }

    /// [`Self::flat`] for rows in sequence, with the arena of their source as
    /// it is. That moves all texts by the same distance.
    unsafe fn whole(
        &mut self,
        cells: *mut u64,
        source: Rows<'_>,
        picks: Range<usize>,
        texts: &Texts,
    ) {
        let width = row_width(source.schema);
        unsafe {
            let start = self.bytes(source.arena, source.used);
            let from = source.cells.add(picks.start * width);
            ptr::copy_nonoverlapping(from, cells, picks.len() * width);
            #[cfg(test)]
            accounting::copied((width - texts.count * 2) * 8 * picks.len());
            if start != 0 {
                for row in 0..picks.len() {
                    for at in texts.places() {
                        *cells.add(row * width + at) += start;
                    }
                }
            }
            if texts.owned != 0 {
                for row in 0..picks.len() {
                    texts.share(cells.add(row * width));
                }
            }
        }
    }

    unsafe fn row(&mut self, cells: *mut u64, schema: u64, source: Rows<'_>, row: usize) {
        for lane in lanes(schema) {
            unsafe { self.lane(cells.add(lane.at), lane, source, row, lane.at) };
        }
    }
}

/// The words of rows from `skip` on, which begin at a lane.
struct Part<'a> {
    rows: Rows<'a>,
    skip: usize,
    width: usize,
    /// Where the texts of this part are, unless it holds collections.
    texts: Option<Texts>,
}

impl<'a> Part<'a> {
    fn of(rows: Rows<'a>, skip: usize) -> Self {
        let mut texts = Texts::of(rows.schema);
        if let Some(texts) = &mut texts {
            texts.skip(skip);
        }
        Self {
            rows,
            skip,
            // Rows that do not exist have no schema.
            width: row_width(rows.schema).saturating_sub(skip),
            texts,
        }
    }

    fn lanes(&self) -> impl Iterator<Item = Lane> {
        let skip = self.skip;
        lanes(self.rows.schema).filter(move |lane| lane.at >= skip)
    }

    fn cells(&self, row: usize) -> *const u64 {
        unsafe { self.rows.cells.add(row * row_width(self.rows.schema)) }
    }

    /// Arena bytes that a copy may need.
    fn bytes(&self, row: usize) -> usize {
        match &self.texts {
            Some(texts) => unsafe { texts.bytes(self.cells(row)) },
            None => {
                let bytes = |lane| self.rows.lane_bytes(row, lane);
                self.lanes().map(bytes).sum()
            }
        }
    }
}

impl Arena {
    /// Copy this part of a row.
    unsafe fn part(&mut self, to: *mut u64, part: &Part<'_>, row: usize) {
        unsafe {
            let Some(texts) = &part.texts else {
                for lane in part.lanes() {
                    let cell = to.add(lane.at - part.skip);
                    self.lane(cell, lane, part.rows, row, lane.at);
                }
                return;
            };
            let from = part.cells(row);
            for word in 0..part.width {
                to.add(word).write(from.add(part.skip + word).read());
            }
            #[cfg(test)]
            accounting::copied((part.width - texts.count * 2) * 8);
            for at in texts.places() {
                let text = part.rows.place(from.add(at).read());
                let start = self.bytes(text, from.add(at + 1).read() as usize);
                to.add(at - part.skip).write(start);
            }
            texts.share(from);
        }
    }
}

/// Point free slots of a table at the rows from `first` on, once their keys
/// are in place. Earlier rows are indexed already. `header` is the word that
/// holds the schema. It is marked if the keys turn out to need the strong hash.
unsafe fn index_rows(
    header: *mut u64,
    cells: *mut u64,
    schema: u64,
    arena: *const u8,
    capacity: usize,
    len: usize,
    first: usize,
) {
    if schema & TABLE == 0 {
        return;
    }
    let [words, slots] = extents(schema, capacity).expect("runtime-owned extent");
    let rows = Rows {
        schema,
        len,
        capacity,
        cells,
        arena,
        used: 0,
        nested: true,
        waste: UNKNOWN,
        holds: false,
        borrow: PhantomData,
    };
    // The index follows the cells that `rows` borrows.
    let index = unsafe { slice::from_raw_parts_mut(cells.add(words), slots) };
    let strong = schema & STRONG != 0;
    let weak = if composite(schema) {
        let keys = rows.keys(key_lanes(schema));
        point_from(index, strong, first..len, |row| keys.at(row))
    } else {
        point_from(index, strong, first..len, |row| rows.key(row))
    };
    if weak {
        unsafe { header.write(header.read() | STRONG) };
    }
}

/// Point free slots at these rows, or at all rows up to the last with the
/// strong hash if some key needs it, which is the result.
#[inline(always)]
fn point_from<K: Key>(
    index: &mut [u64],
    strong: bool,
    rows: Range<usize>,
    key: impl Fn(usize) -> K,
) -> bool {
    let len = rows.end;
    let hashes = |strong| {
        let key = &key;
        move |row| (row, key(row).hash(strong))
    };
    let weak = !point(index, strong, rows.map(hashes(strong)));
    if weak {
        index.fill(0);
        point(index, true, (0..len).map(hashes(true)));
    }
    weak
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
    /// Zeroed rows.
    pub(super) fn allocate(schema: u64, count: usize) -> Option<Self> {
        Self::with_capacity(schema, count, count)
    }

    fn with_capacity(schema: u64, count: usize, capacity: usize) -> Option<Self> {
        Self::with_room(schema, count, capacity, 0)
    }

    /// Zeroed rows and an arena of at least `bytes` bytes.
    #[inline]
    fn with_room(schema: u64, count: usize, capacity: usize, bytes: usize) -> Option<Self> {
        if count == 0 {
            return Some(Self([0, 0]));
        }
        let block = Self::zeroed(schema, capacity, if bytes <= INSIDE { bytes } else { 0 });
        if block.is_null() {
            return None;
        }
        let mut block = Self([block as u64, count as u64]);
        (bytes <= INSIDE || block.reserve(bytes)).then_some(block)
    }

    /// The allocation of [`Self::with_room`], or null.
    fn zeroed(schema: u64, capacity: usize, bytes: usize) -> *mut u64 {
        let room = bytes.div_ceil(8);
        let mut schema = schema | (room as u64) << ROOM_AT;
        // Most blocks have a small schema, which has no flags.
        let layout = if entry(schema).is_some() {
            described_layout(&mut schema, capacity)
        } else {
            plain_layout(schema, capacity)
        };
        let Some(layout) = layout.filter(|_| !denied()) else {
            return ptr::null_mut();
        };
        let block = unsafe { alloc::alloc_zeroed(layout) }.cast::<u64>();
        if block.is_null() {
            return block;
        }
        #[cfg(test)]
        accounting::acquire(layout.size());
        unsafe {
            block.write(schema);
            block.add(4).write(capacity as u64);
            if room != 0 {
                let arena = block.cast::<u8>().add(layout.size() - room * 8);
                block.add(1).write(arena as u64);
                block.add(3).write(room as u64 * 8);
            }
        }
        block
    }

    /// Take a published handle, unless its words cannot describe one with
    /// this schema; zero stands for any schema. A table must carry its
    /// index; a sequence may. A rejected handle is not released.
    pub(super) unsafe fn admit(schema: u64, table: bool, handle: [u64; 2]) -> Option<Self> {
        let [address, count] = handle;
        if count == 0 {
            return (address == 0).then(|| Self(handle));
        }
        if address == 0 || address % 8 != 0 {
            return None;
        }
        let fits = |bytes: usize| address.checked_add(bytes as u64).is_some();
        if !fits(HEADER * 8) {
            return None;
        }
        let [found, arena, used, bytes, capacity, _] =
            unsafe { (address as *const [u64; HEADER]).read() };
        let plain = found & !(TABLE | STRONG | HOLDS | ROOM);
        let known = if schema == 0 {
            let small = entry(plain).is_none() && plain & 3 != 0;
            plain & NESTED == 0 && (small || entry(plain).is_some())
        } else {
            plain == schema
        };
        let valid = known
            && (found & TABLE != 0 || !table)
            && count <= capacity
            && usize::try_from(capacity)
                .ok()
                .and_then(|capacity| block_layout(found, capacity))
                .is_some_and(|layout| fits(layout.size()))
            && used <= bytes
            && bytes <= isize::MAX as u64
            && (arena == 0) == (bytes == 0);
        // Lazy: a rejected handle must not become an owner that drops.
        valid.then(|| Self(handle))
    }

    pub(super) fn handle(&self) -> [u64; 2] {
        self.0
    }

    pub(super) fn rows(&self) -> Rows<'_> {
        self.view()
    }

    /// The rows as they are now. The caller stops using them when it changes
    /// the block.
    fn view<'a>(&self) -> Rows<'a> {
        unsafe { Rows::read(self.0[0], self.0[1]) }
    }

    pub(super) fn cell(&self, row: usize, field: usize) -> Option<Cell<'_>> {
        self.rows().cell(row, field)
    }

    fn header(&mut self) -> &mut [u64; HEADER] {
        unsafe { &mut *(self.0[0] as *mut [u64; HEADER]) }
    }

    fn cells(&self) -> *mut u64 {
        unsafe { (self.0[0] as *mut u64).add(HEADER) }
    }

    /// Whether nobody else reads this block, so that it may change.
    fn alone(&mut self) -> bool {
        self.0[1] == 0 || !counted(self.header()[0]) || unsafe { *owners(self.0[0]) == 0 }
    }

    /// Extend the arena, keeping its bytes. A full arena doubles. A refusal
    /// changes nothing.
    fn reserve(&mut self, extra: usize) -> bool {
        let [_, _, used, bytes, ..] = *self.header();
        let [used, bytes] = [used, bytes].map(|n| n as usize);
        if extra <= bytes - used {
            return true;
        }
        let Some(need) = used.checked_add(extra) else {
            return false;
        };
        // A live allocation has at most isize::MAX bytes.
        let grown = need.max(bytes * 2);
        let Some(arena) = self.move_arena(grown) else {
            return false;
        };
        let header = self.header();
        header[1] = arena as u64;
        header[3] = grown as u64;
        true
    }

    /// The words of the allocation, and whether the arena lies in it.
    fn allocation(&mut self) -> (alloc::Layout, bool) {
        let [schema, arena, _, _, capacity, _] = *self.header();
        let layout = block_layout(schema, capacity as usize);
        let layout = layout.expect("runtime-owned extent");
        (layout, inside(self.0[0], arena, layout))
    }

    /// Give the arena an allocation of `bytes` bytes, which are more than now.
    #[cold]
    fn move_arena(&mut self, bytes: usize) -> Option<*mut u8> {
        let [schema, old, used, now, ..] = *self.header();
        let old = old as *mut u8;
        if schema & ROOM == 0 || !self.allocation().1 {
            return unsafe { resize_arena(old, now as usize, bytes) };
        }
        let new = unsafe { resize_arena(ptr::null_mut(), 0, bytes) }?;
        unsafe { ptr::copy_nonoverlapping(old, new, used as usize) };
        #[cfg(test)]
        accounting::copied(used as usize);
        Some(new)
    }

    /// Write into arena space that [`Self::reserve`] provided.
    fn write<R>(&mut self, write: impl FnOnce(&mut Arena) -> R) -> R {
        let header = self.header();
        let mut arena = Arena {
            base: header[1] as *mut u8,
            used: header[2] as usize,
        };
        let result = write(&mut arena);
        self.header()[2] = arena.used as u64;
        result
    }

    /// Room for `count` rows. A full block doubles and rebuilds its index,
    /// which it loses when it continues as a sequence.
    fn reserve_rows(&mut self, count: usize, table: bool) -> bool {
        let rows = self.view();
        let schema = if table {
            rows.schema
        } else {
            rows.schema & !TABLE
        };
        if count <= rows.capacity && schema == rows.schema {
            return true;
        }
        let capacity = count.max(rows.capacity.saturating_mul(2));
        self.rebuild(schema, capacity, 2, |from, to, words| unsafe {
            ptr::copy_nonoverlapping(from, to, words);
        })
    }

    /// Put the rows in this order, which names each of them once, and make a
    /// table a sequence. What the rows hold stays where it is.
    fn reorder(&mut self, order: &[i64]) -> bool {
        let rows = self.view();
        assert_eq!(order.len(), rows.len);
        if rows.len == 0 {
            return true;
        }
        let width = row_width(rows.schema);
        self.rebuild(rows.schema & !TABLE, rows.len, 1, |from, to, _| {
            for (at, &row) in order.iter().enumerate() {
                assert!((row as usize) < order.len());
                // SAFETY: both rows are inside blocks of this many.
                unsafe {
                    let (from, to) = (from.add(row as usize * width), to.add(at * width));
                    (0..width).for_each(|word| to.add(word).write(from.add(word).read()));
                }
            }
        })
    }

    /// Move into an allocation for `capacity` rows and `growth` times the
    /// arena, if that is in the old one. `copy` places that many words of rows.
    /// A refusal changes nothing.
    fn rebuild(
        &mut self,
        schema: u64,
        capacity: usize,
        growth: usize,
        copy: impl FnOnce(*const u64, *mut u64, usize),
    ) -> bool {
        debug_assert!(self.alone());
        let rows = self.view();
        let (old, inside) = self.allocation();
        let [_, arena, used, bytes, _, waste] = *self.header();
        // An arena in the old allocation moves too.
        let room = if inside { bytes as usize * growth } else { 0 };
        let Some(grown) = Self::with_room(schema, rows.len, capacity, room) else {
            return false;
        };
        let mut grown = ManuallyDrop::new(grown);
        let words = rows.len * row_width(schema);
        let header = grown.header();
        if rows.holds {
            header[0] |= HOLDS;
        }
        if inside {
            let from = arena as *const u8;
            unsafe { ptr::copy_nonoverlapping(from, header[1] as *mut u8, used as usize) };
            #[cfg(test)]
            accounting::copied(used as usize);
        } else {
            header[1] = arena;
            header[3] = bytes;
        }
        header[2] = used;
        header[5] = waste;
        unsafe {
            copy(rows.cells, grown.cells(), words);
            alloc::dealloc(self.0[0] as *mut u8, old);
        }
        #[cfg(test)]
        {
            accounting::copied(words * 8);
            accounting::release(old.size());
        }
        self.0 = grown.0;
        self.fill_index(0);
        true
    }

    /// Rewrite the arena when most of it is waste. The bytes written since
    /// the last time pay for the visit of every row.
    fn compact(&mut self) -> bool {
        if self.0[1] == 0 {
            return true;
        }
        let rows = self.view();
        let [_, old, used, capacity, _, waste] = *self.header();
        let width = row_width(rows.schema);
        if waste as usize <= (used as usize / 2).max(rows.len * width * 8) {
            return true;
        }
        let bytes = lanes(rows.schema)
            .filter(|lane| cell_width(lane.kind) == 2)
            .map(|lane| {
                let bytes = |row| rows.stored_bytes(row, lane);
                (0..rows.len).map(bytes).sum::<usize>()
            })
            .sum();
        let Some(base) = (unsafe { resize_arena(ptr::null_mut(), 0, bytes) }) else {
            return false;
        };
        let mut arena = Arena { base, used: 0 };
        let cells = self.cells();
        for row in 0..rows.len {
            for lane in lanes(rows.schema) {
                if cell_width(lane.kind) != 2 || rows.apart(row, lane) {
                    continue;
                }
                unsafe {
                    let cell = cells.add(row * width + lane.at);
                    arena.lane(cell, lane, rows, row, lane.at);
                }
            }
        }
        if !self.allocation().1 {
            unsafe { resize_arena(old as *mut u8, capacity as usize, 0) };
        }
        let header = self.header();
        header[1] = base as u64;
        header[2] = arena.used as u64;
        header[3] = bytes as u64;
        header[5] = 0;
        true
    }

    /// A lane of this exclusively held block and where to write it, after
    /// counting the arena bytes of its present value as waste. A value with its
    /// own allocation is released and leaves an empty lane.
    fn replace(&mut self, row: usize, index: usize) -> Option<(*mut u64, Lane)> {
        debug_assert!(self.alone());
        let rows = self.view();
        let lane = rows.lane(row, index)?;
        let cell = unsafe { self.cells().add(row * row_width(rows.schema) + lane.at) };
        if rows.apart(row, lane) {
            unsafe {
                release_nested(lane.kind, rows.handle(row, lane.at));
                cell.cast::<[u64; 2]>().write([0, 0]);
            }
        } else {
            self.header()[5] += rows.lane_bytes(row, lane) as u64;
        }
        Some((cell, lane))
    }

    /// Put an owned collection into a lane and return the one that was there
    /// as an owner. `None` changes nothing and leaves both where they were.
    fn swap(&mut self, row: usize, index: usize, value: [u64; 2]) -> Option<[u64; 2]> {
        let lane = self.view().lane(row, index)?;
        match lane.kind {
            SPAN => self.exchange::<true>(row, lane, value),
            SEQUENCE | INDEXED => self.exchange::<false>(row, lane, value),
            kind if shared(kind) => self.exchange_shared(row, lane, value),
            _ => None,
        }
    }

    /// [`Self::swap`] for a shared lane.
    fn exchange_shared(&mut self, row: usize, lane: Lane, mut value: [u64; 2]) -> Option<[u64; 2]> {
        debug_assert!(self.alone());
        let rows = self.view();
        let cell = unsafe { self.cells().add(row * row_width(rows.schema) + lane.at) };
        let table = lane.kind == SHARED_INDEXED;
        let given = unsafe { Rows::read(value[0], value[1]) };
        // A table that came without its index has to be laid out again.
        let indexed = if table && given.len != 0 && given.schema & TABLE == 0 {
            Some(Self::laid(given, true)?)
        } else {
            None
        };
        let present = rows.handle(row, lane.at);
        let only = lane.kind == BOX || present[1] == 0 || unsafe { *owners(present[0]) == 0 };
        let taken = if only {
            present
        } else {
            let copy = ManuallyDrop::new(Self::laid(rows.child(row, lane.at), table)?);
            unsafe { *owners(present[0]) -= 1 };
            copy.0
        };
        // Nothing is refused from here on.
        if let Some(indexed) = indexed {
            unsafe { release_nested(lane.kind, value) };
            value = ManuallyDrop::new(indexed).0;
        }
        let mark = if value[1] == 0 { 0 } else { APART };
        unsafe { cell.cast::<[u64; 2]>().write([value[0] | mark, value[1]]) };
        Some(taken)
    }

    /// A copy of a collection for a shared lane, with an index if it is a table.
    fn laid(rows: Rows<'_>, table: bool) -> Option<Self> {
        let schema = rows.schema & !TABLE | if table { TABLE } else { 0 };
        Self::gather(schema, rows, 0..rows.len)
    }

    /// Put a box, or a copy of a collection, into a shared lane. A refusal
    /// changes nothing.
    fn set_shared(&mut self, row: usize, index: usize, kind: u64, value: [u64; 2]) -> bool {
        // The present value may own what is stored, so it has to go last.
        let words = if kind == BOX || value[1] == 0 {
            unsafe { share(value) }
        } else {
            let rows = unsafe { Rows::read(value[0], value[1]) };
            let Some(copy) = Self::laid(rows, kind == SHARED_INDEXED) else {
                return false;
            };
            let [address, count] = ManuallyDrop::new(copy).0;
            [address | APART, count]
        };
        let (cell, _) = self.replace(row, index).expect("the caller has the lane");
        unsafe { cell.cast::<[u64; 2]>().write(words) };
        true
    }

    fn exchange<const WORDS: bool>(
        &mut self,
        row: usize,
        lane: Lane,
        value: [u64; 2],
    ) -> Option<[u64; 2]> {
        let rows = self.view();
        let cell = unsafe { self.cells().add(row * row_width(rows.schema) + lane.at) };
        let present = rows.handle(row, lane.at);
        let apart = rows.apart(row, lane);
        let taken = if apart || present[1] == 0 {
            present
        } else if WORDS {
            let [address, count, refused] = unsafe { sequence_i64_v1::copy_to_grow(present) };
            if refused != 0 {
                return None;
            }
            [address, count]
        } else {
            let child = rows.child(row, lane.at);
            ManuallyDrop::new(Self::copy(child, child.len)?).0
        };
        // Whether the value goes into the arena, and its bytes there.
        let bytes = if value[1] == 0 {
            None
        } else if WORDS {
            Some(value[1] as usize * 8).filter(|&bytes| bytes < SMALL)
        } else {
            let given = unsafe { Rows::read(value[0], value[1]) };
            let table = lane.kind == INDEXED;
            // A table that came without its index has to be laid out again.
            if table && given.schema & TABLE == 0 {
                Some(given.nested_bytes(table))
            } else if given.len < SMALL / 8 {
                Some(given.nested_bytes(table)).filter(|&bytes| bytes < SMALL)
            } else {
                None
            }
        };
        // Growing the arena would move what `rows` views.
        let waste = rows.stored_bytes(row, lane);
        if bytes.is_some_and(|bytes| !self.reserve(bytes + 7)) {
            if !apart {
                unsafe { release_nested(lane.kind, taken) };
            }
            return None;
        }
        self.header()[5] += waste as u64;
        let words = if bytes.is_some() {
            let words = self.write(|arena| unsafe {
                if WORDS {
                    arena.span(value)
                } else {
                    arena.collection(lane, Rows::read(value[0], value[1]))
                }
            });
            unsafe { release_nested(lane.kind, value) };
            words
        } else if value[1] == 0 {
            [0, 0]
        } else {
            self.header()[0] |= HOLDS;
            [value[0] | APART, value[1]]
        };
        unsafe { cell.cast::<[u64; 2]>().write(words) };
        Some(taken)
    }

    /// Copy a value into a lane of this exclusively held block.
    fn set(&mut self, row: usize, index: usize, value: Cell<'_>) -> bool {
        let Some((cell, lane)) = self.replace(row, index) else {
            return false;
        };
        match (lane.kind, value) {
            (STRING, Cell::Text(text)) => self.set_bytes(cell.cast(), text.as_bytes()),
            (BYTES, Cell::Bytes(bytes)) => self.set_bytes(cell.cast(), bytes),
            (STRING | BYTES, _) | (_, Cell::Text(_) | Cell::Bytes(_)) => false,
            (kind, _) if nested(kind) => false,
            (_, Cell::Word(word)) => {
                unsafe { cell.write(word as u64) };
                true
            }
        }
    }

    /// Fill a String or Bytes lane whose old bytes were already counted as
    /// waste.
    fn set_bytes(&mut self, cell: *mut [u64; 2], bytes: &[u8]) -> bool {
        if !self.reserve(bytes.len()) {
            return false;
        }
        let start = self.write(|arena| unsafe { arena.bytes(bytes.as_ptr(), bytes.len()) });
        unsafe { cell.write([start, bytes.len() as u64]) };
        true
    }

    /// [`Self::set_bytes`] with the result of [`replace`].
    fn set_replaced(&mut self, cell: *mut [u64; 2], text: &str, needle: &str, with: &str) -> bool {
        let Some(size) = replaced_size(text, needle, with) else {
            return false;
        };
        if !self.reserve(size) {
            return false;
        }
        let value = self.write(|arena| {
            let start = arena.used;
            // SAFETY: the arena has just got room for `size` bytes.
            let len =
                unsafe { write_replaced(text, needle, with, arena.base.wrapping_add(start), size) };
            arena.used += len;
            [start as u64, len as u64]
        });
        unsafe { cell.write(value) };
        true
    }

    /// Copy a nested collection into a lane of this exclusively held block.
    fn set_nested(&mut self, row: usize, index: usize, handle: [u64; 2]) -> bool {
        if let Some(lane) = self.view().lane(row, index)
            && shared(lane.kind)
        {
            return self.set_shared(row, index, lane.kind, handle);
        }
        let Some((cell, lane)) = self.replace(row, index) else {
            return false;
        };
        let rows = || unsafe { Rows::read(handle[0], handle[1]) };
        let bytes = match lane.kind {
            SPAN if handle[1] == 0 => 0,
            SPAN => handle[1] as usize * 8 + 7,
            SEQUENCE | INDEXED => rows().nested_bytes(lane.kind == INDEXED),
            _ => return false,
        };
        if !self.reserve(bytes) {
            return false;
        }
        let value = self.write(|arena| unsafe {
            if lane.kind == SPAN {
                arena.span(handle)
            } else {
                arena.collection(lane, rows())
            }
        });
        unsafe { cell.cast::<[u64; 2]>().write(value) };
        true
    }

    /// Copy an element, given its lanes as generated code holds them.
    pub(super) fn fill(&mut self, row: usize, mut words: &[u64]) -> bool {
        lanes(self.view().schema).enumerate().all(|(index, lane)| {
            let (value, rest) = words.split_at(cell_width(lane.kind));
            words = rest;
            match (lane.kind, value) {
                (STRING, &[address, bytes]) => {
                    self.set(row, index, Cell::Text(unsafe { text(address, bytes) }))
                }
                (BYTES, &[address, bytes]) => {
                    self.set(row, index, Cell::Bytes(unsafe { raw(address, bytes) }))
                }
                (_, &[address, count]) => self.set_nested(row, index, [address, count]),
                (_, value) => self.set(row, index, Cell::Word(value[0] as i64)),
            }
        })
    }

    /// Copy `rows` into one block with an exact arena.
    pub(super) fn collect<'a, const N: usize>(
        schema: u64,
        count: usize,
        rows: impl Iterator<Item = [Cell<'a>; N]> + Clone,
    ) -> Option<Self> {
        let bytes = rows.clone().try_fold(0usize, |n, row| {
            n.checked_add(row.iter().map(|cell| cell.bytes()).sum())
        })?;
        let mut block = Self::with_room(schema, count, count, bytes)?;
        if count == 0 {
            return Some(block);
        }
        let width = row_width(schema);
        let lanes: [_; N] = std::array::from_fn(|index| lane(schema, index));
        let cells = block.cells();
        let stored = block.write(|arena| {
            rows.enumerate().all(|(at, row)| {
                lanes.iter().zip(row).all(|(lane, value)| {
                    let Some(lane) = lane else { return true };
                    let cell = unsafe { cells.add(at * width + lane.at) };
                    let bytes = match (lane.kind, value) {
                        (STRING, Cell::Text(text)) => text.as_bytes(),
                        (BYTES, Cell::Bytes(bytes)) => bytes,
                        (kind, Cell::Word(word)) if cell_width(kind) == 1 => {
                            unsafe { cell.write(word as u64) };
                            return true;
                        }
                        _ => return false,
                    };
                    unsafe {
                        let start = arena.bytes(bytes.as_ptr(), bytes.len());
                        cell.cast::<[u64; 2]>().write([start, bytes.len() as u64]);
                    }
                    true
                })
            })
        });
        if !stored {
            return None;
        }
        block.fill_index(0);
        Some(block)
    }

    /// Copy rows in sequence into a block.
    fn slice(rows: Rows<'_>, part: Range<usize>) -> Option<Self> {
        let schema = rows.schema & !TABLE;
        let bulk = if part.is_empty() {
            None
        } else {
            rows.in_bulk(&part)
        };
        let Some((texts, waste)) = bulk else {
            return Self::gather(schema, rows, part);
        };
        let mut block = Self::with_room(schema, part.len(), part.len(), rows.used)?;
        block.header()[5] = waste as u64;
        let cells = block.cells();
        block.write(|arena| unsafe { arena.whole(cells, rows, part, &texts) });
        Some(block)
    }

    /// Copy the picked rows into one block with an exact arena.
    fn gather(
        schema: u64,
        source: Rows<'_>,
        picks: impl Iterator<Item = usize> + Clone,
    ) -> Option<Self> {
        let count = picks.clone().count();
        let texts = Texts::of(source.schema);
        let bytes = source.picked_bytes(picks.clone(), texts.as_ref())?;
        let mut block = Self::with_room(schema, count, count, bytes)?;
        if count != 0 {
            block.append_reserved(0, source, picks, texts.as_ref());
            block.fill_index(0);
        }
        Some(block)
    }

    /// Copy the picked rows to the zeroed rows from `first` on.
    fn append(
        &mut self,
        first: usize,
        source: Rows<'_>,
        picks: impl Iterator<Item = usize> + Clone,
    ) -> bool {
        let texts = Texts::of(source.schema);
        let bytes = source.picked_bytes(picks.clone(), texts.as_ref());
        if !bytes.is_some_and(|bytes| self.reserve(bytes)) {
            return false;
        }
        self.append_reserved(first, source, picks, texts.as_ref());
        true
    }

    /// [`Self::append`] for every row of the source.
    fn append_all(&mut self, first: usize, source: Rows<'_>) -> bool {
        let all = 0..source.len;
        let Some((texts, waste)) = source.in_bulk(&all) else {
            return self.append(first, source, all);
        };
        if !self.reserve(source.used) {
            return false;
        }
        self.header()[5] += waste as u64;
        let cells = unsafe { self.cells().add(first * row_width(source.schema)) };
        self.write(|arena| unsafe { arena.whole(cells, source, all, &texts) });
        true
    }

    /// [`Self::append`] after its arena bytes were reserved.
    fn append_reserved(
        &mut self,
        first: usize,
        source: Rows<'_>,
        picks: impl Iterator<Item = usize>,
        texts: Option<&Texts>,
    ) {
        if let Some(texts) = texts {
            let cells = unsafe { self.cells().add(first * row_width(source.schema)) };
            return self.write(|arena| unsafe { arena.flat(cells, source, picks, texts) });
        }
        let schema = self.view().schema;
        let cells = self.cells();
        self.write(|arena| {
            for (at, row) in picks.enumerate() {
                unsafe {
                    let cells = cells.add((first + at) * row_width(schema));
                    arena.row(cells, schema, source, row);
                }
            }
        });
    }

    /// Copy a whole collection, with room for `spare` more rows.
    fn copy(rows: Rows<'_>, spare: usize) -> Option<Self> {
        let capacity = rows.len.checked_add(spare)?;
        let whole = !rows.nested && !rows.holds;
        let bytes = if whole { rows.used } else { 0 };
        let mut block = Self::with_room(rows.schema, rows.len, capacity, bytes)?;
        if rows.len == 0 {
            return Some(block);
        }
        if !whole {
            if spare != 0 && !block.reserve(rows.payload().checked_mul(2)?) {
                return None;
            }
            if !block.append_all(0, rows) {
                return None;
            }
            block.fill_index(0);
            return Some(block);
        }
        let words = rows.len * row_width(rows.schema);
        #[cfg(test)]
        accounting::copied(words * 8);
        // Rows hold no pointers, so they and an equal index copy as they are.
        unsafe { ptr::copy_nonoverlapping(rows.cells, block.cells(), words) };
        block.write(|arena| unsafe { arena.bytes(rows.arena, rows.used) });
        // The copy has the same waste, which `compact` must see. Only empty and
        // nested collections do not know theirs.
        block.header()[5] = rows.waste as u64;
        let index = rows.index();
        let [words, slots] = extents(rows.schema, capacity)?;
        if index.len() == slots {
            let target = unsafe { block.cells().add(words) };
            unsafe { ptr::copy_nonoverlapping(index.as_ptr(), target, slots) };
        } else {
            block.fill_index(0);
        }
        Some(block)
    }

    fn fill_index(&mut self, first: usize) {
        let rows = self.view();
        unsafe {
            index_rows(
                self.0[0] as *mut u64,
                self.cells(),
                rows.schema,
                rows.arena,
                rows.capacity,
                rows.len,
                first,
            )
        };
    }

    /// [`Self::fill_index`] of a new table, from the hashes of its keys.
    fn index_new(&mut self, strong: bool, hashes: impl Iterator<Item = u64>) {
        let rows = self.view();
        let [words, slots] = extents(rows.schema, rows.capacity).expect("runtime-owned extent");
        // SAFETY: the index follows the cells.
        let index = unsafe { slice::from_raw_parts_mut(self.cells().add(words), slots) };
        let done = point(index, strong, hashes.enumerate());
        if strong || !done {
            self.header()[0] |= STRONG;
        }
        if !done {
            index.fill(0);
            self.fill_index(0);
        }
    }

    /// The row of `key` in this table, appended with a zeroed value if it is
    /// new. `None` leaves the table as it was.
    fn place(&mut self, schema: u64, key: Cell<'_>) -> Option<usize> {
        let find = |table: Rows<'_>| table.find(key);
        let store = |block: &mut Self, row| block.set(row, 0, key);
        self.place_by(schema, key.bytes(), find, store)
    }

    /// [`Self::place`] for a [`composite`] key.
    fn place_lanes(&mut self, schema: u64, key: Lanes<'_, '_>) -> Option<usize> {
        let Lanes {
            of: keys,
            row: from,
        } = key;
        let bytes = keys.bytes(from);
        let find = |table: Rows<'_>| table.find_lanes(key);
        let store = |block: &mut Self, row: usize| {
            let cells = unsafe { block.cells().add(row * row_width(schema)) };
            block.reserve(bytes) && {
                block.write(|arena| {
                    for lane in keys.lanes().filter(|lane| lane.kind != SHARED) {
                        unsafe { arena.lane(cells.add(lane.at), lane, keys.rows, from, lane.at) };
                    }
                });
                // The program may go on to change a sequence that it passes.
                for (index, lane) in keys.lanes().enumerate() {
                    let value = || keys.rows.handle(from, lane.at);
                    if lane.kind == SHARED && !block.set_shared(row, index, SHARED, value()) {
                        refuse();
                    }
                }
                true
            }
        };
        self.place_by(schema, bytes, find, store)
    }

    /// `store` cannot fail once the bytes of the key are reserved, except as
    /// [`refused`] says.
    #[inline(always)]
    fn place_by(
        &mut self,
        schema: u64,
        bytes: usize,
        find: impl Fn(Rows<'_>) -> Option<usize>,
        store: impl Fn(&mut Self, usize) -> bool,
    ) -> Option<usize> {
        let len = self.0[1] as usize;
        if len == 0 {
            let mut block = Self::allocate(schema | TABLE, 1)?;
            if !store(&mut block, 0) {
                return None;
            }
            block.fill_index(0);
            *self = block;
            return Some(0);
        }
        if let Some(row) = find(self.view()) {
            return Some(row);
        }
        if !self.reserve_rows(len.checked_add(1)?, true) || !self.reserve(bytes) {
            return None;
        }
        self.0[1] += 1;
        let stored = store(self, len);
        debug_assert!(stored);
        self.fill_index(len);
        Some(len)
    }

    /// Remove one row of a table; later rows keep their order.
    fn remove(&mut self, row: usize) {
        debug_assert!(self.alone());
        let rows = self.view();
        if rows.len == 1 {
            *self = Self([0, 0]);
            return;
        }
        let waste = if rows.holds {
            rows.stored(row)
        } else {
            rows.row_bytes(row)
        };
        self.header()[5] += waste as u64;
        if rows.holds {
            unsafe { rows.release_apart(row) };
        }
        let width = row_width(rows.schema);
        let cells = self.cells();
        let [words, slots] = extents(rows.schema, rows.capacity).expect("runtime-owned extent");
        let last = rows.len - 1;
        unsafe {
            let hole = cells.add(row * width);
            ptr::copy(hole.add(width), hole, (last - row) * width);
            ptr::write_bytes(cells.add(last * width), 0, width);
            ptr::write_bytes(cells.add(words), 0, slots);
        }
        #[cfg(test)]
        accounting::copied((last - row) * width * 8);
        self.0[1] -= 1;
        self.fill_index(0);
    }

    /// Append one item to a `Seq Bytes` that the host makes.
    pub(super) fn push_bytes(&mut self, bytes: &[u8]) -> bool {
        /// A descriptor entry of one `BYTES` lane.
        static LAYOUT: [u8; 10] = [1, 0, 2, 0, BYTES as u8, 0, 0, 0, 0, 0];
        let row = self.0[1] as usize;
        self.grow(LAYOUT.as_ptr() as u64, 1) && self.set(row, 0, Cell::Bytes(bytes))
    }

    /// Append the rows of a sequence that does not lie in this block.
    fn extend(&mut self, part: Rows<'_>) -> bool {
        if part.len == 0 {
            return true;
        }
        let len = self.0[1] as usize;
        if len == 0 {
            let copy = Self::gather(part.schema & !TABLE, part, 0..part.len);
            return copy.map(|copy| *self = copy).is_some();
        }
        let Some(count) = len.checked_add(part.len) else {
            return false;
        };
        if !self.reserve_rows(count, false) || !self.append_all(len, part) {
            return false;
        }
        self.0[1] = count as u64;
        true
    }

    /// Add zeroed rows to a sequence that has room for them.
    #[inline]
    fn extended(&mut self, added: u64) -> bool {
        if self.0[1] == 0 {
            return false;
        }
        let [schema, _, _, _, capacity, _] = *self.header();
        let count = self.0[1].saturating_add(added);
        let fits = schema & TABLE == 0 && count <= capacity;
        if fits {
            self.0[1] = count;
        }
        fits
    }

    /// Add zeroed rows. A refusal changes nothing.
    fn grow(&mut self, schema: u64, added: usize) -> bool {
        let len = self.0[1] as usize;
        let Some(count) = len.checked_add(added) else {
            return false;
        };
        if len == 0 && added != 0 {
            // A sequence that grows once usually grows again.
            let texts = lanes(schema).any(|lane| matches!(lane.kind, STRING | BYTES));
            let room = if texts { 64 } else { 0 };
            let grown = Self::with_room(schema, added, added.max(4), room);
            return grown.map(|grown| *self = grown).is_some();
        }
        if !self.reserve_rows(count, false) {
            return false;
        }
        self.0[1] = count as u64;
        true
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

    /// [`Self::table`] of entries with any lanes, whose layout is that of the
    /// table.
    pub(super) fn index(entries: Rows<'_>) -> Option<Self> {
        let picks = if entries.len != 0 && composite(entries.schema) {
            entries.last_of_keys()?
        } else {
            // Equal keys have equal bytes, so the last row serves both parts.
            let numbered = (0..entries.len).map(|row| [entries.key(row), Cell::Word(row as i64)]);
            distinct(entries.len, numbered, |old, new| *old = new)?
        };
        let picks = picks.iter().map(|row| match row[1] {
            Cell::Word(row) => row as usize,
            _ => unreachable!("rows are numbered"),
        });
        Self::gather(entries.schema | TABLE, entries, picks)
    }

    /// [`Self::index`] for a table of this schema with a [`composite`] key.
    /// The entries have its lanes, but may have another schema. It hashes each
    /// key once, and only programs that build such tables contain it.
    fn index_lanes(schema: u64, entries: Rows<'_>) -> Option<Self> {
        let keys = entries.keys(key_lanes(schema));
        let mut groups = Groups::default();
        // The last row of each key, which has the same key as its first.
        let mut last: Vec<usize> = Vec::new();
        for row in 0..entries.len {
            let group = groups.of(keys.at(row), row)?;
            if group == last.len() {
                last.try_reserve(1).ok()?;
                last.push(row);
            } else {
                last[group] = row;
            }
        }
        let texts = Texts::of(entries.schema);
        let picks = last.iter().copied();
        let bytes = entries.picked_bytes(picks.clone(), texts.as_ref())?;
        let mut block = Self::with_room(schema | TABLE, last.len(), last.len(), bytes)?;
        if !last.is_empty() {
            block.append_reserved(0, entries, picks, texts.as_ref());
            block.index_new(groups.strong, groups.all.iter().map(|group| group.hash));
        }
        Some(block)
    }

    /// How often each item occurs, in the order of the first ones. An item is
    /// the key of a row of this schema, which ends with the count.
    fn count(schema: u64, items: Rows<'_>) -> Option<Self> {
        let keys = items.keys(key_lanes(schema));
        let mut groups = Groups::default();
        let mut bytes = 0usize;
        for row in 0..items.len {
            let known = groups.all.len();
            if groups.of(keys.at(row), row)? == known {
                bytes = bytes.checked_add(keys.bytes(row))?;
            }
        }
        let count = groups.all.len();
        let mut block = Self::with_room(schema | TABLE, count, count, bytes)?;
        if count == 0 {
            return Some(block);
        }
        let total = lane(schema, keys.lanes)?.at;
        let (cells, stride) = (block.cells(), row_width(schema));
        block.write(|arena| {
            for (at, group) in groups.all.iter().enumerate() {
                unsafe {
                    let cell = cells.add(at * stride);
                    for lane in keys.lanes() {
                        arena.lane(cell.add(lane.at), lane, items, group.first, lane.at);
                    }
                    cell.add(total).write(group.count as u64);
                }
            }
        });
        block.index_new(groups.strong, groups.all.iter().map(|group| group.hash));
        Some(block)
    }

    /// The table from each key to the sequence of its values, in order.
    fn group(schema: u64, entries: Rows<'_>) -> Option<Self> {
        if composite(schema) {
            let keys = entries.keys(key_lanes(schema));
            let store = |arena: &mut Arena, cell: *mut u64, row| unsafe {
                for lane in keys.lanes() {
                    arena.lane(cell.add(lane.at), lane, entries, row, lane.at);
                }
            };
            let skip = keys.width();
            return Self::group_by(
                schema,
                entries,
                [keys.lanes, skip],
                |row| keys.at(row),
                store,
            );
        }
        let key = lane(schema, 0)?;
        let store =
            |arena: &mut Arena, cell, row| unsafe { arena.lane(cell, key, entries, row, 0) };
        let skip = cell_width(key.kind);
        Self::group_by(schema, entries, [1, skip], |row| entries.key(row), store)
    }

    /// [`Self::group`] by a key with this many lanes and words. `store` copies
    /// that of a row into a cell.
    #[inline(always)]
    fn group_by<K: Key>(
        schema: u64,
        entries: Rows<'_>,
        [key_lanes, skip]: [usize; 2],
        key: impl Fn(usize) -> K,
        store: impl Fn(&mut Arena, *mut u64, usize),
    ) -> Option<Self> {
        let mut members: Vec<usize> = Vec::new();
        members.try_reserve_exact(entries.len).ok()?;
        let mut groups = Groups::default();
        for row in 0..entries.len {
            members.push(groups.of(key(row), row)?);
        }
        let (strong, mut groups) = (groups.strong, groups.all);
        let mut block = Self::allocate(schema | TABLE, groups.len())?;
        if groups.is_empty() {
            return Some(block);
        }
        let values = lane(schema, key_lanes)?;
        if values.kind == SHARED {
            block.group_shared(entries, &members, &groups, values, [key_lanes, skip])?;
            block.index_new(strong, groups.iter().map(|group| group.hash));
            return Some(block);
        }
        let from = row_width(entries.schema);
        let width = from - skip;
        // Values without storage of their own are copied as they are.
        let words =
            values.kind == SPAN || lanes(values.child).all(|lane| cell_width(lane.kind) == 1);
        let framing = groups.len().checked_mul(NESTED_HEADER * 8 + 7)?;
        let rows = entries.len.checked_mul(width * 8)?;
        let bytes = framing.checked_add(rows)?.checked_add(entries.payload())?;
        if !block.reserve(bytes) {
            return None;
        }
        let cells = block.cells();
        let stride = row_width(schema);
        block.write(|arena| unsafe {
            for (at, group) in groups.iter_mut().enumerate() {
                let count = &group.count;
                let cell = cells.add(at * stride);
                store(arena, cell, group.first);
                let (rows, start, items) = if values.kind == SPAN {
                    let (rows, start) = arena.open(*count * width);
                    (rows, start, *count * width)
                } else {
                    let (rows, start) = arena.nested(values.child, *count);
                    (rows, start, *count)
                };
                group.next = rows;
                let value = cell.add(values.at).cast::<[u64; 2]>();
                value.write([start, items as u64]);
            }
            for (row, &group) in members.iter().enumerate() {
                let next = &mut groups[group].next;
                let cell = *next;
                *next = cell.add(width);
                if words {
                    let values = entries.cells.add(row * from + skip);
                    for at in 0..width {
                        cell.add(at).write(values.add(at).read());
                    }
                } else {
                    for lane in lanes(values.child) {
                        arena.lane(cell.add(lane.at), lane, entries, row, skip + lane.at);
                    }
                }
            }
        });
        block.index_new(strong, groups.iter().map(|group| group.hash));
        Some(block)
    }

    /// Fill the rows of [`Self::group`] if each sequence of values is a block.
    fn group_shared<K>(
        &mut self,
        entries: Rows<'_>,
        members: &[usize],
        groups: &[Group<K>],
        values: Lane,
        [key_lanes, skip]: [usize; 2],
    ) -> Option<()> {
        let keys = entries.keys(key_lanes);
        let mut bytes: Vec<usize> = Vec::new();
        bytes.try_reserve_exact(groups.len()).ok()?;
        bytes.resize(groups.len(), 0);
        for (row, &group) in members.iter().enumerate() {
            let value = lanes(entries.schema).skip(key_lanes);
            bytes[group] += value
                .map(|lane| entries.lane_bytes(row, lane))
                .sum::<usize>();
        }
        if !self.reserve(groups.iter().map(|group| keys.bytes(group.first)).sum()) {
            return None;
        }
        let stride = row_width(self.view().schema);
        let cells = self.cells();
        for (at, group) in groups.iter().enumerate() {
            let rows = Self::with_room(values.child, group.count, group.count, bytes[at])?;
            let [address, count] = ManuallyDrop::new(rows).0;
            unsafe {
                let cell = cells.add(at * stride);
                self.write(|arena| {
                    for lane in keys.lanes() {
                        arena.lane(cell.add(lane.at), lane, entries, group.first, lane.at);
                    }
                });
                let value = cell.add(values.at).cast::<[u64; 2]>();
                value.write([address | APART, count]);
            }
        }
        let mut next: Vec<usize> = Vec::new();
        next.try_reserve_exact(groups.len()).ok()?;
        next.resize(groups.len(), 0);
        let width = row_width(values.child);
        for (row, &group) in members.iter().enumerate() {
            let handle = self.view().handle(group, values.at);
            let mut rows = ManuallyDrop::new(Self(handle));
            let cell = unsafe { rows.cells().add(next[group] * width) };
            next[group] += 1;
            rows.write(|arena| {
                for lane in lanes(values.child) {
                    unsafe { arena.lane(cell.add(lane.at), lane, entries, row, skip + lane.at) };
                }
            });
        }
        Some(())
    }

    /// Each left row with every right row of its key, in the order of both. Both
    /// begin with a [`composite`] key of this many lanes, or with one word or
    /// String if there are none. The right part of a row leaves the key out. If
    /// `optional`, a tag precedes that part, and a left row without a
    /// match stays, with zeros there.
    fn matched(
        schema: u64,
        left: Rows<'_>,
        right: Rows<'_>,
        lanes: usize,
        optional: bool,
    ) -> Option<Self> {
        if left.len == 0 || right.len == 0 && !optional {
            return Some(Self([0, 0]));
        }
        if lanes != 0 {
            let keys = [left, right].map(|rows| rows.keys(lanes));
            let key = |side: usize, row| keys[side].at(row);
            return Self::matched_by(schema, left, right, keys[0].width(), optional, key);
        }
        let kind = key_kind(left.schema);
        let key = |side, row| {
            if side == 0 {
                left.key(row)
            } else {
                right.key(row)
            }
        };
        Self::matched_by(schema, left, right, cell_width(kind), optional, key)
    }

    /// [`Self::matched`] by a key of `skip` words.
    #[inline(always)]
    fn matched_by<K: Key>(
        schema: u64,
        left: Rows<'_>,
        right: Rows<'_>,
        skip: usize,
        optional: bool,
        key: impl Fn(usize, usize) -> K,
    ) -> Option<Self> {
        let (left, right) = (Part::of(left, 0), Part::of(right, skip));
        // From each right row: the next one of its key, counted from one, and
        // the arena bytes from it to the last. Going backwards, a group starts
        // with the row that was added last.
        let mut chain: Vec<[usize; 2]> = Vec::new();
        chain.try_reserve_exact(right.rows.len).ok()?;
        chain.resize(right.rows.len, [0, 0]);
        let mut groups = Groups::default();
        for row in (0..right.rows.len).rev() {
            let group = groups.of(key(1, row), row)?;
            let group = &mut groups.all[group];
            let (next, rest) = if group.count == 1 {
                (0, 0)
            } else {
                (group.first + 1, chain[group.first][1])
            };
            chain[row] = [next, rest.checked_add(right.bytes(row))?];
            group.first = row;
        }
        // The first match of each left row, counted from one.
        let mut first: Vec<usize> = Vec::new();
        first.try_reserve_exact(left.rows.len).ok()?;
        let (mut count, mut bytes) = (0usize, 0usize);
        for row in 0..left.rows.len {
            let (start, matches) = match groups.find(key(0, row)) {
                Some(group) => (group.first + 1, group.count),
                None => (0, 0),
            };
            first.push(start);
            let rows = matches.max(optional.into());
            count = count.checked_add(rows)?;
            bytes = bytes.checked_add(left.bytes(row).checked_mul(rows)?)?;
            if start != 0 {
                bytes = bytes.checked_add(chain[start - 1][1])?;
            }
        }
        let mut block = Self::with_room(schema, count, count, bytes)?;
        if count == 0 {
            return Some(block);
        }
        let stride = row_width(schema);
        let known = left.width + usize::from(optional) + right.width;
        assert!(right.rows.len == 0 || known == stride);
        let mut cell = block.cells();
        block.write(|arena| unsafe {
            for (row, &start) in first.iter().enumerate() {
                if start == 0 && optional {
                    arena.part(cell, &left, row);
                    cell = cell.add(stride);
                }
                let mut at = start;
                while at != 0 {
                    arena.part(cell, &left, row);
                    let mut to = cell.add(left.width);
                    if optional {
                        to.write(1);
                        to = to.add(1);
                    }
                    arena.part(to, &right, at - 1);
                    cell = cell.add(stride);
                    at = chain[at - 1][0];
                }
            }
        });
        Some(block)
    }

    /// The rows in ascending order. Equal rows keep their order.
    fn sorted(rows: Rows<'_>) -> Option<Self> {
        let schema = rows.schema & !TABLE;
        let mut all = lanes(rows.schema);
        let (Some(Lane { kind, .. }), None) = (all.next(), all.next()) else {
            return Self::gather(schema, rows, picked(&order(rows)?));
        };
        // Numbers need no row numbers, because equal ones are the same, except
        // for the two zeros.
        if rows.len == 0 || !matches!(kind, F64 | INT | RUNE) {
            return Self::gather(schema, rows, picked(&order(rows)?));
        }
        let block = Self::with_room(schema, rows.len, rows.len, 0)?;
        #[cfg(test)]
        accounting::copied(rows.len * 8);
        let source = unsafe { slice::from_raw_parts(rows.cells, rows.len) };
        let words = unsafe { slice::from_raw_parts_mut(block.cells(), rows.len) };
        for (to, &word) in words.iter_mut().zip(source) {
            *to = sortable(kind, word);
        }
        words.sort_unstable();
        if kind != F64 {
            words.iter_mut().for_each(|word| *word ^= SIGN);
            return Some(block);
        }
        let first = words.partition_point(|&key| key < SIGN);
        let count = words[first..].partition_point(|&key| key == SIGN);
        for word in words.iter_mut() {
            *word = if *word & SIGN == 0 {
                !*word
            } else {
                *word ^ SIGN
            };
        }
        if count != 0 {
            let zeros = source.iter().filter(|&&word| word & !SIGN == 0);
            for (to, &zero) in words[first..][..count].iter_mut().zip(zeros) {
                *to = zero;
            }
        }
        Some(block)
    }

    /// The concatenation of a sequence of sequences.
    fn flatten(parts: Rows<'_>) -> Option<Self> {
        if parts.len == 0 {
            return Some(Self([0, 0]));
        }
        let part = |row| parts.child(row, 0);
        let sum = |of: fn(Rows<'_>) -> usize| {
            (0..parts.len).try_fold(0usize, |n, row| n.checked_add(of(part(row))))
        };
        let count = sum(|part| part.len)?;
        let mut block = Self::allocate(lane(parts.schema, 0)?.child, count)?;
        if count == 0 {
            return Some(block);
        }
        if !block.reserve(sum(|part| part.payload())?) {
            return None;
        }
        let mut at = 0;
        for row in 0..parts.len {
            let part = part(row);
            if !block.append_all(at, part) {
                return None;
            }
            at += part.len;
        }
        Some(block)
    }
}

/// One group of rows with equal keys.
struct Group<K> {
    key: K,
    hash: u64,
    first: usize,
    count: usize,
    /// Where its next value goes.
    next: *mut u64,
}

/// Groups in the order of their first rows. The index grows with them, because
/// there are often far fewer groups than rows.
struct Groups<K> {
    all: Vec<Group<K>>,
    /// The upper half of a hash and the number of its group from one, or zero.
    /// Most other keys differ in that half, so their groups are not read.
    index: Vec<u64>,
    /// Which hash the groups have, as for a table.
    strong: bool,
}

const HALF: u64 = 0xffff_ffff;

impl<K> Default for Groups<K> {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            index: Vec::new(),
            strong: false,
        }
    }
}

impl<K: Key> Groups<K> {
    /// Count a row in the group of its key.
    fn of(&mut self, key: K, row: usize) -> Option<usize> {
        if self.all.len() * 2 >= self.index.len() {
            self.grow()?;
        }
        let (hash, slot) = loop {
            let hash = key.hash(self.strong);
            match self.probe(key, hash) {
                Ok(at) => {
                    self.all[at].count += 1;
                    return Some(at);
                }
                Err(Some(slot)) => break (hash, slot),
                Err(None) => self.strengthen(),
            }
        };
        let at = self.all.len();
        self.all.try_reserve(1).ok()?;
        self.all.push(Group {
            key,
            hash,
            first: row,
            count: 1,
            next: ptr::null_mut(),
        });
        self.index[slot] = hash & !HALF | (at as u64 + 1);
        Some(at)
    }

    /// As the function [`probe`], for groups.
    fn probe(&self, key: K, hash: u64) -> Result<usize, Option<usize>> {
        for slot in places(self.index.len(), hash, self.strong) {
            let entry = self.index[slot];
            if entry == 0 {
                return Err(Some(slot));
            }
            let at = (entry & HALF) as usize - 1;
            if entry & !HALF == hash & !HALF && self.all[at].key.same(key) {
                return Ok(at);
            }
        }
        Err(None)
    }

    fn find(&self, key: K) -> Option<&Group<K>> {
        let at = self.probe(key, key.hash(self.strong)).ok()?;
        Some(&self.all[at])
    }

    #[cold]
    fn grow(&mut self) -> Option<()> {
        let slots = (self.index.len() * 4).max(64);
        // The number of a group has half a word.
        if slots as u64 > HALF {
            return None;
        }
        let mut index = Vec::new();
        index.try_reserve_exact(slots).ok()?;
        index.resize(slots, 0);
        self.index = index;
        if !self.point() {
            self.strengthen();
        }
        Some(())
    }

    /// Index all groups, if each finds a slot that is near enough.
    fn point(&mut self) -> bool {
        for (at, group) in self.all.iter().enumerate() {
            let mut places = places(self.index.len(), group.hash, self.strong);
            let Some(slot) = places.find(|&slot| self.index[slot] == 0) else {
                return false;
            };
            self.index[slot] = group.hash & !HALF | (at as u64 + 1);
        }
        true
    }

    #[cold]
    fn strengthen(&mut self) {
        self.strong = true;
        for group in &mut self.all {
            group.hash = group.key.hash(true);
        }
        self.index.fill(0);
        self.point();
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
    let mut strong = false;
    for row in rows {
        let find = |index: &[u64], strong| {
            let same = |at: usize| entries[at][0] == row[0];
            probe(index, hash(row[0], strong), strong, same)
        };
        let mut found = find(&index, strong);
        if found == Err(None) {
            strong = true;
            index.fill(0);
            let keys = entries.iter().map(|entry| hash(entry[0], true));
            point(&mut index, true, keys.enumerate());
            found = find(&index, true);
        }
        match found {
            Ok(at) => merge(&mut entries[at][1], row[1]),
            Err(slot) => {
                entries.push(row);
                index[slot?] = entries.len() as u64;
            }
        }
    }
    Some(entries)
}

/// `(address, count, refused)`.
pub(super) unsafe fn publish(block: Option<Block>, out: *mut u64) -> u32 {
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

/// [`publish`] for a block that comes from looking up keys of any type.
unsafe fn publish_keyed(block: Option<Block>, out: *mut u64) -> u32 {
    let refused = refused();
    unsafe { publish(block.filter(|_| !refused), out) }
}

unsafe fn raw<'a>(address: u64, bytes: u64) -> &'a [u8] {
    if bytes == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) }
    }
}

/// The words of a loan. An empty one has a zero address, as owners do.
fn loan(bytes: &[u8]) -> [u64; 2] {
    if bytes.is_empty() {
        [0, 0]
    } else {
        [bytes.as_ptr() as u64, bytes.len() as u64]
    }
}

pub(super) unsafe fn text<'a>(address: u64, bytes: u64) -> &'a str {
    // A verified loan always views a complete string, which was checked where
    // its bytes entered the program.
    let bytes = unsafe { raw(address, bytes) };
    debug_assert!(str::from_utf8(bytes).is_ok());
    unsafe { str::from_utf8_unchecked(bytes) }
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
    if rows.holds && flags(rows.schema) & BOXED != 0 {
        unsafe {
            share([address, count]);
            out.cast::<[u64; 3]>().write([address, count, 0]);
        }
        return 0;
    }
    unsafe { publish(Block::copy(rows, 0), out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_release_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    #[cfg(test)]
    accounting::release_call();
    if count != 0 {
        let block = address as *mut u64;
        let schema = unsafe { block.read() };
        if schema & HOLDS != 0 {
            if counted(schema) {
                unsafe { release_counted(address, count) };
                return 0;
            }
            let rows = unsafe { Rows::read(address, count) };
            for lane in lanes(rows.schema) {
                for row in (0..rows.len).filter(|&row| rows.apart(row, lane)) {
                    unsafe { release_nested(lane.kind, rows.handle(row, lane.at)) };
                }
            }
        }
        unsafe { free(block, plain_layout) };
    }
    0
}

/// Return the allocations of a block whose rows own nothing else.
#[inline(always)]
unsafe fn free(block: *mut u64, layout: impl Fn(u64, usize) -> Option<alloc::Layout>) {
    let [schema, arena, _, bytes, capacity, _] = unsafe { block.cast::<[u64; HEADER]>().read() };
    let layout = layout(schema, capacity as usize).expect("runtime-owned extent");
    if !inside(block as u64, arena, layout) {
        unsafe { resize_arena(arena as *mut u8, bytes as usize, 0) };
    }
    unsafe { alloc::dealloc(block.cast(), layout) };
    #[cfg(test)]
    accounting::release(layout.size());
}

/// End one owner of a [`counted`] block. Blocks without owners wait in a list
/// that uses two words of their own headers: the bytes in the arena become the
/// number of rows, and the waste the next block. So this needs no memory, and
/// the depth of a value costs no stack.
#[cold]
unsafe fn release_counted(address: u64, count: u64) {
    let mut ended = 0;
    let end = |address: u64, count: u64, ended: &mut u64| unsafe {
        let owners = owners(address);
        if *owners != 0 {
            *owners -= 1;
            return;
        }
        let header = address as *mut u64;
        header.add(2).write(count);
        header.add(5).write(*ended);
        *ended = address;
    };
    end(address, count, &mut ended);
    while ended != 0 {
        let block = ended as *mut u64;
        let [_, _, count, _, _, next] = unsafe { block.cast::<[u64; HEADER]>().read() };
        let rows = unsafe { Rows::read(ended, count) };
        ended = next;
        let width = row_width(rows.schema);
        for lane in lanes(rows.schema).filter(|lane| nested(lane.kind)) {
            // Most rows of a variant leave most of these lanes empty, and one
            // word of each says so.
            let first = unsafe { rows.cells.add(lane.at) };
            for row in 0..rows.len {
                if unsafe { first.add(row * width).read() } & APART == 0 {
                    continue;
                }
                let [address, count] = rows.handle(row, lane.at);
                if shared(lane.kind) {
                    end(address, count, &mut ended);
                } else {
                    unsafe { release_nested(lane.kind, [address, count]) };
                }
            }
        }
        unsafe { free(block, block_layout) };
    }
}

/// `(address, bytes, present)`: a view into the borrowed arena.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_text_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, field] = unsafe { args.cast::<[u64; 4]>().read() };
    let cell = unsafe { Rows::read(address, count) }.cell(row as usize, field as usize);
    unsafe { lend(cell, out) }
}

unsafe fn lend(cell: Option<Cell<'_>>, out: *mut u64) -> u32 {
    let bytes = match cell {
        Some(Cell::Text(text)) => Some(text.as_bytes()),
        Some(Cell::Bytes(bytes)) => Some(bytes),
        _ => None,
    };
    let [address, count] = bytes.map_or([0, 0], loan);
    let result = [address, count, bytes.is_some().into()];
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
    let [address, count, row, _, value, bytes, width, at] =
        unsafe { args.cast::<[u64; 8]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let value = unsafe { raw(value, bytes) };
    // The caller knows the lane, so its place need not be looked up.
    let stored = row < count && {
        let cell = unsafe { block.cells().add((row * width + at) as usize) }.cast::<[u64; 2]>();
        block.header()[5] += unsafe { cell.read() }[1];
        block.set_bytes(cell, value)
    };
    unsafe { out.write(stored.into()) };
    0
}

/// `nc_rows_replace_v1` into a lane of a block that owns none of the texts.
/// Returns whether there was room. A refusal leaves the block valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_set_replaced_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, row, width, at] = unsafe { args.cast::<[u64; 5]>().read() };
    let texts = unsafe { args.add(5).cast::<[[u64; 2]; 3]>().read() };
    let [text, needle, with] =
        texts.map(|[text, bytes]| unsafe { std::str::from_utf8_unchecked(raw(text, bytes)) });
    let mut block = ManuallyDrop::new(Block([address, count]));
    let stored = row < count && {
        let cell = unsafe { block.cells().add((row * width + at) as usize) }.cast::<[u64; 2]>();
        block.header()[5] += unsafe { cell.read() }[1];
        block.set_replaced(cell, text, needle, with)
    };
    unsafe { out.write(stored.into()) };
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
    unsafe { publish(Block::index(rows), out) }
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
    let block = if insert == 0 {
        let kept = (0..table.len).filter(move |&row| Some(row) != found);
        Block::gather(schema, table, kept)
    } else {
        Block::copy(table, found.is_none().into()).and_then(|mut block| {
            let row = block.place(schema, key)?;
            let stored = kinds[1] == 0 || block.set(row, 1, value);
            (stored && block.compact()).then_some(block)
        })
    };
    unsafe { publish(block, out) }
}

/// `(row, present)` for a key given as text and word lanes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_find_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, key, bytes, word] = unsafe { args.cast::<[u64; 5]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let key = unsafe { field(key_kind(table.schema), [key, bytes, word]) };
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
    unsafe { out.write(a.same(b, false).into()) };
    0
}

/// Table equality ignores order; keys are unique. Both blocks need their index.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_equal_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, a_count, b, b_count] = unsafe { args.cast::<[u64; 4]>().read() };
    let (a, b) = unsafe { (Rows::read(a, a_count), Rows::read(b, b_count)) };
    unsafe { out.write(a.same(b, true).into()) };
    0
}

/// `(equal, refused)` for sequences or boxes of any depth. The two helpers above
/// are for types that nest at most [`NESTING`] collections.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_same_deep_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe { equal_deep::<false>(args, out) }
}

/// The same for tables.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_equal_deep_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    unsafe { equal_deep::<true>(args, out) }
}

unsafe fn equal_deep<const TABLES: bool>(args: *const u64, out: *mut u64) -> u32 {
    let [a, a_count, b, b_count] = unsafe { args.cast::<[u64; 4]>().read() };
    let (a, b) = unsafe { (Rows::read(a, a_count), Rows::read(b, b_count)) };
    let same = a.same(b, TABLES).into();
    unsafe { out.cast::<[u64; 2]>().write([same, refused().into()]) };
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

/// `(count)` to zeroed cells of 32 bits. They lie in an owner of words, which
/// releases them by its own capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_cells_f32_v1(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
    let count = unsafe { args.read() };
    let words = count.div_ceil(2);
    unsafe {
        sequence_i64_v1::nc_seq_i64_alloc_v1(&words, out, fail);
        if out.add(2).read() == 0 {
            out.add(1).write(count);
        }
    }
    0
}

/// The F32 values of rows as cells of 32 bits.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_to_f32_v1(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    unsafe { nc_cells_f32_v1(&count, out, fail) };
    let [cells, _, refused] = unsafe { out.cast::<[u64; 3]>().read() };
    if refused == 0 {
        for at in 0..rows.len {
            unsafe {
                (cells as *mut u32)
                    .add(at)
                    .write(rows.cells.add(at).read() as u32)
            };
        }
    }
    0
}

/// `(cells, descriptor, entry)` to rows of one F64 each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_from_f64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let block = Block::allocate(schema(descriptor, bytes, entry), count as usize);
    if let Some(block) = &block
        && count != 0
    {
        unsafe { ptr::copy_nonoverlapping(address as *const u64, block.cells(), count as usize) };
    }
    unsafe { publish(block, out) }
}

/// `(cells, descriptor, entry)` to rows of one F32 each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_from_f32_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let block = Block::allocate(schema(descriptor, bytes, entry), count as usize);
    if let Some(block) = &block {
        for at in 0..count as usize {
            unsafe {
                block
                    .cells()
                    .add(at)
                    .write((address as *const u32).add(at).read().into())
            };
        }
    }
    unsafe { publish(block, out) }
}

/// The rows of an all-Int table as an independent `Seq Int` span.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_to_i64_v1(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let span = [
        rows.cells as u64,
        (rows.len * row_width(rows.schema)) as u64,
    ];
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
    let text = unsafe { text(address, bytes) };
    let block = if text.is_ascii() {
        Block::allocate(RUNE, text.len()).inspect(|block| {
            for (at, byte) in text.bytes().enumerate() {
                unsafe { block.cells().add(at).write(byte.into()) };
            }
        })
    } else {
        let runes = runes(text).map(|rune| [rune, NONE]);
        Block::collect(RUNE, runes.clone().count(), runes)
    };
    unsafe { publish(block, out) }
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
    let part = start as usize..(end as usize).min(rows.len);
    unsafe { publish(Block::slice(rows, part), out) }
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
    let kept = (0..rows.len).filter(|&row| mask.get(row).is_some_and(|&keep| keep != 0));
    unsafe { publish(Block::gather(rows.schema & !TABLE, rows, kept), out) }
}

const SIGN: u64 = 1 << 63;

/// A word whose unsigned order is that of the number in a lane. F64 values
/// are finite, and the two zeros are equal.
fn sortable(kind: u64, word: u64) -> u64 {
    let bits = match kind {
        F64 => word,
        F32 => f64::from(f32::from_bits(word as u32)).to_bits(),
        _ => return word ^ SIGN,
    };
    match bits {
        SIGN => SIGN,
        bits if bits & SIGN != 0 => !bits,
        bits => bits | SIGN,
    }
}

/// Row numbers as [`Block::gather`] takes them.
fn picked(order: &[u64]) -> impl Iterator<Item = usize> + Clone {
    order.iter().map(|&row| row as usize)
}

/// The order of one lane: signed words, texts by their UTF-8 bytes, and items of
/// a sequence before its length. Its depth is that of the type.
#[inline]
fn compare_lane(rows: Rows<'_>, a: usize, others: Rows<'_>, b: usize, lane: Lane) -> Ordering {
    let words = || [rows.word(a, lane.at), others.word(b, lane.at)];
    match lane.kind {
        STRING | BYTES => rows.bytes(a, lane.at).cmp(others.bytes(b, lane.at)),
        // F64 values are finite, and the two zeros are equal.
        F64 => {
            let [a, b] = words().map(f64::from_bits);
            a.partial_cmp(&b).unwrap_or(Equal)
        }
        F32 => {
            let [a, b] = words().map(|word| f32::from_bits(word as u32));
            a.partial_cmp(&b).unwrap_or(Equal)
        }
        SPAN | SEQUENCE => compare_items(rows, a, others, b, lane),
        // An order of addresses would differ from run to run.
        kind if nested(kind) => unreachable!("the language does not order such a lane"),
        _ => {
            let [a, b] = words().map(|word| word as i64);
            a.cmp(&b)
        }
    }
}

fn compare_items(rows: Rows<'_>, a: usize, others: Rows<'_>, b: usize, lane: Lane) -> Ordering {
    let handles = [rows.handle(a, lane.at), others.handle(b, lane.at)];
    if lane.kind == SPAN {
        let [a, b] = handles.map(|[address, count]| unsafe { words(address, count) });
        return a.cmp(b);
    }
    let [a, b] = handles.map(|[address, count]| unsafe { Rows::read(address, count) });
    let items = 0..a.len.min(b.len);
    items
        .flat_map(|row| lanes(a.schema).map(move |lane| compare_lane(a, row, b, row, lane)))
        .find(|order| *order != Equal)
        .unwrap_or(a.len.cmp(&b.len))
}

/// The row numbers in ascending order of their lanes, the first lane first.
/// Equal rows keep their order.
fn order(keys: Rows<'_>) -> Option<Vec<u64>> {
    order_by(keys, lane_count(keys.schema))
}

/// The row numbers of a table in ascending order of its keys.
pub(super) fn order_of_keys(table: Rows<'_>) -> Option<Vec<u64>> {
    order_by(table, key_lanes(table.schema))
}

/// [`order`] by the first `count` lanes.
fn order_by(keys: Rows<'_>, count: usize) -> Option<Vec<u64>> {
    let lanes: Vec<_> = lanes(keys.schema).take(count).collect();
    if let &[
        Lane {
            kind: STRING, at, ..
        },
    ] = &lanes[..]
    {
        return order_texts(keys, at);
    }
    if let &[Lane { kind, at, .. }] = &lanes[..]
        && cell_width(kind) == 1
    {
        let mut pairs: Vec<(u64, u64)> = Vec::new();
        pairs.try_reserve_exact(keys.len).ok()?;
        let key = |row| (sortable(kind, keys.word(row, at)), row as u64);
        pairs.extend((0..keys.len).map(key));
        pairs.sort_unstable();
        let mut order = Vec::new();
        order.try_reserve_exact(keys.len).ok()?;
        order.extend(pairs.iter().map(|&(_, row)| row));
        return Some(order);
    }
    let compare = |a: usize, b: usize| {
        lanes
            .iter()
            .map(|&lane| compare_lane(keys, a, keys, b, lane))
            .find(|order| *order != Equal)
            .unwrap_or(Equal)
    };
    let mut order: Vec<u64> = Vec::new();
    order.try_reserve_exact(keys.len).ok()?;
    order.extend(0..keys.len as u64);
    order.sort_unstable_by(|&a, &b| compare(a as usize, b as usize).then(a.cmp(&b)));
    Some(order)
}

/// [`order`] for one String lane. Texts are far apart in memory, so most
/// comparisons use eight bytes that are kept beside the row number: those
/// after the part that all texts share.
fn order_texts(keys: Rows<'_>, at: usize) -> Option<Vec<u64>> {
    let text = |row: usize| keys.bytes(row, at);
    let mut shared = if keys.len == 0 { 0 } else { text(0).len() };
    for row in 1..keys.len {
        if shared == 0 {
            break;
        }
        let same = text(0)[..shared].iter().zip(text(row));
        shared = same.take_while(|(a, b)| a == b).count();
    }
    let mut pairs: Vec<(u64, u64)> = Vec::new();
    pairs.try_reserve_exact(keys.len).ok()?;
    pairs.extend((0..keys.len).map(|row| {
        let rest = &text(row)[shared..];
        let mut bytes = [0; 8];
        let count = rest.len().min(8);
        bytes[..count].copy_from_slice(&rest[..count]);
        (u64::from_be_bytes(bytes), row as u64)
    }));
    // Texts of different lengths can have equal bytes here, as zeros fill up.
    pairs.sort_unstable_by(|a, b| {
        let texts = || text(a.1 as usize).cmp(text(b.1 as usize));
        a.0.cmp(&b.0).then_with(texts).then(a.1.cmp(&b.1))
    });
    let mut order = Vec::new();
    order.try_reserve_exact(keys.len).ok()?;
    order.extend(pairs.iter().map(|&(_, row)| row));
    Some(order)
}

/// `(address, count, refused)` of a word span.
unsafe fn publish_order(order: Option<Vec<u64>>, out: *mut u64) -> u32 {
    let Some(order) = order else {
        unsafe { out.cast::<[u64; 3]>().write([0, 0, 1]) };
        return 0;
    };
    let span = [order.as_ptr() as u64, order.len() as u64];
    unsafe { sequence_i64_v1::nc_seq_i64_copy_v1(span.as_ptr(), out, ptr::null_mut()) }
}

/// The stable ascending order of a sequence, as row numbers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_order_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    unsafe { publish_order(order(Rows::read(address, count)), out) }
}

/// `(words, schema)`: the same for keys stored as bare words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_order_span_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, schema] = unsafe { args.cast::<[u64; 3]>().read() };
    unsafe { publish_order(order(Rows::words(words(address, count), schema)), out) }
}

/// `(rows, order)`: the rows in that order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_pick_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, order, picks] = unsafe { args.cast::<[u64; 4]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let picks = unsafe { words(order, picks) };
    unsafe {
        publish(
            Block::gather(
                rows.schema & !TABLE,
                rows,
                picks.iter().map(|&row| row as usize),
            ),
            out,
        )
    }
}

/// Take rows and put them in that order: `(address, count, refused)`. A
/// refusal returns them as they were.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_reorder_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, order, picks] = unsafe { args.cast::<[u64; 4]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let moved = block.reorder(unsafe { words(order, picks) });
    let [address, count] = block.0;
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, (!moved).into()])
    };
    0
}

/// The rows of a sequence in ascending order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_sort_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    unsafe { publish(Block::sorted(Rows::read(address, count)), out) }
}

/// `(words, width)`: items of one or two bare words in ascending order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_sort_span_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [_, count, width] = unsafe { args.cast::<[u64; 3]>().read() };
    unsafe { sequence_i64_v1::nc_seq_i64_copy_v1(args, out, fail) };
    let items = unsafe { out.read() } as *mut i64;
    if !items.is_null() {
        let items = unsafe { slice::from_raw_parts_mut(items, count as usize) };
        if width == 2 {
            items.as_chunks_mut::<2>().0.sort_unstable();
        } else {
            items.sort_unstable();
        }
    }
    0
}

/// `(words, order, width)`: items of `width` bare words in that order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_pick_span_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [address, count, order, picks, width] = unsafe { args.cast::<[u64; 5]>().read() };
    let [items, order] = unsafe { [words(address, count), words(order, picks)] };
    let width = width as usize;
    unsafe { sequence_i64_v1::nc_seq_i64_alloc_v1(&raw const count, out, fail) };
    let to = unsafe { out.read() } as *mut i64;
    if !to.is_null() {
        for (at, &row) in order.iter().enumerate() {
            let item = &items[row as usize * width..][..width];
            unsafe { ptr::copy_nonoverlapping(item.as_ptr(), to.add(at * width), width) };
        }
    }
    0
}

/// Text of JSON, whose memory can be refused.
#[derive(Default)]
pub(super) struct Json(pub(super) String);

impl fmt::Write for Json {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
        self.0.push_str(text);
        Ok(())
    }
}

impl Json {
    /// The compact escapes of `serde_json`.
    pub(super) fn string(&mut self, text: &str) -> fmt::Result {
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
            // Only small schemas come here, and they have no Bytes.
            Cell::Bytes(_) => Err(fmt::Error),
            Cell::Word(word) if kind == RUNE => {
                let rune = char::from_u32(word as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
                self.string(rune.encode_utf8(&mut [0; 4]))
            }
            Cell::Word(word) => write!(self, "{word}"),
        }
    }

    fn sorted(table: Rows<'_>) -> Result<String, fmt::Error> {
        use fmt::Write;
        let kinds = kinds(table.schema);
        let order = order_of_keys(table).ok_or(fmt::Error)?;
        let mut json = Self(String::new());
        json.write_str("[")?;
        for (at, row) in picked(&order).enumerate() {
            let [key, value] = table.row(row);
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
    let mut result = [0, 0, 1];
    if let Ok(json) = Json::sorted(table) {
        let words = [json.as_ptr() as u64, json.len() as u64];
        unsafe { utf8_v1::nc_utf8_copy_v1(words.as_ptr(), result.as_mut_ptr(), ptr::null_mut()) };
        result[2] = u64::from(result[2] != 0);
    }
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// The exact, left-to-right pieces between matches of a separator.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_split_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes, separator, separator_bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let (text, separator) = unsafe { (text(address, bytes), text(separator, separator_bytes)) };
    let found = utf8_v1::count_separators(text.as_bytes(), separator.as_bytes());
    let block = pieces(text, found, separator.len(), |cut| {
        utf8_v1::each_separator(text.as_bytes(), separator.as_bytes(), cut);
    });
    unsafe { publish(block, out) }
}

/// Owners of up to this many bytes have allocations of one size.
const SHORT: usize = 32;

/// The pieces of `text` between matches of `needle`, joined with `with`. `room`
/// gives an empty vector with room for as many bytes as it is asked for.
#[allow(dead_code)] // Test fixtures may leave out the only caller.
#[inline]
pub(super) fn replace(
    text: &str,
    needle: &str,
    with: &str,
    room: impl FnOnce(usize) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let size = replaced_size(text, needle, with)?;
    let mut joined = room(size)?;
    assert!(size <= joined.capacity());
    // SAFETY: the vector has room for `size` bytes.
    unsafe {
        let len = write_replaced(text, needle, with, joined.as_mut_ptr(), size);
        joined.set_len(len);
    }
    Some(joined)
}

/// Whether to replace byte by byte. The general search takes longer to set up
/// than that takes for a short text.
fn is_short(text: &str, needle: &str, with: &str) -> bool {
    text.len() <= SHORT && with.len() <= needle.len() && !needle.is_empty()
}

/// The room that [`write_replaced`] needs. The result of a short text may be
/// shorter, because matches that do not grow need no count first.
#[inline]
fn replaced_size(text: &str, needle: &str, with: &str) -> Option<usize> {
    if is_short(text, needle, with) {
        return Some(text.len());
    }
    let found = utf8_v1::count_separators(text.as_bytes(), needle.as_bytes());
    let kept = text.len() - found * needle.len();
    found.checked_mul(with.len())?.checked_add(kept)
}

/// Write what [`replace`] returns, and return its length.
///
/// # Safety
/// `base` has room for `size` bytes, which is the [`replaced_size`] of the same
/// texts, and none of them lies there.
#[inline]
unsafe fn write_replaced(
    text: &str,
    needle: &str,
    with: &str,
    base: *mut u8,
    size: usize,
) -> usize {
    let mut arena = Arena { base, used: 0 };
    if is_short(text, needle, with) {
        let (mut rest, needle, with) = (text.as_bytes(), needle.as_bytes(), with.as_bytes());
        while let [byte, after @ ..] = rest {
            // SAFETY: each turn writes no more bytes than it takes from the
            // text, which has `size`.
            unsafe {
                if *byte == needle[0] && rest.starts_with(needle) {
                    for &byte in with {
                        base.add(arena.used).write(byte);
                        arena.used += 1;
                    }
                    rest = &rest[needle.len()..];
                } else {
                    base.add(arena.used).write(*byte);
                    arena.used += 1;
                    rest = after;
                }
            }
        }
        #[cfg(test)]
        accounting::copied(arena.used);
        return arena.used;
    }
    let mut start = 0;
    let mut write = |end: usize, with: &str| {
        for piece in [&text.as_bytes()[start..end], with.as_bytes()] {
            // What `size` has room for, even if the two searches differed.
            assert!(piece.len() <= size - arena.used);
            // SAFETY: just checked.
            unsafe { arena.bytes(piece.as_ptr(), piece.len()) };
        }
        start = end + needle.len();
    };
    utf8_v1::each_separator(text.as_bytes(), needle.as_bytes(), |at| write(at, with));
    let rest = &text.as_bytes()[start..];
    assert_eq!(rest.len(), size - arena.used);
    // SAFETY: just checked.
    unsafe { arena.bytes(rest.as_ptr(), rest.len()) };
    size
}

/// The strings between `found` separators of `width` bytes, whose offsets
/// `each` passes on in order. The arena is one copy of the whole text, so the
/// separators in it are waste.
pub(super) fn pieces(
    text: &str,
    found: usize,
    width: usize,
    each: impl FnOnce(&mut dyn FnMut(usize)),
) -> Option<Block> {
    let mut block = Block::with_room(STRING, found + 1, found + 1, text.len())?;
    block.write(|arena| unsafe { arena.bytes(text.as_ptr(), text.len()) });
    block.header()[5] = (found * width) as u64;
    let cells = block.cells().cast::<[u64; 2]>();
    let (mut row, mut start) = (0, 0);
    let mut write = |end: usize| {
        // A cell for each separator that was counted, and one more.
        assert!(row <= found);
        unsafe { cells.add(row).write([start as u64, (end - start) as u64]) };
        row += 1;
        start = end + width;
    };
    each(&mut write);
    write(text.len());
    Some(block)
}

/// `count` rows of one Bytes, which begin with `first` and end with what `last`
/// gives for the row.
pub(super) fn extensions<const N: usize>(
    schema: u64,
    first: &[u8],
    count: usize,
    last: impl Fn(usize) -> [u8; N],
) -> Option<Block> {
    let size = first.len().checked_add(N)?;
    let mut block = Block::with_room(schema, count, count, size.checked_mul(count)?)?;
    if count == 0 {
        return Some(block);
    }
    assert_eq!(row_width(schema), 2);
    let cells = block.cells().cast::<[u64; 2]>();
    block.write(|arena| {
        for row in 0..count {
            // SAFETY: the block has `count` rows, and room for as many of `size` bytes.
            unsafe {
                let start = arena.bytes(first.as_ptr(), first.len());
                arena.bytes(last(row).as_ptr(), N);
                cells.add(row).write([start, size as u64]);
            }
        }
    });
    Some(block)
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
    let pieces = unsafe { Rows::read(address, count) };
    let words = [pieces.arena as u64, pieces.used as u64];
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

/// The schema at `entry` of a descriptor, or a small one without a descriptor.
pub(super) fn schema(descriptor: u64, bytes: u64, entry: u64) -> u64 {
    if bytes == 0 {
        entry
    } else {
        descriptor + entry
    }
}

/// The matches of a regular expression: rows that hold one sequence each, whose
/// rows are the three words of an optional pair. All have the same length.
#[allow(dead_code)] // Only one launcher calls it.
pub(super) fn span_rows(schema: u64, spans: &[[u64; 3]], matches: usize) -> Option<Block> {
    if matches == 0 {
        return Some(Block([0, 0]));
    }
    let child = lane(schema, 0)?.child;
    let groups = spans.len() / matches;
    assert!(row_width(schema) == 2 && row_width(child) == 3 && groups != 0);
    let framing = matches.checked_mul(NESTED_HEADER * 8)?;
    let bytes = size_of_val(spans).checked_add(framing)?;
    let mut block = Block::with_room(schema, matches, matches, bytes)?;
    let cells = block.cells().cast::<[u64; 2]>();
    block.write(|arena| {
        for (row, spans) in spans.chunks_exact(groups).enumerate() {
            unsafe {
                let (rows, start) = arena.nested(child, groups);
                ptr::copy_nonoverlapping(spans.as_ptr(), rows.cast(), groups);
                cells.add(row).write([start, groups as u64]);
            }
        }
    });
    Some(block)
}

/// `(count, descriptor, entry)` to zeroed rows of any schema.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_make_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 4]>().read() };
    let block = usize::try_from(count as i64)
        .ok()
        .and_then(|count| Block::allocate(schema(descriptor, bytes, entry), count));
    unsafe { publish(block, out) }
}

/// `(bytes, descriptor, entry)` to a sequence with one row for each byte. The
/// schema is that of rows with one word.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_from_bytes_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, descriptor, length, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let bytes = unsafe { raw(address, count) };
    let schema = schema(descriptor, length, entry);
    let block = Block::allocate(schema, bytes.len()).inspect(|block| {
        if !bytes.is_empty() {
            assert_eq!(row_width(schema), 1);
            let words = unsafe { slice::from_raw_parts_mut(block.cells(), bytes.len()) };
            for (word, &byte) in words.iter_mut().zip(bytes) {
                *word = byte.into();
            }
        }
    });
    unsafe { publish(block, out) }
}

/// Take a sequence and add zeroed rows, whose lanes the caller then sets:
/// `(address, count, refused)`. The arguments end with the descriptor and
/// entry, which type an empty sequence, and the number of new rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_grow_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    // The caller has just stored these words one by one. Volatile, because a
    // wider load of two of them would wait until both have left the store
    // buffer.
    let [address, count, descriptor, bytes, entry, added] =
        [0, 1, 2, 3, 4, 5].map(|at| unsafe { args.add(at).read_volatile() });
    let mut block = ManuallyDrop::new(Block([address, count]));
    let grown =
        block.extended(added) || block.grow(schema(descriptor, bytes, entry), added as usize);
    let [address, count] = block.0;
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, (!grown).into()])
    };
    0
}

/// `(address, count, present)`: a view of a nested collection.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_child_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, index] = unsafe { args.cast::<[u64; 4]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let lane = rows
        .lane(row as usize, index as usize)
        .filter(|lane| nested(lane.kind));
    let [address, count] = lane.map_or([0, 0], |lane| rows.handle(row as usize, lane.at));
    let result = [address, count, lane.is_some().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// Returns whether the nested collection was copied in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_set_child_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, lane, value, items] = unsafe { args.cast::<[u64; 6]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let stored = block.set_nested(row as usize, lane as usize, [value, items]);
    unsafe { out.write(stored.into()) };
    0
}

macro_rules! typed_lanes {
    ($($name:ident = $helper:ident;)*) => {$(
        /// The same words under another lane type.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
            unsafe { $helper(args, out, fail) }
        }
    )*};
}

use sequence_i64_v1::{nc_seq_i64_alloc_v1, nc_seq_i64_release_v1};

typed_lanes! {
    nc_cells_f64_v1 = nc_seq_i64_alloc_v1;
    nc_cells_release_f64_v1 = nc_seq_i64_release_v1;
    nc_cells_release_f32_v1 = nc_seq_i64_release_v1;
    nc_rows_to_f64_v1 = nc_rows_to_i64_v1;
    nc_rows_span_v1 = nc_rows_child_v1;
    nc_rows_swap_span_v1 = nc_rows_swap_v1;
    nc_rows_bytes_v1 = nc_rows_text_v1;
    nc_rows_set_bytes_v1 = nc_rows_set_text_v1;
    nc_rows_f32_v1 = nc_rows_word_v1;
    nc_rows_f64_v1 = nc_rows_word_v1;
    nc_rows_set_span_v1 = nc_rows_set_child_v1;
    nc_rows_set_f32_v1 = nc_rows_set_word_v1;
    nc_rows_set_f64_v1 = nc_rows_set_word_v1;
}

/// Take a sequence and append a borrowed one: `(address, count, refused)`. A
/// refusal returns the taken owner, still valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_extend_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, part, items] = unsafe { args.cast::<[u64; 4]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let stored = block.extend(unsafe { Rows::read(part, items) });
    let [address, count] = block.0;
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, (!stored).into()])
    };
    0
}

/// Take a table and find or append the row of a key, given as text and word
/// lanes: `(address, count, row, refused)`. The caller then sets the value
/// lanes. The descriptor and entry type an empty table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_place_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry, k0, k1, k2] =
        unsafe { args.cast::<[u64; 8]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let schema = schema(descriptor, bytes, entry);
    let kind = key_kind(schema);
    let key = unsafe { field(kind, [k0, k1, k2]) };
    // The values that earlier updates replaced are waste by now.
    let row = block
        .compact()
        .then(|| block.place(schema, key))
        .flatten()
        .map(|row| row as u64);
    let [address, count] = block.0;
    let result = [address, count, row.unwrap_or(0), row.is_none().into()];
    unsafe { out.cast::<[u64; 4]>().write(result) };
    0
}

/// Take a table and remove a key: `(address, count, refused)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_remove_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, k0, k1, k2] = unsafe { args.cast::<[u64; 5]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let table = unsafe { Rows::read(address, count) };
    let kind = key_kind(table.schema);
    let key = unsafe { field(kind, [k0, k1, k2]) };
    let stored = table.find(key).is_none_or(|row| {
        block.remove(row);
        block.compact()
    });
    let [address, count] = block.0;
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, (!stored).into()])
    };
    0
}

/// Take a block and a nested collection, and exchange that collection with the
/// one in a lane: `(address, count, previous address, previous count,
/// refused)`. A refusal returns both owners unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_swap_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, row, lane, value, items] = unsafe { args.cast::<[u64; 6]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let value = [value, items];
    let previous = block.swap(row as usize, lane as usize, value);
    let [address, count] = block.0;
    let refused = previous.is_none().into();
    let [previous, items] = previous.unwrap_or(value);
    let result = [address, count, previous, items, refused];
    unsafe { out.cast::<[u64; 5]>().write(result) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_flatten_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    unsafe { publish(Block::flatten(Rows::read(address, count)), out) }
}

/// The concatenation of a sequence of word spans.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_flatten_span_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let parts = unsafe { Rows::read(address, count) };
    let total = (0..parts.len).map(|row| parts.word(row, 1)).sum::<u64>();
    unsafe { sequence_i64_v1::nc_seq_i64_alloc_v1(&raw const total, out, fail) };
    let mut to = unsafe { out.read() } as *mut i64;
    if !to.is_null() {
        for row in 0..parts.len {
            let [address, count] = parts.handle(row, 0);
            let part = unsafe { words(address, count) };
            unsafe {
                ptr::copy_nonoverlapping(part.as_ptr(), to, part.len());
                to = to.add(part.len());
            }
            #[cfg(test)]
            accounting::copied(part.len() * 8);
        }
    }
    0
}

/// `(entries, descriptor, entry)`: the table from each key to its values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_group_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let entries = unsafe { Rows::read(address, count) };
    let block = Block::group(schema(descriptor, bytes, entry), entries);
    unsafe { publish_keyed(block, out) }
}

/// [`nc_rows_group_v1`] for a span of interleaved Int keys and values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_group_i64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let entries = Rows::words(unsafe { words(address, count) }, INT | INT << 2);
    let block = Block::group(schema(descriptor, bytes, entry), entries);
    unsafe { publish(block, out) }
}

/// The rows of a join side. A span holds interleaved Int keys and values.
unsafe fn side<const SPANS: bool>(address: u64, count: u64) -> Rows<'static> {
    unsafe {
        if SPANS {
            Rows::words(words(address, count), INT | INT << 2)
        } else {
            Rows::read(address, count)
        }
    }
}

unsafe fn match_rows<const LEFT: bool, const RIGHT: bool>(args: *const u64, out: *mut u64) -> u32 {
    let [
        left,
        count,
        right,
        others,
        descriptor,
        bytes,
        entry,
        options,
    ] = unsafe { args.cast::<[u64; 8]>().read() };
    let sides = unsafe { (side::<LEFT>(left, count), side::<RIGHT>(right, others)) };
    let schema = schema(descriptor, bytes, entry);
    let lanes = (options >> 1) as usize;
    let block = Block::matched(schema, sides.0, sides.1, lanes, options & 1 != 0);
    unsafe { publish_keyed(block, out) }
}

/// `(left, right, descriptor, entry, options)`: the rows of a join. The lowest
/// bit of the options keeps left rows without a match. The others are the
/// number of key lanes, or zero for a key of one word or String.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_match_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe { match_rows::<false, false>(args, out) }
}

/// [`nc_rows_match_v1`] with a span on the left.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_match_left_i64_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    unsafe { match_rows::<true, false>(args, out) }
}

/// [`nc_rows_match_v1`] with a span on the right.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_match_right_i64_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    unsafe { match_rows::<false, true>(args, out) }
}

/// [`nc_rows_match_v1`] for two spans.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_match_i64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe { match_rows::<true, true>(args, out) }
}

/// The key that follows five words of arguments, as generated code holds its
/// lanes. They lie like a row whose arena starts at address zero. `schema`
/// comes from the same call.
unsafe fn given_key<'a>(args: *const u64, schema: u64) -> Keys<'a> {
    let row = Rows {
        schema: schema & !TABLE,
        len: 1,
        capacity: 1,
        cells: unsafe { args.add(5) },
        arena: ptr::null(),
        used: 0,
        nested: true,
        waste: UNKNOWN,
        holds: false,
        borrow: PhantomData,
    };
    row.keys(key_lanes(schema))
}

/// `(table, descriptor, entry, key lanes)` to `(row, present)`, for keys that
/// [`nc_rows_find_v1`] cannot take. The compiler calls it by a name that spells
/// the lanes, `nc_rows_find_key_LANES_v1`, and compares them with the entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_find_key_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let schema = schema(descriptor, bytes, entry);
    debug_assert!(count == 0 || same_key(schema, table.schema));
    let keys = unsafe { given_key(args, schema) };
    let result = match table.find_lanes(keys.at(0)) {
        Some(row) => [row as u64, 1],
        None => [0, 0],
    };
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// [`nc_rows_find_key_v1`] for keys of any depth, to `(row, present, refused)`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_seek_key_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        nc_rows_find_key_v1(args, out, ptr::null_mut());
        out.add(2).write(refused().into());
    }
    0
}

/// [`nc_rows_place_v1`] for such keys, which are the last arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_place_key_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let schema = schema(descriptor, bytes, entry);
    debug_assert!(count == 0 || same_key(schema, block.view().schema));
    let keys = unsafe { given_key(args, schema) };
    let row = block
        .compact()
        .then(|| block.place_lanes(schema, keys.at(0)))
        .flatten();
    let refused = refused();
    let row = row.filter(|_| !refused).map(|row| row as u64);
    let [address, count] = block.0;
    let result = [address, count, row.unwrap_or(0), row.is_none().into()];
    unsafe { out.cast::<[u64; 4]>().write(result) };
    0
}

/// `(table, descriptor, entry, key lanes)`: [`nc_rows_remove_v1`] for such keys.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_remove_key_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let mut block = ManuallyDrop::new(Block([address, count]));
    let table = unsafe { Rows::read(address, count) };
    let schema = schema(descriptor, bytes, entry);
    debug_assert!(count == 0 || same_key(schema, table.schema));
    let keys = unsafe { given_key(args, schema) };
    let stored = table.find_lanes(keys.at(0)).is_none_or(|row| {
        block.remove(row);
        block.compact()
    });
    let stored = !refused() && stored;
    let [address, count] = block.0;
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, (!stored).into()])
    };
    0
}

/// Words as rows with this many Int fields, one or two.
fn plain_rows<'a>(words: &'a [i64], width: usize) -> Rows<'a> {
    let schema = if width == 1 { INT } else { INT | INT << 2 };
    Rows::words(words, schema)
}

/// `(entries, descriptor, entry)`: the table of this layout with these entries,
/// whatever layout they have. A key keeps its first position and its last value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_index_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let entries = unsafe { Rows::read(address, count) };
    unsafe {
        publish_keyed(
            Block::index_lanes(schema(descriptor, bytes, entry), entries),
            out,
        )
    }
}

/// [`nc_rows_index_v1`] for entries that are bare words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_index_span_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let schema = schema(descriptor, bytes, entry);
    let entries = plain_rows(unsafe { words(address, count) }, row_width(schema));
    unsafe { publish(Block::index_lanes(schema, entries), out) }
}

/// `(items, descriptor, entry)`: how often each item occurs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_count_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let items = unsafe { Rows::read(address, count) };
    unsafe { publish_keyed(Block::count(schema(descriptor, bytes, entry), items), out) }
}

/// [`nc_rows_count_v1`] for items that are bare words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_count_span_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let schema = schema(descriptor, bytes, entry);
    // The last word of a row is the count.
    let items = plain_rows(unsafe { words(address, count) }, row_width(schema) - 1);
    unsafe { publish(Block::count(schema, items), out) }
}

/// The first row of each key, if the key is the whole row.
fn firsts(items: Rows<'_>) -> Option<Vec<usize>> {
    let keys = items.keys(lane_count(items.schema));
    let mut groups = Groups::default();
    let mut firsts: Vec<usize> = Vec::new();
    for row in 0..items.len {
        if groups.of(keys.at(row), row)? == firsts.len() {
            firsts.try_reserve(1).ok()?;
            firsts.push(row);
        }
    }
    Some(firsts)
}

/// The first of each item of a sequence, in order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_distinct_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let items = unsafe { Rows::read(address, count) };
    let block = firsts(items)
        .and_then(|firsts| Block::gather(items.schema & !TABLE, items, firsts.iter().copied()));
    unsafe { publish_keyed(block, out) }
}

/// `(words, width)`: the same for items of one or two bare words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_distinct_span_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [address, count, width] = unsafe { args.cast::<[u64; 3]>().read() };
    let (given, width) = (unsafe { words(address, count) }, width as usize);
    let Some(firsts) = firsts(plain_rows(given, width)) else {
        unsafe { out.cast::<[u64; 3]>().write([0, 0, 1]) };
        return 0;
    };
    let size = (firsts.len() * width) as u64;
    unsafe { sequence_i64_v1::nc_seq_i64_alloc_v1(&raw const size, out, fail) };
    let to = unsafe { out.read() } as *mut i64;
    if !to.is_null() {
        for (at, &row) in firsts.iter().enumerate() {
            let item = &given[row * width..][..width];
            unsafe { ptr::copy_nonoverlapping(item.as_ptr(), to.add(at * width), width) };
        }
    }
    0
}

/// `(table, descriptor, entry)`: its rows as a sequence of this layout, which
/// has the same lanes but no key.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_items_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, descriptor, bytes, entry] = unsafe { args.cast::<[u64; 5]>().read() };
    let table = unsafe { Rows::read(address, count) };
    let schema = schema(descriptor, bytes, entry);
    unsafe { publish(Block::gather(schema, table, 0..table.len), out) }
}
