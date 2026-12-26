//! Searching with regular expressions, from the source that the interpreter
//! uses (`bn-yz57o`). Only the launcher for such programs has it.
use super::{
    recursion_v1,
    rows_v1::{publish, schema, span_rows},
};
use std::slice;

#[path = "../../src/composite/scalars/regex.rs"]
mod search;

/// The words of an `Option (Int, Int)`: whether it is `Some`, and both numbers.
pub(super) type Span = [u64; 3];

/// Every match and its groups, or `None` if the allocator refused.
struct Found {
    spans: Vec<Span>,
    matches: usize,
}

fn find(pattern: &str, text: &str, limit: usize) -> Result<Option<Found>, String> {
    let mut found = Some(Found {
        spans: Vec::new(),
        matches: 0,
    });
    search::search(pattern, text, limit, |groups| {
        let Some(all) = &mut found else {
            return;
        };
        if all.spans.try_reserve(groups.len()).is_err() {
            found = None;
            return;
        }
        all.matches += 1;
        all.spans.extend(groups.map(|span| match span {
            Some([start, end]) => [1, start as u64, end as u64],
            None => [0; 3],
        }));
    })?;
    Ok(found)
}

unsafe fn text<'a>(address: u64, bytes: u64) -> &'a str {
    if bytes == 0 {
        return "";
    }
    // A verified loan always views a complete string.
    unsafe {
        let bytes = slice::from_raw_parts(address as *const u8, bytes as usize);
        std::str::from_utf8_unchecked(bytes)
    }
}

/// `(pattern, text, limit, descriptor, entry)` to `(address, matches, refused,
/// message, bytes)`. A limit of zero or less finds all. The last two words are
/// zero, or the text of a failure (`Detail::Text`), which nothing releases.
///
/// Compiling a deeply nested pattern took 0.3 MiB of stack, which a task may not
/// have. So all of this runs on the stack for recursion, which has room for it
/// also inside the deepest recursion. It calls nothing of the program.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_regex_spans_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [
        pattern,
        pattern_bytes,
        address,
        bytes,
        limit,
        descriptor,
        length,
        entry,
    ] = unsafe { args.cast::<[u64; 8]>().read() };
    let (pattern, text) = unsafe { (text(pattern, pattern_bytes), text(address, bytes)) };
    let limit = usize::try_from(limit as i64).unwrap_or(0);
    let found = recursion_v1::with_room(|| find(pattern, text, limit));
    let (block, message) = match found {
        Some(Ok(Some(found))) => {
            let schema = schema(descriptor, length, entry);
            (span_rows(schema, &found.spans, found.matches), "")
        }
        None | Some(Ok(None)) => (None, ""),
        // The rows are empty then, and not refused.
        Some(Err(message)) => (span_rows(0, &[], 0), &*message.leak()),
    };
    unsafe {
        publish(block, out);
        let words = [message.as_ptr() as u64, message.len() as u64];
        out.add(3).cast::<[u64; 2]>().write(words);
    }
    0
}
