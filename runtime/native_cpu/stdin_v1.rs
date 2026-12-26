//! Standard input of a program with `--stdin`. A read blocks the process, so no
//! other task runs meanwhile and no deadline ends it, as in `tessera run`. A
//! signal ends it if it cancels the task or ends the intake that it is part of.
use super::{
    super::{Bindings, Context, HostCall, Provider, Success, bytes_v1, modeled, wire},
    Invocation, Runtime,
};
use crate::{
    effects_wire::ADDED,
    modules::{IoError, ReadOutput, ReadRequest, bounded_read},
    signals,
};
use std::io;

/// Read up to the end of the input. Nothing else in the program reads it, and
/// this keeps nothing back: what is left stays for the next read.
unsafe fn read(
    host: &Bindings,
    program: &Provider<'_>,
    args: *const u64,
    request: fn(usize) -> ReadRequest,
) -> Result<Success, IoError> {
    host.granted(program.allowed, wire::STDIN)?;
    let limit =
        usize::try_from(unsafe { args.read() } as i64).map_err(|_| IoError::InvalidLimit)?;
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::PermissionDenied => IoError::Denied,
        _ => IoError::Unavailable,
    };
    let output = bounded_read::read(&mut signals::Stdin, request(limit), failed);
    let bytes = match output.map_err(modeled)? {
        ReadOutput::Bytes(bytes) => bytes,
        ReadOutput::Text(text) => text.into_bytes(),
    };
    let owner = bytes_v1::take(bytes).ok_or(IoError::Unavailable)?;
    Ok(Success::Value(owner))
}

/// The context, a site and a limit in; two status words and an owner out.
unsafe fn wait(a: *const u64, r: *mut u64, operation: HostCall) -> u32 {
    unsafe {
        let [context, site, limit] = a.cast::<[u64; 3]>().read();
        let context = &*(context as *const Context);
        let state = context.state.cast::<Invocation>();
        let runtime = Runtime(state);
        let results = r.cast::<[u64; 4]>();
        results.write([2, 0, 0, 0]);
        let ended = runtime.interruptible_read(|| {
            let args = [site, operation as usize as u64, limit];
            (context.dispatch)(context.state, ADDED, args.as_ptr(), r);
            results.read()[0] == 0
        });
        if let Err(stop) = ended {
            let [status, _, address, count] = results.read();
            if status == 0 {
                // The task is cancelled, and nothing takes what it read.
                bytes_v1::nc_bytes_release_v1([address, count].as_ptr(), r, r);
            }
            results.write((*state).stop(site as usize, stop));
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_stdin_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        wait(a, r, |host, program, _, args| {
            read(host, program, args, ReadRequest::Text)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_stdin_bytes_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe {
        wait(a, r, |host, program, _, args| {
            read(host, program, args, ReadRequest::Bytes)
        })
    }
}
