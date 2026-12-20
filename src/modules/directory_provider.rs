//! Host filesystem access rooted in a directory handle supplied by the embedder.
use std::{fs::File, io};

/// An OS filesystem provider for one authorized directory. Use with
/// [`super::EffectBindings`] to enforce the run's exact-key grants.
///
/// The directory handle defines the scope even if its original name moves.
/// This provider requires Linux kernel support for constrained, regular-only
/// opens. A failed support check cannot produce a provider.
pub struct DirectoryProvider {
    #[cfg(target_os = "linux")]
    root: File,
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl DirectoryProvider {
    /// Take ownership of an already-authorized directory handle. The caller
    /// is responsible for selecting the directory and trusting its filesystem.
    #[cfg(target_os = "linux")]
    pub fn new(root: File) -> io::Result<Self> {
        linux::check_support(&root)?;
        Ok(Self { root })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_root: File) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "directory-scoped filesystem effects are not supported on this host",
        ))
    }
}

#[cfg(not(target_os = "linux"))]
impl super::EffectProvider for DirectoryProvider {
    fn supports(&self, _capability: super::Capability) -> bool {
        match self.never {}
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::DirectoryProvider;
    use crate::modules::{
        Capability, DEFAULT_READ_LIMIT, EffectProvider, IoError, ProviderError, ReadOutput,
        ReadRequest, ScopedFile, bounded_read,
    };
    use rustix::fs::{ResolveFlags, fstat, renameat};
    use std::{
        ffi::{CStr, CString, OsStr},
        fs::File,
        io::{self, Read, Write},
        os::fd::{AsRawFd, FromRawFd, IntoRawFd},
        os::unix::ffi::OsStrExt,
    };

    // Linux UAPI values not yet exposed by rustix/libc. `openat2` rejects
    // unknown flags; `check_support` also verifies the regular-only behavior.
    const OPENAT2_REGULAR: u64 = 1 << 32;
    const ENOTREG: i32 = 134;

    pub(super) fn check_support(root: &File) -> io::Result<()> {
        if !root.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "filesystem provider handle must refer to a directory",
            ));
        }
        match open_regular(root, c".", libc::O_RDONLY) {
            Err(error) if error.raw_os_error() == Some(ENOTREG) => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem provider requires Linux openat2 with regular-only opens",
            )),
        }
    }

    fn open_regular(root: &File, name: &CStr, flags: i32) -> io::Result<File> {
        // SAFETY: open_how is an all-integer Linux UAPI struct; zero initializes
        // all fields, including any fields beyond those used here.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = OPENAT2_REGULAR | (flags | libc::O_CLOEXEC) as u64;
        how.mode = if flags & libc::O_CREAT != 0 { 0o600 } else { 0 };
        how.resolve =
            (ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV).bits();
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

    fn path(path: &OsStr) -> Result<CString, IoError> {
        let path = path.as_bytes();
        // Reject alternate spellings so exact grants name exact paths.
        if path
            .split(|byte| *byte == b'/')
            .any(|part| matches!(part, b"" | b"." | b".."))
        {
            return Err(IoError::Denied);
        }
        CString::new(path).map_err(|_| IoError::Denied)
    }

    fn modeled(error: io::Error) -> IoError {
        if error.kind() == io::ErrorKind::InvalidData {
            return IoError::InvalidText;
        }
        match error.raw_os_error() {
            Some(libc::ENOENT) => IoError::NotFound,
            Some(
                libc::EACCES
                | libc::EPERM
                | libc::EXDEV
                | libc::ELOOP
                | libc::EAGAIN
                | libc::EISDIR
                | libc::ENOTDIR
                | libc::EBUSY
                | ENOTREG,
            ) => IoError::Denied,
            _ => IoError::Unavailable,
        }
    }

    impl DirectoryProvider {
        fn open(&self, name: &OsStr, flags: i32) -> Result<File, IoError> {
            let name = path(name)?;
            let file = open_regular(&self.root, &name, flags).map_err(modeled)?;
            // Do not read or truncate named hard-link aliases. The operator
            // controls who may create aliases to files while they are in use.
            if fstat(&file)
                .map_err(|error| modeled(error.into()))?
                .st_nlink
                != 1
            {
                return Err(IoError::Denied);
            }
            Ok(file)
        }
    }

    impl EffectProvider for DirectoryProvider {
        fn supports(&self, capability: Capability) -> bool {
            matches!(
                capability,
                Capability::ReadText
                    | Capability::ReadFile
                    | Capability::WriteText
                    | Capability::Rename
            )
        }

        fn read_text(&mut self, name: &str) -> Result<String, ProviderError> {
            self.read_native_text(OsStr::new(name))
        }

        fn read_native_text(&mut self, name: &OsStr) -> Result<String, ProviderError> {
            let ReadOutput::Text(text) =
                self.read_bounded(name, ReadRequest::Text(DEFAULT_READ_LIMIT))?
            else {
                unreachable!("text read")
            };
            Ok(text)
        }

        fn open_read(&mut self, name: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
            Ok(Box::new(self.open(name, libc::O_RDONLY)?))
        }

        fn supports_bounded_read(&self) -> bool {
            true
        }

        fn read_bounded(
            &mut self,
            name: &OsStr,
            request: ReadRequest,
        ) -> Result<ReadOutput, ProviderError> {
            let mut file = self.open(name, libc::O_RDONLY)?;
            bounded_read::read(&mut file, request, modeled)
        }

        fn write_text(&mut self, name: &str, text: &str) -> Result<(), ProviderError> {
            self.write_native_text(OsStr::new(name), text)
        }

        fn write_native_text(&mut self, name: &OsStr, text: &str) -> Result<(), ProviderError> {
            // Do not pass O_TRUNC: validation must precede content changes
            // and truncation must target the same opened file.
            let mut file = self.open(name, libc::O_WRONLY | libc::O_CREAT)?;
            file.set_len(0)
                .and_then(|()| file.write_all(text.as_bytes()))
                .map_err(modeled)?;
            Ok(())
        }

        fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
            self.rename_native(OsStr::new(source), OsStr::new(destination))
        }

        fn rename_native(
            &mut self,
            source: &OsStr,
            destination: &OsStr,
        ) -> Result<(), ProviderError> {
            if source.as_bytes().contains(&b'/') || destination.as_bytes().contains(&b'/') {
                // Linux renameat cannot require a separately opened parent
                // directory to still be beneath the authorized root.
                return Err(IoError::Denied.into());
            }
            renameat(&self.root, path(source)?, &self.root, path(destination)?)
                .map_err(|error| modeled(error.into()))?;
            Ok(())
        }
    }

    impl ScopedFile for File {
        fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
            let mut bytes = Vec::new();
            self.take(limit).read_to_end(&mut bytes).map_err(modeled)?;
            Ok(bytes)
        }

        fn release(self: Box<Self>) -> Result<(), ProviderError> {
            // SAFETY: ownership of this descriptor is transferred here.
            // Linux releases the descriptor even on close errors; do not retry.
            if unsafe { libc::close(self.into_raw_fd()) } == 0 {
                Ok(())
            } else {
                Err(modeled(io::Error::last_os_error()).into())
            }
        }
    }
}
