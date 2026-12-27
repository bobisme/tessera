//! What the browser build of the website (`www/scripts/build-wasm.mjs`) lacks or has
//! elsewhere. It is the only build for WASI. In every other one, these are the plain
//! calls of the standard library and of serde.
#[cfg(not(target_os = "wasi"))]
mod host {
    use serde::{Serialize, Serializer};
    use std::{collections::BTreeSet, ffi::OsString, process::ExitStatus};

    pub(crate) use std::os::unix::ffi::OsStrExt;

    pub(crate) fn json<S: Serializer>(text: &OsString, out: S) -> Result<S::Ok, S::Error> {
        text.serialize(out)
    }

    pub(crate) fn json_set<S: Serializer>(
        texts: &BTreeSet<OsString>,
        out: S,
    ) -> Result<S::Ok, S::Error> {
        texts.serialize(out)
    }

    /// The signal that ended a process.
    pub(crate) fn signal(status: ExitStatus) -> Option<i32> {
        std::os::unix::process::ExitStatusExt::signal(&status)
    }

    /// Let everybody run the new file, as far as the umask allows.
    pub(crate) fn executable(file: &mut tempfile::Builder<'_, '_>) {
        use std::os::unix::fs::PermissionsExt;
        file.permissions(std::fs::Permissions::from_mode(0o777));
    }
}

/// serde writes no `OsString` here, no process ends, and files have no modes.
#[cfg(target_os = "wasi")]
mod host {
    use serde::Serializer;
    use std::{collections::BTreeSet, ffi::OsString, process::ExitStatus};

    pub(crate) use std::os::wasi::ffi::OsStrExt;

    pub(crate) fn json<S: Serializer>(text: &OsString, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(&text.to_string_lossy())
    }

    pub(crate) fn json_set<S: Serializer>(
        texts: &BTreeSet<OsString>,
        out: S,
    ) -> Result<S::Ok, S::Error> {
        out.collect_seq(texts.iter().map(|text| text.to_string_lossy()))
    }

    pub(crate) fn signal(_status: ExitStatus) -> Option<i32> {
        None
    }

    pub(crate) fn executable(_file: &mut tempfile::Builder<'_, '_>) {}
}

pub(crate) use host::*;
