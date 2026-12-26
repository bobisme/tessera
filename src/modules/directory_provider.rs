//! Host filesystem access rooted in a directory handle supplied by the embedder.
use std::{ffi::OsStr, fs::File, io};

#[cfg(target_os = "linux")]
use super::{directory_atomic as atomic, directory_linux as system};

/// Stage at which a replacement failed before installing the new file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceStage {
    Prepare,
    CreateTemporary,
    Write,
    Flush,
    SyncFile,
    Close,
    Rename,
}

/// Detailed diagnostics for the trusted host. Tessera gets only a modeled
/// `IOError`; OS diagnostics and temporary paths are not language values.
#[derive(Debug)]
pub enum ReplaceError {
    BeforeRename {
        stage: ReplaceStage,
        source: io::Error,
        close_error: Option<io::Error>,
        cleanup_error: Option<io::Error>,
    },
    RenameOutcomeUnknown {
        source: io::Error,
        cleanup_error: Option<io::Error>,
    },
    CommitDurabilityUnknown(io::Error),
}

impl std::fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BeforeRename {
                stage,
                source,
                close_error,
                cleanup_error,
            } => {
                write!(f, "replacement failed at {stage:?}: {source}")?;
                if let Some(error) = close_error {
                    write!(f, "; temporary close failed: {error}")?;
                }
                if let Some(error) = cleanup_error {
                    write!(f, "; temporary cleanup failed: {error}")?;
                }
                Ok(())
            }
            Self::RenameOutcomeUnknown {
                source,
                cleanup_error,
            } => {
                write!(f, "replacement outcome unknown after rename: {source}")?;
                if let Some(error) = cleanup_error {
                    write!(f, "; temporary cleanup failed: {error}")?;
                }
                Ok(())
            }
            Self::CommitDurabilityUnknown(error) => {
                write!(f, "file replaced, commit durability unknown: {error}")
            }
        }
    }
}

impl std::error::Error for ReplaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BeforeRename { source, .. }
            | Self::RenameOutcomeUnknown { source, .. }
            | Self::CommitDurabilityUnknown(source) => Some(source),
        }
    }
}

/// An OS filesystem provider for one authorized directory. Use with
/// [`super::EffectBindings`] to enforce the run's exact-key grants.
///
/// The directory handle defines the scope even if its original name moves.
/// This provider requires Linux 5.6, and procfs at `/proc` before Linux 7.2. A
/// failed support check cannot produce a provider.
pub struct DirectoryProvider {
    #[cfg(target_os = "linux")]
    pub(super) root: File,
    #[cfg(target_os = "linux")]
    opener: system::Opener,
    #[cfg(target_os = "linux")]
    pub(super) atomic_enabled: bool,
    #[cfg(target_os = "linux")]
    staging_reserved: bool,
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl DirectoryProvider {
    /// Open the directory selected by a launcher without opening regular or
    /// special files at the root path.
    #[cfg(target_os = "linux")]
    pub fn open_root(path: &std::path::Path) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let root = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)?;
        Self::new(root)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open_root(_path: &std::path::Path) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "directory-scoped filesystem effects are not supported on this host",
        ))
    }

    /// Take ownership of an already-authorized directory handle. The caller
    /// is responsible for selecting the directory and trusting its filesystem.
    #[cfg(target_os = "linux")]
    pub fn new(root: File) -> io::Result<Self> {
        if !root.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "filesystem provider handle must refer to a directory",
            ));
        }
        Ok(Self {
            opener: system::Opener::new(&root)?,
            root,
            atomic_enabled: false,
            staging_reserved: false,
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn new(_root: File) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "directory-scoped filesystem effects are not supported on this host",
        ))
    }

    /// Refuse the names of staging entries from the start. Use this for a
    /// program that may replace files, so that what it can read does not
    /// depend on whether a replacement has happened yet.
    pub fn with_reserved_staging(mut self) -> Self {
        #[cfg(target_os = "linux")]
        {
            self.staging_reserved = true;
            self
        }
        #[cfg(not(target_os = "linux"))]
        match self.never {}
    }

    /// Opt in to durable replacement on a supported local Linux filesystem.
    /// The caller must trust the directory's other writers to leave reserved
    /// temporary entries alone and trust the filesystem and storage to honor
    /// sync. An unsupported filesystem or unsyncable handle fails setup.
    pub fn with_atomic_replacement(mut self) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            self.enable_atomic_replacement()?;
            Ok(self)
        }
        #[cfg(not(target_os = "linux"))]
        match self.never {}
    }

    #[cfg(target_os = "linux")]
    pub(super) fn enable_atomic_replacement(&mut self) -> io::Result<()> {
        if !self.atomic_enabled {
            atomic::enable(self)?;
        }
        Ok(())
    }

    /// Replace a direct child of the root. Check its name, then set up atomic
    /// replacement unless an earlier call did.
    pub(crate) fn replace_on_demand(
        &mut self,
        name: &OsStr,
        bytes: &[u8],
    ) -> Result<(), super::ProviderError> {
        #[cfg(target_os = "linux")]
        {
            use super::{EffectProvider, IoError};
            if name.as_encoded_bytes().contains(&b'/') {
                return Err(IoError::Denied.into());
            }
            self.path(name)?;
            self.enable_atomic_replacement()
                .map_err(|_| IoError::Unavailable)?;
            self.replace_native_file_atomic(name, bytes)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (name, bytes);
            match self.never {}
        }
    }

    /// Replace a direct child of the root, with detailed phase diagnostics.
    /// To enforce Tessera's grant intersection, use `EffectBindings` instead.
    pub fn replace_file(&self, path: impl AsRef<OsStr>, bytes: &[u8]) -> Result<(), ReplaceError> {
        #[cfg(target_os = "linux")]
        {
            atomic::replace(self, path.as_ref(), bytes)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (path, bytes);
            match self.never {}
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl super::EffectProvider for DirectoryProvider {
    fn supports(&self, _capability: super::Capability) -> bool {
        match self.never {}
    }
}

#[cfg(target_os = "linux")]
pub(super) mod rules {
    use super::{
        DirectoryProvider, ReplaceError, ReplaceStage, atomic,
        system::{self, OpenError},
    };
    use crate::modules::{
        Capability, DEFAULT_READ_LIMIT, EffectProvider, IoError, ProviderError, ReadOutput,
        ReadRequest, ScopedFile, bounded_read, write_all,
    };
    use std::{
        ffi::{CString, OsStr},
        fs::File,
        io::{self, Read},
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };

    fn modeled(error: io::Error) -> IoError {
        match error.kind() {
            io::ErrorKind::InvalidData => return IoError::InvalidText,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => return IoError::DiskFull,
            io::ErrorKind::WriteZero => return IoError::NoProgress,
            io::ErrorKind::Interrupted => return IoError::Interrupted,
            _ => {}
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
                | libc::EBUSY,
            ) => IoError::Denied,
            _ => IoError::Unavailable,
        }
    }

    pub(in crate::modules) fn modeled_replace(error: ReplaceError) -> ProviderError {
        match error {
            ReplaceError::BeforeRename { stage, source, .. } => {
                if stage == ReplaceStage::Prepare
                    && source.kind() == io::ErrorKind::PermissionDenied
                {
                    IoError::Denied.into()
                } else {
                    modeled(source).into()
                }
            }
            ReplaceError::CommitDurabilityUnknown(_)
            | ReplaceError::RenameOutcomeUnknown { .. } => IoError::CommitDurabilityUnknown.into(),
        }
    }

    impl DirectoryProvider {
        pub(in crate::modules) fn path(&self, name: &OsStr) -> Result<CString, IoError> {
            let name = name.as_bytes();
            // Reject alternate spellings so exact grants name exact paths.
            if name
                .split(|byte| *byte == b'/')
                .any(|part| matches!(part, b"" | b"." | b".."))
                || ((self.atomic_enabled || self.staging_reserved) && atomic::reserved(name))
            {
                return Err(IoError::Denied);
            }
            CString::new(name).map_err(|_| IoError::Denied)
        }

        /// See `Opener::open`.
        fn open<const WRITE: bool>(&self, name: &OsStr) -> Result<File, IoError> {
            let name = self.path(name)?;
            let opened = self.opener.open::<WRITE>(&self.root, &name);
            let (file, metadata) = opened.map_err(|error| match error {
                OpenError::NotRegular => IoError::Denied,
                OpenError::Os(error) => modeled(error),
            })?;
            // Do not read or truncate named hard-link aliases. The operator
            // controls who may create aliases to files while they are in use.
            if metadata.nlink() != 1 {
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
            ) || (capability == Capability::ReplaceFileAtomic && self.atomic_enabled)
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
            Ok(Box::new(self.open::<false>(name)?))
        }

        fn supports_bounded_read(&self) -> bool {
            true
        }

        fn read_bounded(
            &mut self,
            name: &OsStr,
            request: ReadRequest,
        ) -> Result<ReadOutput, ProviderError> {
            let mut file = self.open::<false>(name)?;
            bounded_read::read(&mut file, request, modeled)
        }

        fn write_text(&mut self, name: &str, text: &str) -> Result<(), ProviderError> {
            self.write_native_text(OsStr::new(name), text)
        }

        fn write_native_text(&mut self, name: &OsStr, text: &str) -> Result<(), ProviderError> {
            // The open does not truncate: validation must precede content
            // changes and truncation must target the same opened file.
            let mut file = self.open::<true>(name)?;
            file.set_len(0).map_err(modeled)?;
            write_all(&mut file, text.as_bytes()).map_err(|error| modeled(error.source))?;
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
            system::rename(&self.root, &self.path(source)?, &self.path(destination)?)
                .map_err(modeled)?;
            Ok(())
        }

        fn replace_file_atomic(&mut self, name: &str, bytes: &[u8]) -> Result<(), ProviderError> {
            self.replace_native_file_atomic(OsStr::new(name), bytes)
        }

        fn replace_native_file_atomic(
            &mut self,
            name: &OsStr,
            bytes: &[u8],
        ) -> Result<(), ProviderError> {
            self.replace_file(name, bytes).map_err(modeled_replace)
        }
    }

    impl ScopedFile for File {
        fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
            let mut bytes = Vec::new();
            self.take(limit).read_to_end(&mut bytes).map_err(modeled)?;
            Ok(bytes)
        }

        fn release(self: Box<Self>) -> Result<(), ProviderError> {
            system::close(*self).map_err(|error| modeled(error).into())
        }
    }
}
