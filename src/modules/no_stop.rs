//! Signals keep their default actions. This replaces `stop.rs` on platforms
//! that it does not support, and in native programs without a bracket.
use std::{io, time::Duration};

pub(crate) fn install() -> io::Result<()> {
    Ok(())
}

pub(crate) struct Held(());

pub(crate) fn hold() -> Held {
    Held(())
}

pub(crate) fn finish() -> ! {
    unreachable!("nothing asked the program to stop")
}

pub(crate) fn interrupt_waits(_allow: bool) -> bool {
    false
}

pub(crate) fn interrupted() -> bool {
    false
}

pub(crate) fn interrupted_error() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

pub(crate) fn sleep(limit: Duration) {
    std::thread::sleep(limit);
}

pub(crate) fn wait_to_read(_fd: i32, _limit: Duration) {}

pub(crate) struct Stdin;

impl io::Read for Stdin {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        io::stdin().read(output)
    }
}
