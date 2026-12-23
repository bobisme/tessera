//! Private word ABI for synchronous UTF-8 loans and independent text output.
//! Callers supply readable word arrays and stable, initialized byte spans in
//! one allocation, plus disjoint writable result words. A span with zero
//! bytes can have any address. The status word for these approved helpers is
//! always zero; operation statuses are SSA results, not transport failures.

use std::{alloc, ptr, slice, str};

#[path = "bytes_layout.rs"]
mod bytes_layout;
use bytes_layout::layout;

const VALID: u64 = 0;
const RANGE: u64 = 1;
const INVALID_UTF8: u64 = 2;
const ALLOCATION: u64 = 3;

pub(super) unsafe fn text<'a>(address: u64, bytes: u64) -> Option<&'a str> {
    str::from_utf8(unsafe { span(address, bytes) }?).ok()
}

/// The bytes of a text, for operations that need not know that it is one.
unsafe fn span<'a>(address: u64, bytes: u64) -> Option<&'a [u8]> {
    if bytes == 0 {
        return Some(&[]);
    }
    if address == 0 || bytes > (isize::MAX as u64) - 2 || address.checked_add(bytes).is_none() {
        return None;
    }
    // The private caller owns the readable backing through this invocation.
    Some(unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) })
}

unsafe fn write<const N: usize>(out: *mut u64, words: [u64; N]) -> u32 {
    unsafe { ptr::copy_nonoverlapping(words.as_ptr(), out, N) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_len_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let result = unsafe { text(address, bytes) }
        .map_or([0, INVALID_UTF8], |s| [s.chars().count() as u64, VALID]);
    unsafe { write(out, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_split_count_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, bytes, delimiter, delimiter_bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let result = unsafe { text(address, bytes).zip(text(delimiter, delimiter_bytes)) }.map_or(
        [0, INVALID_UTF8],
        |(s, sep)| {
            if sep.is_empty() {
                [0, RANGE]
            } else if let &[byte] = sep.as_bytes() {
                let found = s.bytes().filter(|&other| other == byte).count();
                [found as u64 + 1, VALID]
            } else {
                [s.split(sep).count() as u64, VALID]
            }
        },
    );
    unsafe { write(out, result) }
}

/// Three-way comparison of the UTF-8 bytes, the interpreter's String order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_compare_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [left, left_bytes, right, right_bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let result = unsafe { span(left, left_bytes).zip(span(right, right_bytes)) }.map_or(
        [0, INVALID_UTF8],
        |(left, right)| {
            // Comparing no bytes reads an invalid address through a mask in
            // the C library, which costs hundreds of cycles.
            let order = if left.is_empty() || right.is_empty() {
                left.len().cmp(&right.len())
            } else {
                left.cmp(right)
            };
            [order as i64 as u64, VALID]
        },
    );
    unsafe { write(out, result) }
}

fn rune_slice(text: &str, start: usize, end: usize) -> Option<&str> {
    let count = end.checked_sub(start)?;
    let mut boundaries = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    let first = boundaries.nth(start)?;
    let last = if count == 0 {
        first
    } else {
        boundaries.nth(count - 1)?
    };
    text.get(first..last)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_slice_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes, start, end, byte_indices] = unsafe { args.cast::<[u64; 5]>().read() };
    let result = if let Some(s) = unsafe { text(address, bytes) } {
        // Negative i64 offsets become large u64s, so neither lookup accepts them.
        let (start, end) = (start as usize, end as usize);
        let part = if byte_indices == 0 {
            rune_slice(s, start, end)
        } else {
            s.get(start..end)
        };
        part.map_or([0, 0, RANGE], |s| {
            [s.as_ptr() as u64, s.len() as u64, VALID]
        })
    } else {
        [0, 0, INVALID_UTF8]
    };
    unsafe { write(out, result) }
}

/// A view without the Unicode White_Space at either end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_trim_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let result = unsafe { text(address, bytes) }.map_or([0, 0, INVALID_UTF8], |s| {
        let part = s.trim_matches(whitespace);
        [part.as_ptr() as u64, part.len() as u64, VALID]
    });
    unsafe { write(out, result) }
}

/// Whether a text is `[+-]?[0-9]+(.[0-9]+)?([eE][+-]?[0-9]+)?`, as in the
/// interpreter's `value_ops.rs`.
fn is_decimal(text: &[u8]) -> bool {
    fn digits(text: &[u8]) -> Option<&[u8]> {
        let count = text.iter().take_while(|b| b.is_ascii_digit()).count();
        (count > 0).then(|| &text[count..])
    }
    fn signed(text: &[u8]) -> Option<&[u8]> {
        digits(match text {
            [b'+' | b'-', rest @ ..] => rest,
            _ => text,
        })
    }
    fn end(text: &[u8]) -> Option<&[u8]> {
        let mut rest = signed(text)?;
        if let [b'.', fraction @ ..] = rest {
            rest = digits(fraction)?;
        }
        if let [b'e' | b'E', exponent @ ..] = rest {
            rest = signed(exponent)?;
        }
        Some(rest)
    }
    end(text).is_some_and(<[u8]>::is_empty)
}

/// The nearest binary64 to a decimal spelling. Status one is any other text or
/// a value that is not finite, as in the interpreter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_to_f64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let spelling = unsafe { span(address, bytes) }.filter(|s| is_decimal(s));
    let result = if let Some(s) = spelling {
        // A decimal is ASCII.
        let value = unsafe { str::from_utf8_unchecked(s) }.parse::<f64>().ok();
        let finite = value.filter(|value| value.is_finite());
        finite.map_or([0, 1], |value| [value.to_bits(), VALID])
    } else {
        unsafe { text(address, bytes) }.map_or([0, INVALID_UTF8], |_| [0, 1])
    };
    unsafe { write(out, result) }
}

/// The Unicode White_Space property, a stable set of 25 scalars.
pub(super) fn whitespace(ch: char) -> bool {
    matches!(ch, '\t'..='\r' | ' ' | '\u{85}' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_copy_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let result = match unsafe { text(address, bytes) } {
        None => [0, 0, INVALID_UTF8],
        Some("") => [0, 0, VALID],
        Some(s) => {
            #[cfg(test)]
            let denied = accounting::deny();
            #[cfg(not(test))]
            let denied = false;
            let copy = match layout(s.len()) {
                Some(layout) if !denied => unsafe { alloc::alloc(layout) },
                _ => ptr::null_mut(),
            };
            if copy.is_null() {
                [0, 0, ALLOCATION]
            } else {
                unsafe { ptr::copy_nonoverlapping(s.as_ptr(), copy, s.len()) };
                #[cfg(test)]
                accounting::acquire(s.len());
                [copy as u64, bytes, VALID]
            }
        }
    };
    // All three paths initialize a handle. The empty handle is a no-op owner,
    // including on denial; generated cleanup may always release it.
    unsafe { write(out, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_release_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    #[cfg(test)]
    accounting::release_call();
    if bytes != 0 {
        let layout = layout(bytes as usize).expect("runtime-owned byte length");
        unsafe { alloc::dealloc(address as *mut u8, layout) };
        #[cfg(test)]
        accounting::release(bytes as usize);
    }
    0
}

#[cfg(test)]
#[allow(dead_code)] // Individual runtime fixtures use different accounting controls.
pub mod accounting {
    use std::cell::Cell;
    thread_local! {
        static COUNTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static RELEASE_CALLS: Cell<usize> = const { Cell::new(0) };
        // Payload only: allocation metadata and the borrowed source are excluded.
        static BYTES: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static DENY_AFTER: Cell<Option<usize>> = const { Cell::new(None) };
        static COPIED: Cell<usize> = const { Cell::new(0) };
    }
    /// Bytes ever copied into an independent string.
    pub fn copied() -> usize {
        COPIED.get()
    }
    pub fn counts() -> (usize, usize) {
        COUNTS.get()
    }
    pub fn release_calls() -> usize {
        RELEASE_CALLS.get()
    }
    pub fn bytes() -> (usize, usize) {
        BYTES.get()
    }
    pub fn deny_next() {
        deny_after(0);
    }
    pub fn deny_after(allowed: usize) {
        DENY_AFTER.set(Some(allowed));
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
        COPIED.set(COPIED.get() + bytes);
        let (a, r) = COUNTS.get();
        COUNTS.set((a + 1, r));
        let (live, peak) = BYTES.get();
        let live = live
            .checked_add(bytes)
            .expect("test byte accounting overflow");
        BYTES.set((live, peak.max(live)));
    }
    /// A live owner that grew in place.
    pub fn grow(bytes: usize) {
        let (live, peak) = BYTES.get();
        BYTES.set((live + bytes, peak.max(live + bytes)));
    }
    pub(super) fn release(bytes: usize) {
        let (a, r) = COUNTS.get();
        COUNTS.set((a, r + 1));
        let (live, peak) = BYTES.get();
        BYTES.set((
            live.checked_sub(bytes)
                .expect("unbalanced test byte accounting"),
            peak,
        ));
    }
    pub(super) fn release_call() {
        RELEASE_CALLS.set(RELEASE_CALLS.get() + 1);
    }
}
