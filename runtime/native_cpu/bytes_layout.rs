//! The allocation of an owner of a text or raw bytes, shared by the runtime and the
//! in-process host. The handle holds only an address and a length, so the
//! length alone decides how much is allocated.
use std::alloc::Layout;

/// Room for `len` bytes, with less than a quarter unused beyond 32 bytes. An
/// owner that grows moves only when this changes, so appending one byte at a
/// time copies a bounded number of bytes for each.
pub(crate) fn layout(len: usize) -> Option<Layout> {
    let step = (1usize << len.max(1).ilog2()) / 4;
    Layout::array::<u8>(len.checked_next_multiple_of(step.max(32))?).ok()
}
