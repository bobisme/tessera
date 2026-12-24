//! Waiting for descriptors on Linux. Built programs include this file.
use std::time::Duration;

/// Wait until one of `watched` is ready or `limit` has passed. A signal can
/// end the wait earlier. Negative descriptors are never ready.
pub(crate) fn poll(watched: &mut [libc::pollfd], limit: Option<Duration>) {
    for entry in &mut *watched {
        entry.revents = 0;
    }
    let limit = limit.map(|limit| libc::timespec {
        tv_sec: limit.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: limit.subsec_nanos().into(),
    });
    let limit = limit.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
    let count = watched.len() as libc::c_ulong;
    // SAFETY: the array has `count` entries, and `limit` is null or valid. Any
    // error is an interruption, or shows up in the call that follows.
    unsafe { libc::ppoll(watched.as_mut_ptr(), count, limit, std::ptr::null()) };
}
