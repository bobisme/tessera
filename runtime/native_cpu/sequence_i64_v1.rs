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

#[allow(dead_code)]
#[path = "totals.rs"]
pub(crate) mod totals;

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

/// `(total, fits)` of the items: their product if the last word is 1, else their
/// sum. Generated loops come here if a step does not fit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_total_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, len, multiply] = unsafe { args.cast::<[u64; 3]>().read() };
    let items: &[i64] = if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, len as usize) }
    };
    let found = total(items.iter().copied(), multiply);
    unsafe { out.cast::<[u64; 2]>().write(found) };
    0
}

pub(super) fn total(items: impl Iterator<Item = i64>, multiply: u64) -> [u64; 2] {
    let found = if multiply == 1 {
        totals::product(items)
    } else {
        totals::sum(items)
    };
    found.map_or([0, 0], |total| [total as u64, 1])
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
        static REBUILT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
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

    /// Rows that moved because their block grew, and keys hashed for an index.
    pub fn rebuilt() -> (usize, usize) {
        REBUILT.get()
    }

    pub fn moved(rows: usize) {
        let (moved, hashed) = REBUILT.get();
        REBUILT.set((moved + rows, hashed));
    }

    pub fn hashed() {
        let (moved, hashed) = REBUILT.get();
        REBUILT.set((moved, hashed + 1));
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
