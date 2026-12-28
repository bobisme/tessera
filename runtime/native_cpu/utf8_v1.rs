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
    let result = match unsafe { text(delimiter, delimiter_bytes) } {
        None => [0, INVALID_UTF8],
        Some("") => [0, RANGE],
        // A character is never part of another one, so bytes are enough.
        Some(sep) => unsafe { span(address, bytes) }.map_or([0, INVALID_UTF8], |s| {
            [count_separators(s, sep.as_bytes()) as u64 + 1, VALID]
        }),
    };
    unsafe { write(out, result) }
}

/// The one to seven bytes in `rest`, which end `text`, and then zeros. They
/// are read in few loads, because a word that is stored byte by byte cannot be
/// loaded until all of its stores are done.
#[inline]
fn last_word(text: &[u8], rest: &[u8]) -> [u8; 8] {
    let count = rest.len();
    let word = if let Some(&last) = text.last_chunk::<8>() {
        u64::from_le_bytes(last) >> (64 - count * 8)
    } else if let (Some(&a), Some(&b)) = (rest.first_chunk::<4>(), rest.last_chunk::<4>()) {
        let [a, b] = [a, b].map(|half| u64::from(u32::from_le_bytes(half)));
        a | b << (count * 8 - 32)
    } else {
        let byte = |at: usize| u64::from(rest[at]) << (at * 8);
        byte(0) | byte(count / 2) | byte(count - 1)
    };
    word.to_le_bytes()
}

/// Call `found` with a mask of each eight bytes that hold `byte`, and the
/// offset of the first of them. The mask has the high bit of each such byte.
#[inline]
fn masks(text: &[u8], byte: u8, mut found: impl FnMut(u64, usize)) {
    const LOW: u64 = u64::from_ne_bytes([0x7f; 8]);
    let same = |word: [u8; 8]| {
        let word = u64::from_le_bytes(word) ^ u64::from_ne_bytes([byte; 8]);
        !(((word & LOW) + LOW) | word) & !LOW
    };
    let (words, rest) = text.as_chunks::<8>();
    for (at, &word) in words.iter().enumerate() {
        found(same(word), at * 8);
    }
    if !rest.is_empty() {
        let word = last_word(text, rest);
        found(same(word) & ((1 << (rest.len() * 8)) - 1), words.len() * 8);
    }
}

fn count_byte(text: &[u8], byte: u8) -> usize {
    let mut count = 0;
    masks(text, byte, |mask, _| {
        // Add up eight bytes that are each zero or one.
        let ones = (mask >> 7).wrapping_mul(u64::from_ne_bytes([1; 8]));
        count += (ones >> 56) as usize;
    });
    count
}

/// Call `found` with the offset of each `byte`, in order.
fn each_byte(text: &[u8], byte: u8, mut found: impl FnMut(usize)) {
    masks(text, byte, |mut mask, at| {
        while mask != 0 {
            found(at + mask.trailing_zeros() as usize / 8);
            mask &= mask - 1;
        }
    });
}

/// The number of matches that [`each_separator`] finds.
pub(super) fn count_separators(text: &[u8], separator: &[u8]) -> usize {
    if let &[byte] = separator {
        return count_byte(text, byte);
    }
    let mut count = 0;
    each_separator(text, separator, |_| count += 1);
    count
}

/// Call `found` with the offset of each match of a separator, from left to
/// right and without overlaps. An empty one matches between characters and at
/// both ends.
#[inline]
pub(super) fn each_separator(text: &[u8], separator: &[u8], mut found: impl FnMut(usize)) {
    /// The longest separator that is compared at each match of its first byte.
    /// The general search does less work per byte, but takes longer to set up.
    const SHORT: usize = 8;
    if let &[byte] = separator {
        each_byte(text, byte, found);
    } else if (1..=SHORT).contains(&separator.len()) {
        let mut next = 0;
        each_byte(text, separator[0], |at| {
            if at >= next && text[at..].starts_with(separator) {
                found(at);
                next = at + separator.len();
            }
        });
    } else {
        // Both are whole texts, so their bytes match where the texts do.
        let [text, separator] = [text, separator].map(|bytes| unsafe {
            // SAFETY: callers pass the bytes of texts.
            str::from_utf8_unchecked(bytes)
        });
        text.match_indices(separator).for_each(|(at, _)| found(at));
    }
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
    // Negative i64 offsets become large u64s, so no lookup accepts them.
    let (start, end) = (start as usize, end as usize);
    // A part that starts and ends with ASCII lies between characters.
    let part = unsafe { span(address, bytes) }
        .filter(|_| byte_indices != 0)
        .and_then(|bytes| bytes.get(start..end))
        .filter(|part| part.is_ascii() && !part.is_empty());
    let result = if let Some(part) = part {
        [part.as_ptr() as u64, part.len() as u64, VALID]
    } else if let Some(s) = unsafe { text(address, bytes) } {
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

/// Whether a text is `[+-]?([0-9]+(.[0-9]*)?|.[0-9]+)([eE][+-]?[0-9]+)?`, as in the
/// interpreter's `value_ops.rs`.
fn is_decimal(text: &[u8]) -> bool {
    /// How many digits the text starts with, and the rest.
    fn digits(text: &[u8]) -> (usize, &[u8]) {
        let count = text.iter().take_while(|b| b.is_ascii_digit()).count();
        (count, &text[count..])
    }
    fn unsigned(text: &[u8]) -> &[u8] {
        match text {
            [b'+' | b'-', rest @ ..] => rest,
            _ => text,
        }
    }
    let (mut count, mut rest) = digits(unsigned(text));
    if let [b'.', fraction @ ..] = rest {
        let (more, after) = digits(fraction);
        (count, rest) = (count + more, after);
    }
    let mut valid = count > 0;
    if let [b'e' | b'E', exponent @ ..] = rest {
        (count, rest) = digits(unsigned(exponent));
        valid &= count > 0;
    }
    valid && rest.is_empty()
}

/// The value of a short decimal without an exponent, such as `-12.50`. At most
/// 15 digits and the power of ten to divide them by are exact in binary64, so
/// the one division gives the nearest value. None for any other text.
fn short_decimal(text: &[u8]) -> Option<f64> {
    const TENS: [f64; 16] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    let (negative, text) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    // Fifteen digits and a point.
    if text.len() > 16 {
        return None;
    }
    let (mut value, mut digits, mut places) = (0u64, 0, None);
    for &byte in text {
        let digit = byte.wrapping_sub(b'0');
        if digit < 10 {
            value = value * 10 + u64::from(digit);
            digits += 1;
        } else if byte == b'.' && places.is_none() {
            places = Some(digits);
        } else {
            return None;
        }
    }
    if digits == 0 || digits > 15 {
        return None;
    }
    let value = value as f64 / TENS[places.map_or(0, |whole| digits - whole)];
    Some(if negative { -value } else { value })
}

/// The nearest binary64 to a decimal spelling. Status one is any other text or
/// a value that is not finite, as in the interpreter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_to_f64_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let spelling = unsafe { span(address, bytes) };
    let result = if let Some(value) = spelling.and_then(short_decimal) {
        [value.to_bits(), VALID]
    } else if let Some(s) = spelling.filter(|s| is_decimal(s)) {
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

/// The address and length of a copy, as plain numbers for the words of a failure
/// (`Detail::Text`). Nothing releases it: every failure ends the program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_keep_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let kept = unsafe { span(address, bytes) }.unwrap_or_default();
    let kept = kept.to_vec().leak();
    unsafe { write(out, [kept.as_ptr() as u64, kept.len() as u64]) }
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
