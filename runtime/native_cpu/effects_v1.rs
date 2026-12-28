//! Private synchronous transport to an invocation's production provider.
#[path = "effects_wire.rs"]
pub(crate) mod wire;
use wire::{
    ARGUMENTS, BYTES, CHUNKS, CONTROL, COUNTS, Context, DECODE, ERROR_TEXT, GIVE, NET_READ,
    NET_WRITE, OUTCOME, OWN_TEXT, RIGHTS, SHOW, TAKE, TEXT, TEXT_BYTES, TEXT_WORD, TWO_TEXTS,
};

// The generated call's first word is a live invocation context. All word
// arrays are sized by the verified external signature. No callback outlives
// its synchronous caller.
unsafe fn forward(kind: u64, args: *const u64, results: *mut u64) -> u32 {
    unsafe {
        let context = &*(args.read() as *const Context);
        (context.dispatch)(context.state, kind, args.add(1), results);
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(TEXT, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_two_texts_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(TWO_TEXTS, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_control_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(CONTROL, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_text_word_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(TEXT_WORD, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_text_bytes_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(TEXT_BYTES, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_bytes_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(BYTES, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_args_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(ARGUMENTS, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_chunks_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(CHUNKS, a, r) }
}

/// `launcher_words.rs` exports the helper, which adds the address of the
/// counter: a program that counts no words then links no counter.
pub(super) unsafe fn counts(a: *const u64, r: *mut u64, start: u64) -> u32 {
    // The context, the site, the four words of the stream and three limits.
    let mut args = [start; 10];
    unsafe { args[..9].copy_from_slice(&a.cast::<[u64; 9]>().read()) };
    unsafe { forward(COUNTS, args.as_ptr(), r) }
}

/// `launcher_network.rs` exports the helpers of HTTP and host names, which pass
/// the address of their operation before their `N` arguments: a program with
/// sockets and neither of them then links none of it. `M` is `N` and the context, the site and the
/// address.
#[allow(dead_code)] // The private fixtures have no sockets.
pub(super) unsafe fn with_address<const N: usize, const M: usize>(
    kind: u64,
    a: *const u64,
    r: *mut u64,
    address: u64,
) -> u32 {
    const { assert!(M == N + 3) };
    let mut args = [0; M];
    unsafe {
        args[..2].copy_from_slice(&a.cast::<[u64; 2]>().read());
        args[2] = address;
        args[3..].copy_from_slice(&a.add(2).cast::<[u64; N]>().read());
        forward(kind, args.as_ptr(), r)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_net_read_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(NET_READ, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_net_write_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(NET_WRITE, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_own_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(OWN_TEXT, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_decode_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(DECODE, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_error_text_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(ERROR_TEXT, a, r) }
}

/// The address and length of the text of an error, as plain numbers for the
/// words of a failure (`Detail::Text`). Nothing releases it, as for
/// `nc_utf8_keep_v1`. One call, so that each place that needs it is small.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_keep_error_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    let mut text = [0; 4];
    unsafe { forward(ERROR_TEXT, a, text.as_mut_ptr()) };
    let [status, _, mut address, mut bytes] = text;
    if status != 0 {
        let unknown = "invalid native I/O error";
        (address, bytes) = (unknown.as_ptr() as u64, unknown.len() as u64);
    }
    unsafe { r.cast::<[u64; 2]>().write([address, bytes]) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_effect_show_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(SHOW, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_give_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(GIVE, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_take_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(TAKE, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_outcome_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(OUTCOME, a, r) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_task_rights_v1(a: *const u64, r: *mut u64, _: *mut u64) -> u32 {
    unsafe { forward(RIGHTS, a, r) }
}
