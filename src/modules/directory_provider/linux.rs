//! How Linux opens one granted name. The rules about names, grants and hard
//! links are in `directory_provider.rs`; another system needs the same
//! functions with the same promises.
use std::{
    ffi::{CStr, CString},
    fs::{File, Metadata},
    io,
    os::fd::{AsRawFd, FromRawFd, IntoRawFd},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

// Linux UAPI values not yet exposed by rustix/libc. The flag exists since
// Linux 7.2; earlier kernels refuse it with EINVAL.
const OPENAT2_REGULAR: u64 = 1 << 32;
/// The kernel's answer to that flag for anything but a regular file. The
/// number depends on the architecture: where it is not known here, the flag is
/// not used.
const ENOTREG: Option<i32> = if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
    Some(134)
} else {
    None
};
/// How often to look again for a name that others create and remove.
const TRIES: usize = 32;

pub(super) enum OpenError {
    NotRegular,
    Os(io::Error),
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        Self::Os(error)
    }
}

/// Opens regular files below a directory: no link is followed, no mount is
/// crossed, and nothing but a regular file is touched.
///
/// The way is chosen once. No open tries the other one.
pub(super) enum Opener {
    /// The kernel refuses other files itself, with this error.
    Flag { not_regular: i32 },
    /// Get a handle that cannot read or write, check what it refers to, and
    /// open that same file through `/proc`, which this handle refers to.
    Procfs(File),
}

impl Opener {
    /// Fails if this kernel cannot keep the promise.
    pub(super) fn new(root: &File) -> io::Result<Self> {
        if let Some(not_regular) = ENOTREG {
            match openat2(root, c".", OPENAT2_REGULAR, libc::O_RDONLY) {
                Err(error) if error.raw_os_error() == Some(not_regular) => {
                    return Ok(Self::Flag { not_regular });
                }
                Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {}
                Err(error) => return Err(no_openat2(&error)),
                Ok(_) => return Err(unsupported("openat2 ignored the flag for regular files")),
            }
        }
        // The reason for the refusal does not matter: this way needs nothing
        // from the flag, and must work on the root before it is chosen.
        let handle = path_handle(root, c".", 0).map_err(|error| no_openat2(&error))?;
        let procfs = File::options()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
            .open("/proc")
            .ok()
            .filter(|proc| filesystem(proc).is_ok_and(|kind| kind == libc::PROC_SUPER_MAGIC as u32))
            .filter(|proc| {
                let again = reopen(proc, &handle, libc::O_PATH | libc::O_DIRECTORY);
                again
                    .and_then(|again| Ok(same(&again.metadata()?, &root.metadata()?)))
                    .unwrap_or(false)
            });
        procfs
            .map(Self::Procfs)
            .ok_or_else(|| unsupported("file access needs procfs at /proc on Linux before 7.2"))
    }

    /// Open a file to read it, or open or create one to `WRITE`. That keeps the
    /// contents: the caller checks the file before it truncates.
    ///
    /// `WRITE` is a constant, so that a native program which only reads does not
    /// contain the rules for writing.
    pub(super) fn open<const WRITE: bool>(
        &self,
        root: &File,
        name: &CStr,
    ) -> Result<(File, Metadata), OpenError> {
        match self {
            &Self::Flag { not_regular } => {
                let flags = if WRITE {
                    libc::O_WRONLY | libc::O_CREAT
                } else {
                    libc::O_RDONLY
                };
                let file = openat2(root, name, OPENAT2_REGULAR, flags).map_err(|error| {
                    if error.raw_os_error() == Some(not_regular) {
                        OpenError::NotRegular
                    } else {
                        OpenError::Os(error)
                    }
                })?;
                let metadata = file.metadata()?;
                Ok((file, metadata))
            }
            Self::Procfs(proc) if WRITE => write_or_create(proc, root, name),
            Self::Procfs(proc) => {
                let handle = path_handle(root, name, 0)?;
                let found = handle.metadata()?;
                open_found::<false>(proc, &handle, &found)
            }
        }
    }
}

/// A handle cannot create, so this looks first and creates only a new file.
///
/// The file is found or created by its whole name in one call, after every
/// other lookup. What is left is the race inside one such call, which the
/// kernel's own flag has too: a directory that is moved away meanwhile.
fn write_or_create(proc: &File, root: &File, name: &CStr) -> Result<(File, Metadata), OpenError> {
    for _ in 0..TRIES {
        let held = directory_of(root, name);
        let handle = match path_handle(root, name, 0) {
            Ok(handle) => handle,
            Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
                match create_new(root, name) {
                    Err(error) if error.raw_os_error() == Some(libc::EEXIST) => continue,
                    created => {
                        let file = created?;
                        let metadata = file.metadata()?;
                        return Ok((file, metadata));
                    }
                }
            }
            Err(error) => return Err(error.into()),
        };
        let found = handle.metadata()?;
        // The rule needs the directory that holds this very file.
        let Some((directory, _)) = held.ok().filter(|(_, file)| same(file, &found)) else {
            continue;
        };
        // SAFETY: geteuid takes nothing and cannot fail.
        let user = unsafe { libc::geteuid() };
        if protected((directory.mode(), directory.uid()), found.uid(), user) {
            return Err(io::Error::from_raw_os_error(libc::EACCES).into());
        }
        return open_found::<true>(proc, &handle, &found);
    }
    Err(io::Error::other("the name kept changing").into())
}

/// The directory of a name, and the file that it holds under that name.
fn directory_of(root: &File, name: &CStr) -> io::Result<(Metadata, Metadata)> {
    let bytes = name.to_bytes();
    let (parent, name) = match bytes.iter().rposition(|&byte| byte == b'/') {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (&b"."[..], bytes),
    };
    let [parent, name] = [parent, name].map(|part| CString::new(part).expect("part of a C string"));
    let parent = path_handle(root, &parent, libc::O_DIRECTORY)?;
    let file = path_handle(&parent, &name, 0)?;
    Ok((parent.metadata()?, file.metadata()?))
}

/// Linux refuses `O_CREAT` on a file of another user in a shared sticky
/// directory such as `/tmp`, because its owner could have put it there for a
/// program that expects to create it. Opens without `O_CREAT` are not checked,
/// so do it here, as with `fs.protected_regular=2`.
fn protected((mode, owner): (u32, u32), file_owner: u32, user: u32) -> bool {
    // In a user namespace every unknown user has this number, so two of them
    // are not known to be the same.
    const UNKNOWN: u32 = 65534;
    let same_owner = file_owner == owner && owner != UNKNOWN;
    mode & 0o1000 != 0 && mode & 0o022 != 0 && file_owner != user && !same_owner
}

/// Open the file that a handle refers to, whatever its name refers to by now.
fn open_found<const WRITE: bool>(
    proc: &File,
    handle: &File,
    found: &Metadata,
) -> Result<(File, Metadata), OpenError> {
    // A handle keeps its file, and a file keeps its type.
    if !found.is_file() {
        return Err(OpenError::NotRegular);
    }
    let flags = if WRITE {
        libc::O_WRONLY
    } else {
        libc::O_RDONLY
    };
    let file = reopen(proc, handle, flags)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !same(&metadata, found) {
        return Err(io::Error::other("/proc led to another file").into());
    }
    Ok((file, metadata))
}

fn same(one: &Metadata, other: &Metadata) -> bool {
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

fn reopen(proc: &File, handle: &File, flags: i32) -> io::Result<File> {
    let name = CString::new(format!("self/fd/{}", handle.as_raw_fd())).expect("a number");
    // Without O_NOFOLLOW: the entry is a link that leads to the file itself.
    // SAFETY: the descriptor is borrowed and the name is NUL-terminated.
    let fd = unsafe { libc::openat(proc.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success Linux returns a new, owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Refers to a file without opening it: a device or FIFO does not notice.
fn path_handle(root: &File, name: &CStr, flags: i32) -> io::Result<File> {
    openat2(root, name, 0, libc::O_PATH | flags)
}

/// Create a file that did not exist, for writing. Such a file is always
/// regular, so both ways create it like this.
pub(super) fn create_new(root: &File, name: &CStr) -> io::Result<File> {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
    openat2(root, name, 0, flags)
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

fn no_openat2(error: &io::Error) -> io::Error {
    if error.raw_os_error() == Some(libc::ENOSYS) {
        unsupported("file access needs Linux 5.6 or newer (openat2)")
    } else {
        unsupported(format!("file access needs openat2, which failed: {error}"))
    }
}

/// The kind of file system, as in `statfs`.
pub(super) fn filesystem(file: &File) -> io::Result<u32> {
    // SAFETY: statfs is a C record of numeric fields. Zeroing also initializes
    // any bytes outside the fields returned by fstatfs in the standalone ABI.
    let mut stat = unsafe { std::mem::zeroed::<libc::statfs>() };
    // SAFETY: the writable statfs record and borrowed fd live across the call.
    if unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stat.f_type as u32)
}

fn openat2(root: &File, name: &CStr, extended: u64, flags: i32) -> io::Result<File> {
    // SAFETY: open_how is an all-integer Linux UAPI struct; zero initializes
    // all fields, including any fields beyond those used here.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = extended | (flags | libc::O_CLOEXEC) as u64;
    how.mode = if flags & libc::O_CREAT != 0 { 0o600 } else { 0 };
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_XDEV;
    // SAFETY: the handle is borrowed throughout the call, the C string is
    // NUL-terminated, and the open_how pointer is valid for the given size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            name.as_ptr(),
            &how as *const libc::open_how,
            std::mem::size_of_val(&how),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success Linux returns a new, owned C-int file descriptor.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

pub(super) fn rename(root: &File, from: &CStr, to: &CStr) -> io::Result<()> {
    let fd = root.as_raw_fd();
    // SAFETY: the descriptor is borrowed and both names are NUL-terminated.
    if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(super) fn close(file: File) -> io::Result<()> {
    let fd = file.into_raw_fd();
    // SAFETY: ownership was transferred from File. On Linux close consumes
    // the descriptor even when it reports an error; never retry it.
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_others_in_shared_sticky_directories_are_protected() {
        const ROOT: u32 = 0;
        const ME: u32 = 1000;
        const OTHER: u32 = 1234;
        for (mode, owner, file_owner, expected) in [
            (0o41777, ROOT, OTHER, true),
            (0o41777, ROOT, ME, false),
            (0o41777, ROOT, ROOT, false),
            (0o41777, OTHER, OTHER, false),
            // Writable for the group only.
            (0o41770, ROOT, OTHER, true),
            // Not shared, or not sticky.
            (0o41755, ROOT, OTHER, false),
            (0o40777, ROOT, OTHER, false),
            // Two unknown users of a user namespace.
            (0o41777, 65534, 65534, true),
        ] {
            let actual = protected((mode, owner), file_owner, ME);
            assert_eq!(actual, expected, "{mode:o} {owner} {file_owner}");
        }
    }

    #[test]
    fn a_reopen_that_leads_to_another_file_fails() {
        let directory = tempfile::tempdir().unwrap();
        let [one, other] = ["one", "other"].map(|name| {
            std::fs::write(directory.path().join(name), name).unwrap();
            File::open(directory.path().join(name)).unwrap()
        });
        let proc = File::open("/proc").unwrap();
        let open = |found: &File| open_found::<false>(&proc, &one, &found.metadata().unwrap());
        assert!(open(&one).is_ok());
        assert!(matches!(open(&other), Err(OpenError::Os(_))));
    }
}
