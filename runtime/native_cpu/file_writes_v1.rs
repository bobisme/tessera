//! `std.fs.writeText` and `tryWriteText` of a program with `--write=NAME`.
use super::{Access, Bindings, HostCall, Provider, Site, Success, file_name, modeled, read_text};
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
    let name = unsafe { file_name(site, args) }.map_err(|_| IoError::InvalidText)?;
    let text = unsafe { read_text(args.add(2)) }.ok_or(IoError::InvalidText)?;
    host.directory(&program.packages, &name, Access::Write)?
        .write_native_text(&name, text)
        .map_err(modeled)?;
    Ok(Success::Word(0))
}

/// The context, a site, a name and a text in; two status words out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_fs_write_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let operation: HostCall = write;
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
