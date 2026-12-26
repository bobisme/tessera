//! `std.env.get` of a program with `--env=NAME`.
use super::{Bindings, HostCall, Provider, Site, Success, bytes_v1, names, read_text, text_form};
use crate::{effects, effects_wire::ADDED, modules::IoError};

/// The value of a granted name in its text form, which keeps bytes that are not
/// UTF-8. No launch can grant an empty name or one with `=`, so those are denied
/// like any other.
unsafe fn get(
    host: &mut Bindings,
    program: &Provider<'_>,
    _: &Site<'_>,
    args: *const u64,
) -> Result<Success, IoError> {
    let name = unsafe { read_text(args) }.ok_or(IoError::InvalidText)?;
    let mut packages = program.env.split_terminator('\0');
    let granted = names(&host.env, name) && packages.all(|package| names(package, name));
    if !granted {
        return Err(IoError::Denied);
    }
    let Some(value) = std::env::var_os(name) else {
        return Ok(Success::Both((0, [0; 2])));
    };
    let text = text_form(&value).into_owned().into_bytes();
    Ok(Success::Both((1, bytes_v1::take_text(text))))
}

/// The context, a site and a name in; two status words and an owner of a text
/// out. The second word of a success says whether there is a value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_env_get_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let operation: HostCall = get;
    unsafe { effects::with_address::<2, 5>(ADDED, a, r, operation as usize as u64) }
}
