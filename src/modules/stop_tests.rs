//! A signal can arrive after the program looked for one and before it waits.
//! The wait must then end as well, and does because each stage of a stop makes
//! a pipe readable. This raises real signals, and so has only one test.
use super::network::{SocketWait, wait_for};
use super::stop::{self, hold, install, interrupted, serve};
use super::stop_request::Interrupt;
use std::{
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

#[test]
fn a_signal_just_before_a_wait_ends_it() {
    let (silent, _other) = UnixStream::pair().unwrap();
    let _loop = serve();
    let _bracket = hold();
    install().unwrap();
    let start = Instant::now();
    for by in [Interrupt::Requested, Interrupt::Cancelled] {
        stop::interrupt_waits(by);
        assert!(!interrupted());
        // SAFETY: `install` has set a handler for this signal.
        unsafe { libc::raise(libc::SIGTERM) };
        let limit = Duration::from_secs(20);
        let wait = SocketWait {
            descriptor: silent.as_raw_fd(),
            sends: false,
            deadline: Instant::now() + limit,
        };
        assert_eq!(wait_for([&wait], limit), [false]);
        assert!(interrupted());
        // A signal within 100 ms would be a repeat.
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "a wait did not end"
    );
}
