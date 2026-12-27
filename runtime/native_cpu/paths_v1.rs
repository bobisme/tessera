//! `std.path.join` and `std.path.display`. A path is a text, and only this
//! launcher knows the form of one that is not UTF-8 (`text_form`).
use super::{Bindings, HostCall, Provider, Site, Success, bytes_v1, named, text_form};
use crate::{effects, effects_wire::ADDED, modules::IoError};
use std::path::Path;

/// The rules of `run`: a child from the root is an error, and nothing is resolved.
unsafe fn join(
    _: &mut Bindings,
    _: &Provider<'_>,
    _: &Site<'_>,
    args: *const u64,
) -> Result<Success, IoError> {
    let name = |at| unsafe { named(true, args.add(at)) }.ok_or(IoError::InvalidText);
    let (base, child) = (name(0)?, name(2)?);
    let child = Path::new(&child);
    if child.has_root() {
        return Err(IoError::RootedChild);
    }
    let joined = Path::new(&base).join(child).into_os_string();
    let text = text_form(&joined).into_owned().into_bytes();
    Ok(Success::Value(bytes_v1::take_text(text)))
}

/// What is not UTF-8 is replaced.
unsafe fn display(
    _: &mut Bindings,
    _: &Provider<'_>,
    _: &Site<'_>,
    args: *const u64,
) -> Result<Success, IoError> {
    let name = unsafe { named(true, args) }.ok_or(IoError::InvalidText)?;
    let text = name.to_string_lossy().into_owned().into_bytes();
    Ok(Success::Value(bytes_v1::take_text(text)))
}

/// The context, a site and two paths in; two status words and an owner of a path
/// out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_path_join_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let operation: HostCall = join;
    unsafe { effects::with_address::<4, 7>(ADDED, a, r, operation as usize as u64) }
}

/// The context, a site and a path in; two status words and an owner of a text
/// out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_path_display_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let operation: HostCall = display;
    unsafe { effects::with_address::<2, 5>(ADDED, a, r, operation as usize as u64) }
}
