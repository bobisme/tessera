//! Shared private call frame for the emitter-side shims and provider binding.
use core::ffi::c_void;

pub(crate) const TEXT: u64 = 0;
pub(crate) const TWO_TEXTS: u64 = 1;
pub(crate) const CONTROL: u64 = 2;
pub(crate) const TEXT_WORD: u64 = 3;
/// Text and bytes in.
pub(crate) const TEXT_BYTES: u64 = 4;
/// A path and a count in; two status words and an owner of bytes out.
pub(crate) const BYTES: u64 = 5;
/// Two status words and an owner of rows out.
pub(crate) const ARGUMENTS: u64 = 6;
/// The text form of a native string in; two status words and its text out.
pub(crate) const DECODE: u64 = 7;

/// An I/O failure in; two status words and an owner of its text out.
pub(crate) const ERROR_TEXT: u64 = 8;

/// A word and an owner of rows in: the captured values of a task, or a message.
/// Two status words and an owner of what was not taken out.
pub(crate) const GIVE: u64 = 9;
/// A word and a row schema in; two status words and an owner of one row out.
pub(crate) const TAKE: u64 = 10;
/// The rights of the next task in; two status words out.
pub(crate) const RIGHTS: u64 = 11;
/// A stream, which is a path, a chunk size and the site that made it, and a
/// bound in; two status words and an owner of rows out.
pub(crate) const CHUNKS: u64 = 12;
/// A text and a word in; two status words and an owner of a text out.
pub(crate) const OWN_TEXT: u64 = 13;
/// A stream, three limits and the address of the counter in; two status words
/// and an owner of rows out.
/// The second word of a success says what the rows are: the counts, or
/// nothing because of one of the limits.
pub(crate) const COUNTS: u64 = 14;
/// A row that holds a value, and its layout in; two status words and an owner
/// of its text out.
pub(crate) const SHOW: u64 = 15;
/// A socket and a limit in; two status words and an owner of bytes out.
pub(crate) const NET_READ: u64 = 16;
/// A socket and bytes in.
pub(crate) const NET_WRITE: u64 = 17;
/// The address of the operation, a connection, a limit and a row schema in; two
/// status words and an owner of one row out.
pub(crate) const HTTP_RECEIVE: u64 = 18;
/// The address of the operation, a pending reply, a status and bytes in.
pub(crate) const HTTP_RESPOND: u64 = 19;
/// The captured values of a release and a row schema in; two status words and a
/// view of one row out. The view lasts as long as the captured values.
pub(crate) const OUTCOME: u64 = 20;
/// The address of the operation, a host name and a port in; two status words
/// and an owner of rows out.
pub(crate) const NET_RESOLVE: u64 = 21;
/// The address of the operation, a URL, a limit and a row schema in; two status
/// words and an owner of one row out.
pub(crate) const HTTP_GET: u64 = 22;
/// The address of a `HostCall` and its arguments in; two status words and an
/// owner out. The helpers of an operation of the host use this.
pub(crate) const ADDED: u64 = 23;
/// The second word of [`COUNTS`].
pub(crate) const COUNTED: u64 = 0;
pub(crate) const TOO_MANY_KEYS: u64 = 1;
pub(crate) const WORD_TOO_LONG: u64 = 2;

/// Whether a transport returns a value, an owner or a view, after its two
/// status words. A host writes the two words of the value whatever the status
/// is: generated code relies on them, and no verifier can see the host.
pub(crate) fn returns_value(transport: u64) -> bool {
    match transport {
        TEXT | TWO_TEXTS | CONTROL | TEXT_WORD | TEXT_BYTES | RIGHTS | NET_WRITE | HTTP_RESPOND => {
            false
        }
        BYTES | ARGUMENTS | DECODE | ERROR_TEXT | GIVE | TAKE | CHUNKS | OWN_TEXT | COUNTS
        | SHOW | NET_READ | HTTP_RECEIVE | OUTCOME | NET_RESOLVE | HTTP_GET | ADDED => true,
        _ => unreachable!("undeclared effect transport {transport}"),
    }
}

/// The phase of [`CONTROL`] that no operation owns: a source step.
pub(crate) const STEP: u64 = 2;

#[repr(C)]
pub(crate) struct Context {
    pub(crate) state: *mut c_void,
    pub(crate) dispatch: unsafe extern "C" fn(*mut c_void, u64, *const u64, *mut u64),
}
