//! Private ABI for admitted `Seq Int` spans and their independent owners.
//!
//! Inputs are initialized i64 spans (address, element count) and disjoint
//! word arrays. An empty span need not have a valid address. `get` borrows
//! storage and returns `(value, present)`, with zero for a missing value.
//! Allocation and copy return `(address, count, refused)`; release consumes
//! such an owner exactly once. Every helper returns transport status zero.
use std::{alloc, ptr, slice};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_seq_i64_get_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, len, index] = unsafe { args.cast::<[u64; 3]>().read() };
    // The typed caller has already admitted address, alignment and extent.
    // Avoid constructing a slice from a null pointer for the empty sequence.
    let items: &[i64] = if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, len as usize) }
    };
    let value = usize::try_from(index as i64)
        .ok()
        .and_then(|i| items.get(i));
    let result = value.map_or([0, 0], |&value| [value as u64, 1]);
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 2) };
    0
}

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
    let Ok(layout) = alloc::Layout::array::<i64>(len as usize) else {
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
    accounting::acquire(layout.size());
    [address as u64, len, 0]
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
    if result[1] != 0 {
        unsafe {
            ptr::copy_nonoverlapping(address as *const i64, result[0] as *mut i64, len as usize)
        };
    }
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
    if len != 0 {
        let layout = alloc::Layout::array::<i64>(len as usize).expect("runtime-owned extent");
        unsafe { alloc::dealloc(address as *mut u8, layout) };
        #[cfg(test)]
        accounting::release(layout.size());
    }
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

    pub fn acquire(bytes: usize) {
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
