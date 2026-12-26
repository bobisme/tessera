//! `std.fs.writeText`, `rename` and their `try` forms, of a program with
//! `--write=NAME`.
use super::{Access, Bindings, HostCall, Provider, Site, Success, modeled, named, read_text};
use crate::{
    effects,
    effects_wire::ADDED,
    modules::{EffectProvider as _, IoError},
};

/// Create the file or truncate it, and write the text. The provider looks at
/// the opened file before it truncates it.
unsafe fn write(
    host: &mut Bindings,
    program: &Provider<'_>,
    site: &Site<'_>,
    args: *const u64,
) -> Result<Success, IoError> {
    let name = unsafe { named(site.paths & 1 != 0, args) }.ok_or(IoError::InvalidText)?;
    let text = unsafe { read_text(args.add(2)) }.ok_or(IoError::InvalidText)?;
    host.directory(&program.packages, &name, Access::Write)?
        .write_native_text(&name, text)
        .map_err(modeled)?;
    Ok(Success::Word(0))
}

/// Rename an entry of the root itself. Both names need the grant.
unsafe fn rename(
    host: &mut Bindings,
    program: &Provider<'_>,
    site: &Site<'_>,
    args: *const u64,
) -> Result<Success, IoError> {
    let name = |at: usize| {
        let name = unsafe { named(site.paths >> at & 1 != 0, args.add(2 * at)) };
        name.ok_or(IoError::InvalidText)
    };
    let (from, to) = (name(0)?, name(1)?);
    host.directory(&program.packages, &from, Access::Write)?;
    host.directory(&program.packages, &to, Access::Write)?
        .rename_native(&from, &to)
        .map_err(modeled)?;
    Ok(Success::Word(0))
}

/// The context, a site, a name and a text in; two status words out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_fs_write_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { call(a, r, write) }
}

/// The context, a site and two names in; two status words out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_fs_rename_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { call(a, r, rename) }
}

unsafe fn call(a: *const u64, r: *mut u64, operation: HostCall) -> u32 {
    // The transport also returns an owner, for which the caller has no room.
    let mut results = [0; 4];
    unsafe {
        let status = effects::with_address::<4, 7>(
            ADDED,
            a,
            results.as_mut_ptr(),
            operation as usize as u64,
        );
        r.cast::<[u64; 2]>().write([results[0], results[1]]);
        status
    }
}
