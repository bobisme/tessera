//! The extended graphemes of a text, from the crate that the interpreter uses
//! (`bn-72zt2`). `rows_v1.rs` has to compile without crates.
use super::{
    rows_v1::{Block, STRING, pieces, publish, text},
    sequence_i64_v1::nc_seq_i64_alloc_v1,
};
use unicode_segmentation::UnicodeSegmentation;

/// The offset where each grapheme starts.
fn starts(text: &str) -> impl Iterator<Item = usize> {
    text.grapheme_indices(true).map(|(at, _)| at)
}

/// The graphemes, as rows of one String over one copy of the text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_graphemes_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let text = unsafe { text(address, bytes) };
    // As pieces between separators without a width, but an empty text has none.
    let block = match starts(text).count() {
        0 => Block::allocate(STRING, 0),
        count => pieces(text, count - 1, 0, |cut| {
            starts(text).skip(1).for_each(cut);
        }),
    };
    unsafe { publish(block, out) }
}

/// The UTF-8 byte offset of every grapheme and of the end, as a `Seq Int` span.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_unicode_grapheme_offsets_v1(
    args: *const u64,
    out: *mut u64,
    fail: *mut u64,
) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let text = unsafe { text(address, bytes) };
    let count = starts(text).count() as u64 + 1;
    unsafe { nc_seq_i64_alloc_v1(&raw const count, out, fail) };
    let span = unsafe { out.read() } as *mut i64;
    if !span.is_null() {
        for (i, at) in starts(text).chain([text.len()]).enumerate() {
            unsafe { span.add(i).write(at as i64) };
        }
    }
    0
}
