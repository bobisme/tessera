//! Random keys, and draws from them with the source that the interpreter uses.
use super::bytes_v1::{room, take, view};

#[path = "random_keys.rs"]
pub(super) mod keys;
#[allow(dead_code)]
#[path = "../../src/random.rs"]
mod random;

use random::{Distribution, Error, Key, Label};

/// The bytes of a label, without those of its text.
const LABEL: usize = 9;

/// The owner of a child of a key, and whether the allocator refused.
unsafe fn derive(key: [u64; 2], more: usize, push: impl FnOnce(&mut Vec<u8>), out: *mut u64) {
    let key = unsafe { view(key) };
    let child = key.len().checked_add(more).and_then(room);
    let owned = child.and_then(|mut child| {
        child.extend_from_slice(key);
        push(&mut child);
        take(child)
    });
    let [address, count] = owned.unwrap_or_default();
    let result = [address, count, owned.is_none().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_derive_int_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, label] = unsafe { args.cast::<[u64; 3]>().read() };
    let push = |key: &mut Vec<u8>| keys::push_int(key, label as i64);
    unsafe { derive([address, count], LABEL, push, out) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_derive_text_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, count, text, bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let label = unsafe { view([text, bytes]) };
    let push = |key: &mut Vec<u8>| keys::push_text(key, label);
    unsafe { derive([address, count], LABEL + label.len(), push, out) };
    0
}

/// An Int in the half-open range, and why there is none: 1 for a negative
/// index, 2 for an empty range and 3 when each attempt was rejected.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_int_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, index, lower, upper] = unsafe { args.cast::<[u64; 5]>().read() };
    let (lower, upper) = (lower as i64, upper as i64);
    let draw = |index| {
        let key = key(unsafe { view([address, count]) });
        key.prepare(Distribution::UniformI64 { lower, upper })
            .and_then(|draw| draw.at(index))
    };
    let result = match u64::try_from(index as i64).map(draw) {
        Err(_) => [0, 1],
        Ok(Ok(value)) => [value as u64, 0],
        Ok(Err(Error::RetryExhausted { .. })) => [0, 3],
        Ok(Err(_)) => [0, 2],
    };
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// Only the reader and `derive` make keys, so these bytes are one.
fn key(bytes: &[u8]) -> Key {
    let (seed, labels) = keys::parts(bytes).expect("a random key");
    let label = |label| match label {
        keys::Label::Int(label) => Label::Int(label),
        keys::Label::Text(label) => Label::Text(label.into()),
    };
    Key::with_path(seed, labels.into_iter().map(label).collect())
}
