//! The warnings of the compiler. As in the interpreter, they appear only if the
//! entry succeeds.
use std::io::{self, Write};

/// `known` has one warning on each line.
pub(super) fn publish(known: &str) {
    if !known.is_empty() {
        // Losing a warning must not lose the result.
        let _ = writeln!(io::stderr().lock(), "{known}");
    }
}
