//! Digests of bytes, from the source that the interpreter uses.
use super::bytes_v1::{own_text, view};

#[path = "../../src/composite/scalars/sha256.rs"]
mod sha256;

/// The owner of 64 hexadecimal digits, and whether the allocator refused.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_bytes_sha256_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let bytes = unsafe { view(args.cast::<[u64; 2]>().read()) };
    let owned = own_text(sha256::sha256_hex(bytes).into());
    let [address, count] = owned.unwrap_or_default();
    let result = [address, count, owned.is_none().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}
