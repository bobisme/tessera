//! Private word ABI for owned raw bytes. A handle is an address and a byte
//! count, both zero when empty, so generated cleanup may always release it.
use std::{alloc, borrow::Cow, ptr, slice, str};

#[path = "bytes_layout.rs"]
mod bytes_layout;
use bytes_layout::layout;
#[path = "byte_search.rs"]
mod byte_search;

/// Copy bytes into an independent owner. `None` when the allocator refuses.
pub(super) fn own(bytes: &[u8]) -> Option<[u64; 2]> {
    if bytes.is_empty() {
        return Some([0, 0]);
    }
    let copy = unsafe { alloc::alloc(layout(bytes.len())?) };
    if copy.is_null() {
        return None;
    }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len()) };
    #[cfg(test)]
    accounting::copied(bytes.len());
    Some([copy as u64, bytes.len() as u64])
}

/// Grow or shrink the storage of an owner, which keeps its contents up to the
/// smaller length. `None` leaves the owner as it was.
fn resize([address, old]: [u64; 2], new: usize) -> Option<*mut u8> {
    let old = layout(old as usize)?;
    let new = layout(new)?;
    if old == new {
        return Some(address as *mut u8);
    }
    // Growth may move everything written so far.
    #[cfg(test)]
    accounting::copied(old.size());
    let moved = unsafe { alloc::realloc(address as *mut u8, old, new.size()) };
    (!moved.is_null()).then_some(moved)
}

/// Append `part` to an owner that it does not view.
fn extend(owner: [u64; 2], part: &[u8]) -> Option<[u64; 2]> {
    let [_, old] = owner;
    if old == 0 {
        return own(part);
    }
    if part.is_empty() {
        return Some(owner);
    }
    let len = (old as usize).checked_add(part.len())?;
    let bytes = resize(owner, len)?;
    unsafe { ptr::copy_nonoverlapping(part.as_ptr(), bytes.add(old as usize), part.len()) };
    #[cfg(test)]
    accounting::copied(part.len());
    Some([bytes as u64, len as u64])
}

/// Move a vector's bytes into an independent owner of a text. A vector from
/// [`room`] is not reallocated; for another one, a refusal aborts.
#[inline]
pub(super) fn take_text(bytes: Vec<u8>) -> [u64; 2] {
    let len = bytes.len();
    let Some(owner) = take(bytes) else {
        alloc::handle_alloc_error(layout(len).expect("a vector's length"))
    };
    #[cfg(test)]
    if len != 0 {
        super::utf8_v1::accounting::acquire(len);
    }
    owner
}

/// An empty vector with the allocation of an owner of `len` bytes.
///
/// This, [`take`] and [`take_text`] are inline because a vector returned through
/// memory is written as words and read as pairs of words. The processor stalls
/// on that for longer than a short text takes to build.
#[inline]
pub(super) fn room(len: usize) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let layout = layout(len)?;
    let bytes = unsafe { alloc::alloc(layout) };
    // SAFETY: the global allocator made it with the layout of this capacity.
    (!bytes.is_null()).then(|| unsafe { Vec::from_raw_parts(bytes, 0, layout.size()) })
}

/// An independent owner of a text. `None` when the allocator refuses.
pub(super) fn own_text(text: Cow<'_, str>) -> Option<[u64; 2]> {
    let bytes = match text {
        Cow::Owned(text) => text.into_bytes(),
        Cow::Borrowed(text) => {
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(text.len()).ok()?;
            bytes.extend_from_slice(text.as_bytes());
            bytes
        }
    };
    Some(take_text(bytes))
}

/// Move a vector's bytes into an independent owner of bytes.
#[inline]
pub(super) fn take(bytes: Vec<u8>) -> Option<[u64; 2]> {
    let mut bytes = std::mem::ManuallyDrop::new(bytes);
    let (len, capacity) = (bytes.len(), bytes.capacity());
    let address = bytes.as_mut_ptr();
    if capacity == 0 {
        return Some([0, 0]);
    }
    let from = alloc::Layout::array::<u8>(capacity).ok()?;
    if len == 0 {
        unsafe { alloc::dealloc(address, from) };
        return Some([0, 0]);
    }
    let owned = layout(len)?;
    let address = if from == owned {
        address
    } else {
        unsafe { alloc::realloc(address, from, owned.size()) }
    };
    (!address.is_null()).then_some([address as u64, len as u64])
}

/// Borrow a verified handle for this synchronous call.
pub(super) unsafe fn view<'a>([address, bytes]: [u64; 2]) -> &'a [u8] {
    if bytes == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_copy_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        let copy = own(view(args.cast::<[u64; 2]>().read()));
        let [address, bytes] = copy.unwrap_or_default();
        out.cast::<[u64; 3]>()
            .write([address, bytes, copy.is_none().into()]);
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_release_v1(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    if bytes != 0 {
        let layout = layout(bytes as usize).expect("runtime-owned byte length");
        unsafe { alloc::dealloc(address as *mut u8, layout) };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_same_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [a, b, c, d] = unsafe { args.cast::<[u64; 4]>().read() };
    unsafe { out.write((view([a, b]) == view([c, d])).into()) };
    0
}

/// Take an owner and append a borrowed part: `(address, bytes, refused)`. A
/// refusal returns the taken owner, still valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_extend_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, bytes, part, count] = unsafe { args.cast::<[u64; 4]>().read() };
    let owner = [address, bytes];
    let grown = extend(owner, unsafe { view([part, count]) });
    let [address, bytes] = grown.unwrap_or(owner);
    let result = [address, bytes, grown.is_none().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// The same for a text and a part of one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_utf8_extend_v1(args: *const u64, out: *mut u64, fail: *mut u64) -> u32 {
    #[cfg(test)]
    {
        use super::utf8_v1::accounting;
        let [_, old, _, added] = unsafe { args.cast::<[u64; 4]>().read() };
        if accounting::deny() {
            let owner = unsafe { args.cast::<[u64; 2]>().read() };
            unsafe { out.cast::<[u64; 3]>().write([owner[0], owner[1], 1]) };
            return 0;
        }
        match (old, added) {
            (_, 0) => {}
            (0, _) => accounting::acquire(added as usize),
            _ => accounting::grow(added as usize),
        }
    }
    unsafe { nc_bytes_extend_v1(args, out, fail) }
}

/// A view of `bytes`, with the empty handle for no bytes.
fn handle(bytes: &[u8]) -> [u64; 2] {
    if bytes.is_empty() {
        [0, 0]
    } else {
        [bytes.as_ptr() as u64, bytes.len() as u64]
    }
}

/// Text already has the storage of its bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_encode_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        let text = view(args.cast::<[u64; 2]>().read());
        out.cast::<[u64; 2]>().write(handle(text));
    }
    0
}

/// Tag 0 with the text in place, or tag 1 with the first invalid offset.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_decode_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let bytes = unsafe { view(args.cast::<[u64; 2]>().read()) };
    let [address, count] = handle(bytes);
    let result = match str::from_utf8(bytes) {
        Ok(_) => [0, address, count, 0],
        Err(error) => [1, 0, 0, error.valid_up_to() as u64],
    };
    unsafe { out.cast::<[u64; 4]>().write(result) };
    0
}

/// The owner of a text with U+FFFD for each malformed part, and whether the
/// allocator refused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_decode_lossy_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let bytes = unsafe { view(args.cast::<[u64; 2]>().read()) };
    let owned = own_text(String::from_utf8_lossy(bytes));
    let [address, count] = owned.unwrap_or_default();
    let result = [address, count, owned.is_none().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// The characters of `chunk` that follow an unfinished one of at most three
/// bytes, as two parts, and the bytes of a new unfinished one. The offset of
/// an invalid byte counts from the first byte of `carry`.
fn decode_chunk<'a>(
    carry: &[u8],
    chunk: &'a [u8],
    joined: &'a mut [u8; 4],
) -> Result<([&'a [u8]; 2], &'a [u8]), usize> {
    if carry.len() > 3 {
        return Err(0);
    }
    joined[..carry.len()].copy_from_slice(carry);
    let mut end = carry.len();
    let mut rest = chunk;
    while let Err(error) = str::from_utf8(&joined[..end]) {
        if error.error_len().is_some() {
            return Err(0);
        }
        let Some((&byte, after)) = rest.split_first() else {
            return Ok(([&[]; 2], &joined[..end]));
        };
        // An unfinished character has at most three bytes.
        joined[end] = byte;
        end += 1;
        rest = after;
    }
    let valid = match str::from_utf8(rest) {
        Ok(_) => rest.len(),
        Err(error) if error.error_len().is_some() => {
            return Err(end + error.valid_up_to());
        }
        Err(error) => error.valid_up_to(),
    };
    let (text, pending) = rest.split_at(valid);
    Ok(([&joined[..end], text], pending))
}

/// Tag, text owner, owner of the unfinished character, offset, and whether
/// the allocator refused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_decode_chunk_v1(
    args: *const u64,
    out: *mut u64,
    _: *mut u64,
) -> u32 {
    let [chunk, carry] = unsafe { args.cast::<[[u64; 2]; 2]>().read().map(|part| view(part)) };
    let mut joined = [0; 4];
    let result = match decode_chunk(carry, chunk, &mut joined) {
        Err(offset) => [1, 0, 0, 0, 0, offset as u64, 0],
        Ok((parts, pending)) => {
            let text = room(parts[0].len() + parts[1].len());
            match text.and_then(|text| Some((text, own(pending)?))) {
                None => [0, 0, 0, 0, 0, 0, 1],
                Some((mut text, [pending, unfinished])) => {
                    parts.iter().for_each(|part| text.extend_from_slice(part));
                    let [address, count] = take_text(text);
                    [0, address, count, pending, unfinished, 0, 0]
                }
            }
        }
    };
    unsafe { out.cast::<[u64; 7]>().write(result) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_get_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, at] = unsafe { args.cast::<[u64; 3]>().read() };
    // A negative offset is larger than any value.
    let found = unsafe { view([address, count]) }.get(at as usize);
    let word = found.map_or(0, |&byte| byte.into());
    unsafe { out.cast::<[u64; 2]>().write([word, found.is_some().into()]) };
    0
}

/// A view of `start..end`, and whether that range lies in the bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_slice_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, start, end] = unsafe { args.cast::<[u64; 4]>().read() };
    let part = unsafe { view([address, count]) }.get(start as usize..end as usize);
    let [address, count] = part.map_or([0, 0], handle);
    let result = [address, count, part.is_some().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// An Option tag and the offset of the first match in `start..end`, counted
/// from `start`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_find_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, start, end, needle, needle_count] =
        unsafe { args.cast::<[u64; 6]>().read() };
    let part = unsafe { view([address, count]) }.get(start as usize..end as usize);
    let needle = unsafe { view([needle, needle_count]) };
    let found = part.and_then(|part| byte_search::find(part, needle));
    let result = found.map_or([0, 0], |at| [1, at as u64]);
    unsafe { out.cast::<[u64; 2]>().write(result) };
    0
}

/// The character at a character offset, and whether there is one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_rune_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, at] = unsafe { args.cast::<[u64; 3]>().read() };
    let text = unsafe { view([address, count]) };
    // Read no further than the character, so an early one is cheap in a long
    // text. Every byte but a continuation starts a character.
    let mut starts = (0..text.len()).filter(|&at| text[at] & 0xc0 != 0x80);
    // A negative offset is larger than any text.
    let found = starts.nth(at as usize).and_then(|start| {
        let end = starts.next().unwrap_or(text.len());
        str::from_utf8(&text[start..end]).ok()?.chars().next()
    });
    let word = found.map_or(0, |rune| u32::from(rune).into());
    unsafe { out.cast::<[u64; 2]>().write([word, found.is_some().into()]) };
    0
}

#[cfg(test)]
#[allow(dead_code)] // Each linked fixture observes a different subset.
pub mod accounting {
    use std::cell::Cell;

    thread_local! {
        static COPIED: Cell<usize> = const { Cell::new(0) };
    }

    /// Bytes copied into owners, counting every growth as a move.
    pub fn traffic() -> usize {
        COPIED.get()
    }

    pub(super) fn copied(bytes: usize) {
        COPIED.set(COPIED.get() + bytes);
    }
}
