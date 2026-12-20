use super::*;
use std::ffi::c_void;

mod arrays;

// Inspect only the v1 prefix. A larger request can append fields without
// making this reader depend on those fields or need to construct a slice.
unsafe fn negotiate(descriptor: *const c_void, accessible_size: usize, feature: u64) -> u32 {
    if accessible_size < size_of::<Descriptor>() {
        return BAD_SIZE;
    }
    if descriptor.is_null() {
        return BAD_POINTER;
    }
    // SAFETY: callers guarantee a readable, initialized prefix. This works
    // even for a descriptor stored at an unaligned address.
    let descriptor = unsafe { descriptor.cast::<Descriptor>().read_unaligned() };
    if !(size_of::<Descriptor>()..=accessible_size).contains(&(descriptor.descriptor_size as usize))
    {
        return BAD_SIZE;
    }
    if descriptor.major != ABI_MAJOR {
        return BAD_VERSION;
    }
    if descriptor.byte_order != LITTLE_ENDIAN
        || u32::from(descriptor.pointer_bits) != usize::BITS
        || u32::from(descriptor.size_bits) != usize::BITS
    {
        return BAD_TARGET;
    }
    if descriptor.required_features & !FEATURES != 0
        || descriptor.required_features & feature != feature
        || descriptor.reserved != [0; 5]
    {
        return BAD_FEATURES;
    }
    ABI_OK
}

/// If non-null and at least a v1 descriptor in size, `descriptor` must
/// point to a readable, initialized prefix that is stable during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_negotiate(
    descriptor: *const c_void,
    accessible_size: usize,
) -> u32 {
    // SAFETY: this function has the same descriptor contract as `negotiate`.
    unsafe { negotiate(descriptor, accessible_size, 0) }
}

/// Uses the same descriptor contract as `tessera_abi_negotiate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_validate_scalar(
    descriptor: *const c_void,
    accessible_size: usize,
    value: Scalar,
    expected_kind: u32,
    policy: u32,
) -> u32 {
    // SAFETY: the caller supplies a descriptor under the negotiation contract.
    let result = unsafe { negotiate(descriptor, accessible_size, FEATURE_SCALAR) };
    if result != ABI_OK {
        return result;
    }
    value.validate(expected_kind, policy)
}

/// Uses the same descriptor contract as `tessera_abi_negotiate`. After
/// negotiation, non-null `data` with `0 < len <= isize::MAX` must identify
/// `len` readable initialized bytes in one allocation, unchanged until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_validate_utf8(
    descriptor: *const c_void,
    accessible_size: usize,
    data: *const u8,
    len: usize,
) -> u32 {
    // SAFETY: the caller supplies a descriptor under the negotiation contract.
    let result = unsafe { negotiate(descriptor, accessible_size, FEATURE_UTF8) };
    if result != ABI_OK {
        return result;
    }
    if len == 0 {
        return ABI_OK;
    }
    if len > isize::MAX as usize {
        return BAD_SIZE;
    }
    if data.is_null() {
        return BAD_POINTER;
    }
    // SAFETY: size and null checks above, and the caller's readability contract.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    if std::str::from_utf8(bytes).is_err() {
        return BAD_UTF8;
    }
    ABI_OK
}

/// Uses the same descriptor contract as `tessera_abi_negotiate`. After
/// negotiation, a non-null `status` must point to a full, readable,
/// initialized v1 status that remains stable until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_validate_status(
    descriptor: *const c_void,
    accessible_size: usize,
    status: *const Status,
) -> u32 {
    // SAFETY: the caller supplies a descriptor under the negotiation contract.
    let result = unsafe { negotiate(descriptor, accessible_size, FEATURE_STATUS) };
    if result != ABI_OK {
        return result;
    }
    if status.is_null() {
        return BAD_POINTER;
    }
    // SAFETY: callers guarantee a readable status. Take an unaligned copy
    // so we need not construct a reference to storage supplied by C.
    unsafe { status.read_unaligned() }.validate()
}
