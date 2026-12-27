//! Trial of Ints beyond 64 bits in native programs (bn-ox7c5).
//!
//! A word in the band is a number in a table. It stands for the entry with that
//! number, or for itself if that number is reserved. Equal values always have
//! the same word, so generated code and maps compare words.
//!
//! The first use reserves every word in the band that memory holds: those are
//! true values that fast code has written. When the entries have grown to twice
//! what the last scan left, a scan frees those that no word names.
use super::memory_words_v1::{BAND, Notes, Omit, words_in_band};
use std::{
    cmp::Ordering,
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicU8, Ordering::Relaxed},
};

/// Whether the program has gone over.
pub static nc_large_active_v1: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) struct Big {
    negative: bool,
    limbs: Vec<u64>,
}

enum Entry {
    Free,
    Big(Big),
}

/// Settings of the trial, from the variable `TESSERA_SCAN`.
#[derive(Default)]
struct Debug {
    /// Scan before each new entry.
    always: bool,
    /// Never use a freed number again, so that every use of one is noticed.
    poison: bool,
    stats: bool,
    omit: Omit,
    /// Values beyond this are entries, so that ordinary programs have many.
    limit: u64,
    /// Never free.
    keep: bool,
}

struct Table {
    entries: Vec<Entry>,
    free: Vec<u32>,
    /// Numbers of entries by hash, plus one, with linear probing.
    index: Vec<u32>,
    live: usize,
    /// Bytes of entries now, and how many begin a scan.
    bytes: usize,
    next_scan: usize,
    /// A bit for each number that stands for itself, and for each one that a scan
    /// has seen.
    reserved: Notes,
    seen: Notes,
    debug: Debug,
    scans: usize,
    took: std::time::Duration,
    read: usize,
    freed: usize,
}

static mut TABLE: Option<Table> = None;

/// All numbers, as bits. Only touched pages use memory.
const BITS: usize = 1 << 29;
/// A scan reads some hundred KB of libraries even in a small program.
const LEAST: usize = 1 << 20;
/// A nested block in an arena begins with bit 63 and a small schema. Such words
/// would keep the lowest numbers for ever.
const FIRST: usize = 64;

fn bit(notes: &Notes, id: usize) -> (*mut u64, u64) {
    (unsafe { notes.words().add(id / 64) }, 1 << (id % 64))
}
fn is_set(notes: &Notes, id: usize) -> bool {
    let (word, bit) = bit(notes, id);
    unsafe { word.read() & bit != 0 }
}
fn set(notes: &Notes, id: usize) {
    let (word, bit) = bit(notes, id);
    unsafe { *word |= bit };
}

fn stop(text: &str) -> ! {
    eprintln!("large: {text}");
    std::process::exit(99);
}

fn debug() -> Debug {
    let mut debug = Debug { limit: i64::MAX as u64, ..Debug::default() };
    let Ok(text) = std::env::var("TESSERA_SCAN") else {
        return debug;
    };
    for word in text.split(',') {
        match word.split_once('=').unwrap_or((word, "")) {
            ("always", _) => debug.always = true,
            ("poison", _) => debug.poison = true,
            ("stats", _) => debug.stats = true,
            ("keep", _) => debug.keep = true,
            ("limit", n) => debug.limit = n.parse().expect("a limit"),
            ("omit", "registers") => debug.omit.registers = true,
            ("omit", place) => debug.omit.place = Some(place.to_owned().leak()),
            _ => {}
        }
    }
    debug
}

/// The table. The first call goes over: it reserves the true values.
fn table() -> &'static mut Table {
    let whole = unsafe { &mut *(&raw mut TABLE) };
    if whole.is_none() {
        let debug = debug();
        let (Some(reserved), Some(seen)) = (Notes::new(BITS), Notes::new(BITS)) else {
            stop("no room for the bits");
        };
        let started = std::time::Instant::now();
        let found = words_in_band(true, &[&reserved, &seen], debug.omit, &mut |id, _| {
            set(&reserved, id as usize);
        });
        let Some(found) = found else {
            stop("this Int needs more than 64 bits, and the kernel does not list the memory");
        };
        if debug.stats {
            eprintln!("large: first scan {found:?} in {:?}", started.elapsed());
            extern "C" fn end() {
                let table = self::table();
                eprintln!("large: {} entries, {} live, {} scans of {} MB in {:?}, {} freed", table.entries.len() - FIRST, table.live, table.scans, table.read >> 20, table.took, table.freed);
            }
            unsafe extern "C" {
                fn atexit(call: extern "C" fn()) -> i32;
            }
            unsafe { atexit(end) };
        }
        *whole = Some(Table {
            entries: std::iter::repeat_with(|| Entry::Free).take(FIRST).collect(),
            free: vec![],
            index: vec![0; 1024],
            live: 0,
            bytes: 0,
            next_scan: LEAST,
            reserved,
            seen,
            debug,
            scans: 0,
            took: std::time::Duration::ZERO,
            read: 0,
            freed: 0,
        });
        nc_large_active_v1.store(1, Relaxed);
    }
    whole.as_mut().expect("made above")
}

fn hash(big: &Big) -> usize {
    let mut hasher = DefaultHasher::new();
    big.hash(&mut hasher);
    hasher.finish() as usize
}

fn weight(big: &Big) -> usize {
    size_of::<Entry>() + 8 + big.limbs.len() * 8
}

impl Table {
    /// The place in the index of an equal entry, or the free place for one.
    fn place(&self, big: &Big) -> usize {
        let mask = self.index.len() - 1;
        let mut at = hash(big) & mask;
        loop {
            match self.index[at] {
                0 => return at,
                id => match &self.entries[id as usize - 1] {
                    Entry::Big(other) if other == big => return at,
                    _ => at = (at + 1) & mask,
                },
            }
        }
    }

    /// The word of a value that does not fit.
    fn enter(&mut self, big: Big) -> i64 {
        let found = self.index[self.place(&big)];
        if found != 0 {
            return (BAND + u64::from(found - 1)) as i64;
        }
        if !self.debug.keep && (self.debug.always || self.bytes >= self.next_scan) {
            self.sweep();
        }
        if (self.live + 1) * 2 > self.index.len() {
            self.point(self.index.len() * 2);
        }
        let id = match self.free.pop() {
            Some(id) => id as usize,
            None => {
                // A reserved number stands for itself for ever.
                while is_set(&self.reserved, self.entries.len()) {
                    self.entries.push(Entry::Free);
                }
                self.entries.push(Entry::Free);
                self.entries.len() - 1
            }
        };
        let at = self.place(&big);
        self.index[at] = id as u32 + 1;
        self.bytes += weight(&big);
        self.live += 1;
        self.entries[id] = Entry::Big(big);
        (BAND + id as u64) as i64
    }

    fn point(&mut self, size: usize) {
        self.index = vec![0; size];
        for id in 0..self.entries.len() {
            if let Entry::Big(big) = &self.entries[id] {
                let at = self.place(big);
                self.index[at] = id as u32 + 1;
            }
        }
    }

    /// Free the entries that no word names.
    fn sweep(&mut self) {
        let started = std::time::Instant::now();
        let count = self.entries.len();
        unsafe { std::ptr::write_bytes(self.seen.words(), 0, count.div_ceil(64)) };
        let seen = &self.seen;
        let found = words_in_band(false, &[&self.reserved, seen], self.debug.omit, &mut |id, _| {
            if (id as usize) < count {
                set(seen, id as usize);
            }
        });
        self.scans += 1;
        if let Some(found) = found {
            self.read += found.bytes;
            for id in FIRST..count {
                if let Entry::Big(big) = &self.entries[id]
                    && !is_set(&self.seen, id)
                {
                    self.bytes -= weight(big);
                    self.live -= 1;
                    self.freed += 1;
                    self.entries[id] = Entry::Free;
                    if !self.debug.poison {
                        self.free.push(id as u32);
                    }
                }
            }
            self.point(self.index.len());
        }
        self.next_scan = (self.bytes * 2).max(LEAST);
        self.took += started.elapsed();
    }
}

fn in_band(word: i64) -> bool {
    word as u64 >> 32 == BAND >> 32
}

impl Big {
    fn small(word: i64) -> Self {
        Self { negative: word < 0, limbs: if word == 0 { vec![] } else { vec![word.unsigned_abs()] } }
    }

    fn of(word: i64) -> Self {
        if !in_band(word) {
            return Self::small(word);
        }
        let table = table();
        let id = (word as u64 - BAND) as usize;
        if is_set(&table.reserved, id) {
            return Self::small(word);
        }
        match table.entries.get(id) {
            Some(Entry::Big(big)) => big.clone(),
            Some(Entry::Free) => stop(&format!("entry {id} was freed, but is in use")),
            None => stop(&format!("{word} is a true value that no scan has found")),
        }
    }

    fn word(mut self) -> i64 {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        let one = match self.limbs[..] {
            [] => return 0,
            [one] if one <= 1 << 63 && (self.negative || one < 1 << 63) => one,
            _ => return table().enter(self),
        };
        let word = if self.negative { (one as i64).wrapping_neg() } else { one as i64 };
        let table = table();
        if in_band(word) {
            let id = (word as u64 - BAND) as usize;
            // While this number is free, and no entry has the value already, it
            // can stand for itself.
            if is_set(&table.reserved, id) {
                return word;
            }
        } else if one <= table.debug.limit {
            return word;
        }
        table.enter(self)
    }

    fn size(&self, other: &Self) -> Ordering {
        self.limbs.len().cmp(&other.limbs.len()).then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
    }

    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, _) => self.size(other),
            _ => other.size(self),
        }
    }

    fn add(self, other: Self) -> Self {
        if self.negative == other.negative {
            let (mut a, b) = if self.limbs.len() < other.limbs.len() { (other, self) } else { (self, other) };
            let mut carry = 0;
            for at in 0..a.limbs.len() {
                let sum = u128::from(a.limbs[at]) + u128::from(b.limbs.get(at).copied().unwrap_or(0)) + carry;
                a.limbs[at] = sum as u64;
                carry = sum >> 64;
            }
            if carry > 0 {
                a.limbs.push(carry as u64);
            }
            return a;
        }
        let (mut a, b) = if self.size(&other).is_lt() { (other, self) } else { (self, other) };
        let mut borrow = false;
        for at in 0..a.limbs.len() {
            let (less, first) = a.limbs[at].overflowing_sub(b.limbs.get(at).copied().unwrap_or(0));
            let (less, second) = less.overflowing_sub(u64::from(borrow));
            a.limbs[at] = less;
            borrow = first || second;
        }
        while a.limbs.last() == Some(&0) {
            a.limbs.pop();
        }
        a.negative &= !a.limbs.is_empty();
        a
    }

    fn mul(self, other: Self) -> Self {
        let mut limbs = vec![0; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0;
            for (j, &b) in other.limbs.iter().enumerate() {
                let sum = u128::from(a) * u128::from(b) + u128::from(limbs[i + j]) + carry;
                limbs[i + j] = sum as u64;
                carry = sum >> 64;
            }
            limbs[i + other.limbs.len()] = carry as u64;
        }
        Self { negative: self.negative != other.negative, limbs }
    }

    /// Divide by one limb in place, and return the rest.
    fn short(&mut self, by: u64) -> u64 {
        let mut rest = 0u128;
        for limb in self.limbs.iter_mut().rev() {
            let now = rest << 64 | u128::from(*limb);
            *limb = (now / u128::from(by)) as u64;
            rest = now % u128::from(by);
        }
        rest as u64
    }

    /// Truncated. Bit by bit if the divisor has several limbs.
    fn div(mut self, other: Self) -> Self {
        let negative = self.negative != other.negative;
        if let [by] = other.limbs[..] {
            self.short(by);
            self.negative = negative;
            return self;
        }
        let by = Self { negative: false, limbs: other.limbs };
        let less = Self { negative: true, limbs: by.limbs.clone() };
        let mut rest = Self::small(0);
        let mut quotient = vec![0; self.limbs.len()];
        for at in (0..self.limbs.len() * 64).rev() {
            let bit = self.limbs[at / 64] >> (at % 64) & 1;
            rest = rest.clone().add(rest).add(Self::small(bit as i64));
            if rest.size(&by).is_ge() {
                rest = rest.add(less.clone());
                quotient[at / 64] |= 1 << (at % 64);
            }
        }
        Self { negative, limbs: quotient }
    }
}

/// The decimal digits of any Int word.
pub(super) fn show(word: i64) -> String {
    if !in_band(word) || nc_large_active_v1.load(Relaxed) == 0 {
        return word.to_string();
    }
    let mut big = Big::of(word);
    let mut parts = vec![];
    while big.limbs.iter().any(|&limb| limb != 0) {
        parts.push(big.short(1_000_000_000_000_000_000));
    }
    let mut text = if big.negative { "-".to_string() } else { String::new() };
    text += &parts.pop().unwrap_or(0).to_string();
    parts.iter().rev().for_each(|part| text += &format!("{part:018}"));
    text
}

/// The order of two Int words.
pub(super) fn compare(a: i64, b: i64) -> Ordering {
    if a == b || !in_band(a) && !in_band(b) || nc_large_active_v1.load(Relaxed) == 0 {
        return a.cmp(&b);
    }
    Big::of(a).cmp(&Big::of(b))
}

/// Whether the program has gone over. Fast code asks behind each call in which
/// another task can have run.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_large_on_v1(_: *const i64, _: *mut i64, _: *mut u64) -> u32 {
    nc_large_active_v1.load(Relaxed).into()
}

/// `(a, b, operation)`: 0 to 3 calculate, 4 takes an addition that wrapped, 5 a
/// true value that lies in the band, 12 to 15 compare.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_large_v1(args: *const i64, out: *mut i64, _: *mut u64) -> u32 {
    let [a, b, what] = unsafe { args.cast::<[i64; 3]>().read() };
    let word = match what {
        4 => {
            let limbs = match a {
                0 => vec![0, 1],
                a if a > 0 => vec![(a as u64).wrapping_neg()],
                a => vec![a as u64],
            };
            Big { negative: a >= 0, limbs }.word()
        }
        5 => Big::small(a).word(),
        6 => {
            let big = Big::of(a);
            let size = show(a).parse::<f64>().expect("a number");
            debug_assert!(big.negative == (size < 0.0));
            size.to_bits() as i64
        }
        _ => {
            let (a, b) = (Big::of(a), Big::of(b));
            match what {
                0 => a.add(b).word(),
                1 => a.add(Big { negative: !b.negative, limbs: b.limbs }).word(),
                2 => a.mul(b).word(),
                3 => a.div(b).word(),
                12 => a.cmp(&b).is_lt().into(),
                13 => a.cmp(&b).is_le().into(),
                14 => a.cmp(&b).is_gt().into(),
                _ => a.cmp(&b).is_ge().into(),
            }
        }
    };
    unsafe { out.write(word) };
    0
}
