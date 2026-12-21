//! The production line-write contract shared by both ordered launchers.
use std::io::{self, Write};

#[derive(Clone, Copy)]
pub(crate) enum WriteError {
    Denied = 1,
    BrokenPipe = 2,
    Unavailable = 3,
}

pub(crate) fn write_line(writer: &mut impl Write, text: &str) -> Result<(), WriteError> {
    writeln!(writer, "{text}")
        .and_then(|()| writer.flush())
        .map_err(|error| match error.kind() {
            io::ErrorKind::BrokenPipe => WriteError::BrokenPipe,
            _ => WriteError::Unavailable,
        })
}
