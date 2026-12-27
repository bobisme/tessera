//! Random keys, and draws from them with the source that the interpreter uses.
use super::{
    bytes_v1::{own, room, take, view},
    rows_v1,
};

#[path = "random_keys.rs"]
pub(super) mod keys;
#[allow(dead_code)]
#[path = "../../src/random.rs"]
mod random;

use keys::LABEL;
use random::{Distribution, Error, FloatDistribution, Key, Label};
use serde_json::Value;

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

/// Write an owner, or why there is none: 1 when the allocator refused, and 2 for
/// an argument that makes no key.
unsafe fn made(owner: Result<[u64; 2], u64>, out: *mut u64) -> u32 {
    let [address, count] = owner.unwrap_or_default();
    let why = owner.err().unwrap_or_default();
    unsafe { out.cast::<[u64; 3]>().write([address, count, why]) };
    0
}

/// The key of a seed, which must not be negative.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_key_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let seed = u64::try_from(unsafe { args.cast::<i64>().read() }).map_err(|_| 2);
    let owner = seed.and_then(|seed| own(&keys::seeded(seed)).ok_or(1));
    unsafe { made(owner, out) }
}

/// The JSON of a key, and whether the allocator refused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_save_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let key = unsafe { view(args.cast::<[u64; 2]>().read()) };
    let text = keys::print(key).expect("a random key");
    unsafe { made(take(text.into_bytes()).ok_or(1), out) }
}

/// The key that a text describes. `run` refuses a repeated field here, while
/// [`keys::read`] sees only the last one, as `run` does for a program's input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_restore_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let text = unsafe { view(args.cast::<[u64; 2]>().read()) };
    let value = str::from_utf8(text)
        .ok()
        .and_then(|text| serde_json::from_str(text).ok())
        .filter(|value| members(value) == written_members(text));
    let key = value.as_ref().and_then(keys::read).ok_or(2);
    let owner = key.and_then(|key| take(key).ok_or(1));
    unsafe { made(owner, out) }
}

/// The members of all objects in a value, which holds one of each name.
fn members(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(members).sum(),
        Value::Object(fields) => fields.len() + fields.values().map(members).sum::<usize>(),
        _ => 0,
    }
}

/// The members that valid JSON writes: its colons outside strings.
fn written_members(text: &[u8]) -> usize {
    let (mut count, mut quoted, mut escaped) = (0, false, false);
    for &byte in text {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => {}
        }
    }
    count
}

/// `(key, count, descriptor, entry)` to the keys that the labels from zero
/// derive. The limit comes before any allocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_split_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes, count, descriptor, length, entry] =
        unsafe { args.cast::<[u64; 6]>().read() };
    if count > 1_000_000 {
        return unsafe { made(Err(2), out) };
    }
    let key = unsafe { view([address, bytes]) };
    let schema = rows_v1::schema(descriptor, length, entry);
    let last = |row| keys::int(row as i64);
    let children = rows_v1::extensions(schema, key, count as usize, last);
    unsafe { rows_v1::publish(children, out) }
}

/// An F64 from zero up to one, and whether the index was negative.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_unit_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, index] = unsafe { args.cast::<[u64; 3]>().read() };
    let result = match u64::try_from(index as i64) {
        Err(_) => [0, 1],
        Ok(index) => {
            let key = key(unsafe { view([address, count]) });
            let draw = key.prepare_float(FloatDistribution::UniformF64);
            [draw.at(index).to_bits(), 0]
        }
    };
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// Only the reader and these helpers make keys, so these bytes are one.
fn key(bytes: &[u8]) -> Key {
    let (seed, labels) = keys::parts(bytes).expect("a random key");
    let label = |label| match label {
        keys::Label::Int(label) => Label::Int(label),
        keys::Label::Text(label) => Label::Text(label.into()),
    };
    Key::with_path(seed, labels.into_iter().map(label).collect())
}
