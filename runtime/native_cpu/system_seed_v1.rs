//! `std.random.systemSeed` of a program with `--random-system`, and why
//! `seedKey` has no key.
use super::{Bindings, Context, HostCall, Invocation, Provider, Site, Success, bytes_v1, wire};
use crate::{effects, effects_wire::ADDED, modules::IoError, random_v1::keys};

/// A key from the source that `tessera run` uses. Its error is an I/O failure
/// like any other, so programs keep and compare a `RandomError` in the same way.
unsafe fn seed(
    host: &mut Bindings,
    program: &Provider<'_>,
    _: &Site<'_>,
    _: *const u64,
) -> Result<Success, IoError> {
    host.granted(program.allowed, wire::RANDOM)?;
    let seed = getrandom::u64().map_err(|_| IoError::Unavailable)?;
    let owner = bytes_v1::take(keys::seeded(seed)).ok_or(IoError::Unavailable)?;
    Ok(Success::Value(owner))
}

/// The context and a site in; two status words and an owner of a key out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_system_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let operation: HostCall = seed;
    unsafe { effects::with_address::<0, 3>(ADDED, a, r, operation as usize as u64) }
}

/// The context, a site and the error of a `Result Key RandomError` in; status
/// zero and a number out: 0 for no error, 1 for `Denied` and 2 for `Unavailable`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_random_refused_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        let [context, _, word] = a.cast::<[u64; 3]>().read();
        let context = &*(context as *const Context);
        let state = &*context.state.cast::<Invocation>();
        let reason = match state.failure(word).map(|failure| failure.error) {
            None => 0,
            Some(IoError::Denied) => 1,
            Some(_) => 2,
        };
        r.cast::<[u64; 2]>().write([0, reason]);
    }
    0
}
