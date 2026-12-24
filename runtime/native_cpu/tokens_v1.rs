//! Private word ABI that joins strings and runes, and that reads and quotes the tokens of
//! `std.json` with the sources that the interpreter compiles.
use super::{
    bytes_v1::{own_text, room, take, take_text, view},
    rows_v1::{self, Rows},
};

include!("../../src/composite/scalars/json/lexical.rs");
#[path = "../../src/composite/scalars/json/decode.rs"]
mod decode;
#[path = "../../src/composite/scalars/json/native_input.rs"]
#[allow(dead_code, unused_macros)] // Only the codecs of a schema read whole documents.
pub(super) mod native_input;
#[path = "../../src/composite/scalars/json/quote.rs"]
pub(super) mod quote;

/// Borrow a text, whose bytes were checked where they entered the program.
pub(super) unsafe fn text<'a>(loan: [u64; 2]) -> &'a str {
    unsafe { std::str::from_utf8_unchecked(view(loan)) }
}

/// `(address, bytes, refused)`: the strings of a sequence with a separator
/// between two.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_join_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, separator, bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let (pieces, separator) = unsafe { (Rows::read(address, count), text([separator, bytes])) };
    unsafe { publish_text(pieces.join(separator, room), out) }
}

/// `(address, bytes, refused)`: a text with every match of the second replaced
/// by the third. The same as joining the pieces of a split.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_replace_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [source, needle, with] = unsafe { args.cast::<[[u64; 2]; 3]>().read() };
    let [source, needle, with] = [source, needle, with].map(|loan| unsafe { text(loan) });
    unsafe { publish_text(rows_v1::replace(source, needle, with, room), out) }
}

/// `(address, bytes, refused)`: the Bytes of a sequence, one after the other,
/// in one allocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_join_bytes_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let joined = join(unsafe { Rows::read(address, count) }.chunks());
    unsafe { publish_bytes(joined, out) }
}

/// `(address, bytes, refused)`: the Bytes that a `Seq U8` holds. Its type
/// proves that each word is a byte.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_to_bytes_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    let words = unsafe { Rows::read(address, count) }.single_words();
    let packed = room(words.len()).and_then(|mut bytes| {
        bytes.extend(words.iter().map(|&word| word as u8));
        take(bytes)
    });
    unsafe { publish_bytes(packed, out) }
}

unsafe fn publish_bytes(owner: Option<[u64; 2]>, out: *mut u64) -> u32 {
    let [address, bytes] = owner.unwrap_or_default();
    let refused = owner.is_none().into();
    unsafe { out.cast::<[u64; 3]>().write([address, bytes, refused]) };
    0
}

/// An owner of all chunks. `None` when the allocator refuses.
fn join<'a>(chunks: impl Iterator<Item = &'a [u8]> + Clone) -> Option<[u64; 2]> {
    let size = chunks
        .clone()
        .try_fold(0_usize, |size, chunk| size.checked_add(chunk.len()))?;
    let mut joined = room(size)?;
    chunks.for_each(|chunk| joined.extend_from_slice(chunk));
    take(joined)
}

/// `(address, bytes, refused)`: the text made of a sequence of runes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_from_runes_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count] = unsafe { args.cast::<[u64; 2]>().read() };
    unsafe { publish_text(Rows::read(address, count).runes(), out) }
}

unsafe fn publish_text(text: Option<Vec<u8>>, out: *mut u64) -> u32 {
    let refused = text.is_none().into();
    let [address, bytes] = text.map(take_text).unwrap_or_default();
    unsafe { out.cast::<[u64; 3]>().write([address, bytes, refused]) };
    0
}

/// Bytes, an offset in them, the two limits and whether more may follow.
unsafe fn input<'a>(args: *const u64) -> (&'a [u8], usize, Limits, bool) {
    let [address, count, at, bytes, token_bytes, open] = unsafe { args.cast::<[u64; 6]>().read() };
    let limits = Limits {
        bytes: bytes as usize,
        token_bytes: token_bytes as usize,
    };
    let bytes = unsafe { view([address, count]) };
    (bytes, at as usize, limits, open != 0)
}

/// The offset and the next character after white space, or a negative code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_json_look_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let (bytes, at, limits, open) = unsafe { input(args) };
    let (at, rune) = decode::next(bytes, at, limits, open);
    unsafe { out.cast::<[u64; 2]>().write([at as u64, rune as u64]) };
    0
}

/// The offset after a token, a code, the owner of its text, and whether the
/// allocator refused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_json_token_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let (bytes, at, limits, open) = unsafe { input(args) };
    let (at, code, text) = decode::read(bytes, at, limits, open);
    let owned = own_text(text);
    let [address, count] = owned.unwrap_or_default();
    let result = [
        at as u64,
        code as u64,
        address,
        count,
        owned.is_none().into(),
    ];
    unsafe { out.cast::<[u64; 5]>().write(result) };
    0
}

/// The owner of a quoted text and its size, or no text and -1 above `cap`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_json_quote_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, cap] = unsafe { args.cast::<[u64; 3]>().read() };
    let text = unsafe { text([address, count]) };
    let result = match quote::string(text, cap as usize) {
        None => [0, 0, -1_i64 as u64],
        Some(quoted) => {
            let size = quoted.len() as u64;
            let [address, count] = take_text(quoted.into_bytes());
            [address, count, size]
        }
    };
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}
