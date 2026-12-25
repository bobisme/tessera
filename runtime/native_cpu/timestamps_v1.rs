//! The text of a timestamp, from the source that the interpreter uses.
use super::bytes_v1::{own_text, view};

#[allow(dead_code)] // The compiler puts the refusals in a program.
#[path = "../../src/modules/timestamp_text.rs"]
mod timestamp_text;

/// The owner of the text, and why there is none: 1 if the allocator refused,
/// and from 2 the refusals of `timestamp_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_timestamp_text_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [stamp, zone, zone_bytes, rules, rules_bytes] = unsafe { args.cast::<[u64; 5]>().read() };
    // No zone and no rules are empty, so text that is not UTF-8 is refused.
    let text = |lanes| std::str::from_utf8(unsafe { view(lanes) }).unwrap_or_default();
    let (zone, rules) = (text([zone, zone_bytes]), text([rules, rules_bytes]));
    let [address, count, status] = match timestamp_text::format(stamp as i64, zone, rules) {
        Ok(text) => own_text(text.into()).map_or([0, 0, 1], |[address, count]| [address, count, 0]),
        Err(why) => [0, 0, why as u64 + 2],
    };
    unsafe { out.cast::<[u64; 3]>().write([address, count, status]) };
    0
}
