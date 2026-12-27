//! Private ABI for admitted `Seq Int` spans and their independent owners.
//!
//! Inputs are initialized i64 spans (address, element count) and disjoint
//! word arrays. An empty span need not have a valid address. Generated code
//! reads and writes items itself. Allocation and copy return `(address, count, refused)`; release consumes
//! such an owner exactly once. Every helper returns transport status zero.
//!
//! The word before an owner's first item is its capacity in items, so that
//! `extend` can append in place. A loan may have no such word.
use std::{alloc, ptr, slice};

/// `(first, second, present)` of pair `index` in a span of interleaved pairs.
/// It keeps its first name, so packages without `flat-text` still serve it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_pair_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, len, index] = unsafe { args.cast::<[u64; 3]>().read() };
    let items: &[i64] = if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, len as usize) }
    };
    let pair = usize::try_from(index as i64)
        .ok()
        .and_then(|index| items.chunks_exact(2).nth(index));
    let result = pair.map_or([0, 0, 0], |pair| [pair[0] as u64, pair[1] as u64, 1]);
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}

// An empty handle is a no-op owner, including on allocation refusal.
unsafe fn allocate(len: u64) -> [u64; 3] {
    if len == 0 {
        return [0, 0, 0];
    }
    let Some(layout) = layout(len) else {
        return [0, 0, 1];
    };
    #[cfg(test)]
    let denied = accounting::deny();
    #[cfg(not(test))]
    let denied = false;
    let address = if denied {
        ptr::null_mut()
    } else {
        unsafe { alloc::alloc_zeroed(layout) }
    };
    if address.is_null() {
        return [0, 0, 1];
    }
    #[cfg(test)]
    accounting::acquire(layout.size() - 8);
    unsafe { address.cast::<u64>().write(len) };
    [address as u64 + 8, len, 0]
}

/// Layout of the capacity word and the items.
fn layout(capacity: u64) -> Option<alloc::Layout> {
    let words = usize::try_from(capacity.checked_add(1)?).ok()?;
    alloc::Layout::array::<i64>(words).ok()
}

/// Copy a span into an owner with room for as many items again:
/// `(address, count, refused)`.
#[allow(dead_code)] // Some fixtures link this file alone.
pub(super) unsafe fn copy_to_grow([address, len]: [u64; 2]) -> [u64; 3] {
    let [copy, _, refused] = unsafe { allocate(len.saturating_mul(2)) };
    if refused != 0 || len == 0 {
        return [0, 0, refused];
    }
    unsafe { copy_words(address, copy, len) };
    [copy, len, 0]
}

unsafe fn release(address: u64, len: u64) {
    if len != 0 {
        let start = unsafe { (address as *mut u64).sub(1) };
        let layout = layout(unsafe { start.read() }).expect("runtime-owned extent");
        unsafe { alloc::dealloc(start.cast(), layout) };
        #[cfg(test)]
        accounting::release(layout.size() - 8);
    }
}

unsafe fn copy_words(from: u64, to: u64, words: u64) {
    if words != 0 {
        let words = words as usize;
        unsafe { ptr::copy_nonoverlapping(from as *const i64, to as *mut i64, words) };
        #[cfg(test)]
        accounting::copied(words * 8);
    }
}

/// Take an owner and append a borrowed span that does not lie in it:
/// `(address, count, refused)`. A full allocation doubles. A refusal returns
/// the taken owner unchanged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_extend_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [mut address, len, part, items] = unsafe { args.cast::<[u64; 4]>().read() };
    let capacity = if len == 0 {
        0
    } else {
        unsafe { (address as *const u64).sub(1).read() }
    };
    let mut result = [address, len, 1];
    // Two live lengths cannot overflow a word.
    let count = len + items;
    let mut fits = count <= capacity;
    if !fits {
        let [grown, _, refused] = unsafe { allocate(count.max(capacity * 2)) };
        fits = refused == 0;
        if fits {
            unsafe {
                copy_words(address, grown, len);
                release(address, len);
            }
            address = grown;
        }
    }
    if fits {
        unsafe { copy_words(part, address + len * 8, items) };
        result = [address, count, 0];
    }
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_alloc_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let result = unsafe { allocate(args.read()) };
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_copy_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, len] = unsafe { args.cast::<[u64; 2]>().read() };
    let result = unsafe { allocate(len) };
    unsafe { copy_words(address, result[0], result[1]) };
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}

/// Whether two spans hold the same words in the same order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_same_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, a_len, b, b_len] = unsafe { args.cast::<[u64; 4]>().read() };
    let same = a_len == b_len
        && (a_len == 0
            || unsafe {
                slice::from_raw_parts(a as *const i64, a_len as usize)
                    == slice::from_raw_parts(b as *const i64, b_len as usize)
            });
    unsafe { out.write(same.into()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_release_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [address, len] = unsafe { args.cast::<[u64; 2]>().read() };
    #[cfg(test)]
    accounting::release_call();
    unsafe { release(address, len) };
    0
}

#[cfg(test)]
#[allow(dead_code)] // Each linked fixture observes a different subset.
pub mod accounting {
    use std::cell::Cell;

    thread_local! {
        static STATE: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
        static PEAK_BYTES: Cell<usize> = const { Cell::new(0) };
        static RELEASE_CALLS: Cell<usize> = const { Cell::new(0) };
        static TRAFFIC: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static DENY_AFTER: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub fn counts() -> (usize, usize, usize) {
        STATE.get()
    }

    pub fn deny_next() {
        deny_after(0);
    }

    pub fn deny_after(allowed: usize) {
        DENY_AFTER.set(Some(allowed));
    }

    pub fn peak_bytes() -> usize {
        PEAK_BYTES.get()
    }

    pub fn release_calls() -> usize {
        RELEASE_CALLS.get()
    }

    pub fn deny() -> bool {
        match DENY_AFTER.get() {
            None => false,
            Some(0) => {
                DENY_AFTER.set(None);
                true
            }
            Some(remaining) => {
                DENY_AFTER.set(Some(remaining - 1));
                false
            }
        }
    }

    /// Bytes copied out of existing values, and bytes ever allocated. A loop
    /// in generated code shows only in the second.
    pub fn traffic() -> (usize, usize) {
        TRAFFIC.get()
    }

    pub fn copied(bytes: usize) {
        let (copied, allocated) = TRAFFIC.get();
        TRAFFIC.set((copied + bytes, allocated));
    }

    pub fn acquire(bytes: usize) {
        let (copied, allocated) = TRAFFIC.get();
        TRAFFIC.set((copied, allocated + bytes));
        let (allocations, frees, live) = STATE.get();
        let live = live
            .checked_add(bytes)
            .expect("test byte accounting overflow");
        STATE.set((allocations + 1, frees, live));
        PEAK_BYTES.set(PEAK_BYTES.get().max(live));
    }

    pub fn release(bytes: usize) {
        let (allocations, frees, live) = STATE.get();
        STATE.set((
            allocations,
            frees + 1,
            live.checked_sub(bytes)
                .expect("unbalanced test byte accounting"),
        ));
    }

    pub fn release_call() {
        RELEASE_CALLS.set(RELEASE_CALLS.get() + 1);
    }
}

/// Trial of Ints beyond 64 bits (bn-ox7c5). Never to land.
pub mod large {
    use std::{cmp::Ordering, collections::HashMap};
    /// The lowest 2^32 words stand for entries of a table.
    const BAND: i64 = i64::MIN;
    #[derive(Clone, PartialEq, Eq, Hash)]
    struct Big {
        negative: bool,
        limbs: Vec<u64>,
    }
    static mut TABLE: Vec<Big> = Vec::new();
    static mut FOUND: Option<HashMap<Big, u32>> = None;

    impl Big {
        fn of(word: i64) -> Self {
            if word >> 32 == i64::from(i32::MIN) {
                return unsafe { (&*(&raw const TABLE))[(word - BAND) as usize].clone() };
            }
            Self { negative: word < 0, limbs: if word == 0 { vec![] } else { vec![word.unsigned_abs()] } }
        }

        fn word(mut self) -> i64 {
            while self.limbs.last() == Some(&0) {
                self.limbs.pop();
            }
            match self.limbs[..] {
                [] => return 0,
                [one] if one < 1 << 63 && !(self.negative && one > (1 << 63) - (1 << 32)) => return if self.negative { -(one as i64) } else { one as i64 },
                _ => {}
            }
            // Also words that lie in the band themselves.
            let found = unsafe { (*(&raw mut FOUND)).get_or_insert_default() };
            let table = unsafe { &mut *(&raw mut TABLE) };
            let id = *found.entry(self).or_insert_with_key(|big| {
                table.push(big.clone());
                table.len() as u32 - 1
            });
            BAND + i64::from(id)
        }

        fn size(&self, other: &Self) -> Ordering {
            self.limbs.len().cmp(&other.limbs.len()).then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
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
                if carry > 0 { a.limbs.push(carry as u64) }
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

        /// By one limb, truncated.
        fn div(mut self, other: Self) -> Self {
            assert!(other.limbs.len() == 1, "the trial divides by one limb");
            let mut rest = 0u128;
            for limb in self.limbs.iter_mut().rev() {
                let now = rest << 64 | u128::from(*limb);
                *limb = (now / u128::from(other.limbs[0])) as u64;
                rest = now % u128::from(other.limbs[0]);
            }
            self.negative ^= other.negative;
            self
        }
    }

    pub fn show(word: i64) -> String {
        if word >> 32 != i64::from(i32::MIN) { return word.to_string() }
        let mut big = Big::of(word);
        let mut parts = vec![];
        while big.limbs.iter().any(|&limb| limb != 0) {
            let mut rest = 0u128;
            for limb in big.limbs.iter_mut().rev() {
                let now = rest << 64 | u128::from(*limb);
                *limb = (now / 1_000_000_000) as u64;
                rest = now % 1_000_000_000;
            }
            parts.push(rest);
        }
        let mut text = if big.negative { "-".to_string() } else { String::new() };
        text += &parts.pop().unwrap_or(0).to_string();
        parts.iter().rev().for_each(|part| text += &format!("{part:09}"));
        text
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nc_large_v1(args: *const i64, out: *mut i64, _: *mut u64) -> u32 {
        let [a, b, what] = unsafe { args.cast::<[i64; 3]>().read() };
        if what == 4 {
            // The word of an addition that wrapped once.
            let word = Big { negative: a >= 0, limbs: if a == 0 { vec![0, 1] } else if a > 0 { vec![(a as u64).wrapping_neg()] } else { vec![a as u64] } }.word();
            unsafe { out.write(word) };
            return 0;
        }
        let (a, b) = (Big::of(a), Big::of(b));
        let order = |a: &Big, b: &Big| match (a.negative, b.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, _) => a.size(b),
            _ => b.size(a),
        };
        let word = match what {
            0 => a.add(b).word(),
            1 => a.add(Big { negative: !b.negative, limbs: b.limbs }).word(),
            2 => a.mul(b).word(),
            3 => a.div(b).word(),
            12 => order(&a, &b).is_lt().into(),
            13 => order(&a, &b).is_le().into(),
            14 => order(&a, &b).is_gt().into(),
            _ => order(&a, &b).is_ge().into(),
        };
        unsafe { out.write(word) };
        0
    }
}
