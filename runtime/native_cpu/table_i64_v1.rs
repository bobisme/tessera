//! Ordered Int tables use flat admitted spans: map words are key/value pairs
//! and set words are keys. Returned spans obey the Seq Int ownership ABI.
#[path = "../../src/composite/scalars/table_storage.rs"]
#[allow(dead_code)] // The production storage also supports non-integer keys.
mod table_storage;

use self::table_storage::{Key, Table, increment_frequency};
use super::{sequence_i64_v1, utf8_v1};
use std::{fmt::Write, ptr, slice};

unsafe fn words<'a>(address: u64, len: u64) -> &'a [i64] {
    if len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, len as usize) }
    }
}

fn ordered(input: &[i64], width: usize) -> Table<i64> {
    let mut table = Table::default();
    for entry in input.chunks_exact(width) {
        table.insert(
            Key::Int(entry[0]),
            entry.get(1).copied().unwrap_or_default(),
        );
    }
    table
}

fn int(key: &Key) -> i64 {
    match key {
        Key::Int(value) => *value,
        _ => unreachable!("this ABI creates only Int keys"),
    }
}

fn write_words(table: &Table<i64>, width: usize, words: &mut [i64]) {
    for ((key, value), row) in table.iter().zip(words.chunks_exact_mut(width)) {
        row[0] = int(key);
        if width == 2 {
            row[1] = *value;
        }
    }
}

#[allow(dead_code)] // Used by the packaged admission path, not private fixtures.
pub(super) fn canonicalize(words: &mut Vec<i64>, width: usize) {
    let table = ordered(words, width);
    words.truncate(table.len() * width);
    write_words(&table, width, words);
}

unsafe fn publish(table: &Table<i64>, width: usize, out: *mut u64) -> u32 {
    let mut result = [0, 0, 1];
    if let Some(len) = table.len().checked_mul(width) {
        let len = len as u64;
        unsafe {
            sequence_i64_v1::nc_seq_i64_alloc_v1(&len, result.as_mut_ptr(), ptr::null_mut());
        }
        if result[1] != 0 {
            let flat = unsafe { slice::from_raw_parts_mut(result[0] as *mut i64, len as usize) };
            write_words(table, width, flat);
        }
    }
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_build_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, len, width] = unsafe { args.cast::<[u64; 3]>().read() };
    let table = ordered(unsafe { words(address, len) }, width as usize);
    unsafe { publish(&table, width as usize, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_change_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, len, width, key, value, insert] = unsafe { args.cast::<[u64; 6]>().read() };
    let mut table = ordered(unsafe { words(address, len) }, width as usize);
    let key = Key::Int(key as i64);
    if insert == 0 {
        table.remove(&key);
    } else {
        table.insert(key, value as i64);
    }
    unsafe { publish(&table, width as usize, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_query_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, len, width, key] = unsafe { args.cast::<[u64; 4]>().read() };
    let table = ordered(unsafe { words(address, len) }, width as usize);
    let result = match table.get(&Key::Int(key as i64)) {
        Some(value) => [*value as u64, 1],
        None => [0, 0],
    };
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 2) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_equal_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [left, left_len, width, right, right_len] = unsafe { args.cast::<[u64; 5]>().read() };
    // Admission has already removed duplicates. Unequal extents therefore
    // mean unequal cardinalities, and identical spans need no table index.
    let mut equal = false;
    if left_len == right_len {
        let left = unsafe { words(left, left_len) };
        let right = unsafe { words(right, right_len) };
        let width = width as usize;
        equal = left == right || ordered(left, width) == ordered(right, width);
    }
    unsafe { out.write(u64::from(equal)) };
    0
}

/// `(address, word count, status)` with 0 on success, 1 on allocation
/// refusal, and 2 on count overflow. Both failures return an empty owner.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_frequencies_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, len] = unsafe { args.cast::<[u64; 2]>().read() };
    let mut table = Table::default();
    for &item in unsafe { words(address, len) } {
        let count = table.get_or_insert(Key::Int(item), 0);
        if increment_frequency(count).is_err() {
            unsafe { out.cast::<[u64; 3]>().write([0, 0, 2]) };
            return 0;
        }
    }
    unsafe { publish(&table, 2, out) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_pair_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, len, index] = unsafe { args.cast::<[u64; 3]>().read() };
    let pairs = unsafe { words(address, len) };
    let pair = usize::try_from(index as i64)
        .ok()
        .and_then(|index| pairs.chunks_exact(2).nth(index));
    let result = pair.map_or([0, 0, 0], |pair| [pair[0] as u64, pair[1] as u64, 1]);
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_table_i64_sorted_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [address, len, width] = unsafe { args.cast::<[u64; 3]>().read() };
    let table = ordered(unsafe { words(address, len) }, width as usize);
    let mut json = String::from("[");
    for (index, (key, value)) in table.sorted().into_iter().enumerate() {
        if index != 0 {
            json.push(',');
        }
        let key = int(key);
        if width == 2 {
            write!(json, "[{key},{value}]").unwrap();
        } else {
            write!(json, "{key}").unwrap();
        }
    }
    json.push(']');
    let words = [json.as_ptr() as u64, json.len() as u64];
    let mut result = [0; 3];
    unsafe { utf8_v1::nc_utf8_copy_v1(words.as_ptr(), result.as_mut_ptr(), ptr::null_mut()) };
    result[2] = u64::from(result[2] != 0);
    unsafe { ptr::copy_nonoverlapping(result.as_ptr(), out, 3) };
    0
}
