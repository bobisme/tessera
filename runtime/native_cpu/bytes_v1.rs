//! Private word ABI for owned raw bytes. A handle is an address and a byte
//! count, both zero when empty, so generated cleanup may always release it.
use std::{alloc, ptr, slice};

/// Copy bytes into an independent owner. `None` when the allocator refuses.
fn own(bytes: &[u8]) -> Option<[u64; 2]> {
    if bytes.is_empty() {
        return Some([0, 0]);
    }
    let layout = alloc::Layout::array::<u8>(bytes.len()).ok()?;
    let copy = unsafe { alloc::alloc(layout) };
    if copy.is_null() {
        return None;
    }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len()) };
    Some([copy as u64, bytes.len() as u64])
}

/// Move a vector's bytes into an independent owner.
pub(super) fn take(bytes: Vec<u8>) -> [u64; 2] {
    let bytes = bytes.into_boxed_slice();
    if bytes.is_empty() {
        return [0, 0];
    }
    let len = bytes.len();
    [Box::into_raw(bytes).cast::<u8>() as u64, len as u64]
}

/// Borrow a verified handle for this synchronous call.
unsafe fn view<'a>([address, bytes]: [u64; 2]) -> &'a [u8] {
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
        let layout = alloc::Layout::array::<u8>(bytes as usize).expect("runtime-owned byte length");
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
