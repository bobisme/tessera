//! `files/2`: deterministic persistence in one virtual directory. No host I/O
//! or implicit writeback occurs. A filesystem can opt in to atomic rename and
//! choose whether that rename can already be durable before directory sync.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    sync::Arc,
};

pub use crate::modules::ReplaceStage;

const TEMP_PREFIX: &str = ".7317-";
type FileId = u64;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AtomicRename {
    #[default]
    Unsupported,
    /// The directory sync is the first point at which the rename persists.
    PersistsOnDirectorySync,
    /// Model the case where the rename has already persisted by the time it
    /// returns. File bytes still obey the separate file-sync rule.
    PersistsOnRename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    Closed,
    AlreadyExists,
    NotFound,
    InvalidName,
    DiskFull,
    ZeroProgress,
    AtomicRenameUnsupported,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Crash {
    Restart,
    PowerLoss,
}

/// One write attempt; after the script is exhausted, remaining writes are
/// unrestricted. A zero limit is a successful write of zero bytes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteStep {
    Limit(usize),
    Interrupted,
    DiskFull,
}

/// Replacement checkpoints. `Write` counts individual attempts from one,
/// including an attempt that reports an error or makes no progress.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrashPoint {
    BeforeCreateTemporary,
    AfterCreateTemporary,
    AfterWrite(usize),
    AfterFlush,
    AfterSyncFile,
    AfterClose,
    AfterRename,
    AfterSyncDirectory,
    AfterCleanup,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CrashInjection {
    pub point: CrashPoint,
    pub crash: Crash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceError {
    BeforeRename {
        stage: ReplaceStage,
        source: FileError,
    },
    Crashed(CrashInjection),
    CommitDurabilityUnknown,
}

/// A writer belongs to the process and filesystem that opened it. It follows
/// the opened file across rename or replacement of its original name.
#[derive(Clone, Debug)]
pub struct WriteHandle {
    process: Arc<()>,
    id: u64,
}

impl WriteHandle {
    pub(super) fn replay_id(&self) -> u64 {
        self.id
    }
}

#[derive(Default)]
struct File {
    visible: Vec<u8>,
    durable: Vec<u8>,
}

struct Writer {
    file: FileId,
    offset: usize,
    buffered: Vec<u8>,
}

pub struct FilesV2 {
    atomic_rename: AtomicRename,
    visible_names: BTreeMap<OsString, FileId>,
    durable_names: BTreeMap<OsString, FileId>,
    files: BTreeMap<FileId, File>,
    writers: BTreeMap<u64, Writer>,
    process: Arc<()>,
    next_file: FileId,
    next_writer: u64,
    next_temporary: u64,
}

impl FilesV2 {
    pub(super) fn replay_state(&self) -> String {
        let names = |names: &BTreeMap<OsString, FileId>| {
            names
                .iter()
                .map(|(path, &id)| (path.as_encoded_bytes().to_vec(), id))
                .collect::<Vec<_>>()
        };
        crate::replay::state_key(&(
            self.atomic_rename,
            names(&self.visible_names),
            names(&self.durable_names),
            self.files
                .iter()
                .map(|(id, file)| (id, &file.visible, &file.durable))
                .collect::<Vec<_>>(),
            self.writers
                .iter()
                .map(|(id, writer)| (id, writer.file, writer.offset, &writer.buffered))
                .collect::<Vec<_>>(),
            self.next_file,
            self.next_writer,
            self.next_temporary,
        ))
    }

    /// Initial files and their names are already durable.
    pub fn new(
        atomic_rename: AtomicRename,
        initial: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Self {
        let mut fs = Self {
            atomic_rename,
            visible_names: BTreeMap::new(),
            durable_names: BTreeMap::new(),
            files: BTreeMap::new(),
            writers: BTreeMap::new(),
            process: Arc::new(()),
            next_file: 0,
            next_writer: 0,
            next_temporary: 0,
        };
        for (name, bytes) in initial {
            let id = fs.new_file(File {
                visible: bytes.clone(),
                durable: bytes,
            });
            fs.visible_names.insert(name.into(), id);
        }
        fs.sync_directory();
        fs
    }

    pub fn atomic_rename(&self) -> AtomicRename {
        self.atomic_rename
    }

    pub fn bytes(&self, name: impl AsRef<OsStr>) -> Option<&[u8]> {
        Some(&self.files[self.visible_names.get(name.as_ref())?].visible)
    }

    pub fn durable_bytes(&self, name: impl AsRef<OsStr>) -> Option<&[u8]> {
        Some(&self.files[self.durable_names.get(name.as_ref())?].durable)
    }

    /// Create or truncate the visible file. An existing file retains its
    /// identity and its previous durable content until file sync.
    pub fn open_truncate(&mut self, name: impl AsRef<OsStr>) -> WriteHandle {
        let name = name.as_ref();
        let file = match self.visible_names.get(name) {
            Some(&id) => {
                self.files.get_mut(&id).expect("named file").visible.clear();
                id
            }
            None => self.create(name),
        };
        self.open(file)
    }

    /// An unbuffered write commits the accepted prefix to visible data.
    /// A failed attempt accepts nothing. Previously buffered data, if any,
    /// is published with the accepted prefix on success.
    pub fn write(
        &mut self,
        handle: &WriteHandle,
        bytes: &[u8],
        limit: usize,
    ) -> Result<usize, FileError> {
        let count = self.buffer_write(handle, bytes, limit)?;
        if count != 0 {
            self.flush(handle)?;
        }
        Ok(count)
    }

    /// Accept at most `limit` bytes into this process's writer buffer.
    pub fn buffer_write(
        &mut self,
        handle: &WriteHandle,
        bytes: &[u8],
        limit: usize,
    ) -> Result<usize, FileError> {
        let id = self.writer_id(handle)?;
        let writer = self.writers.get_mut(&id).expect("validated writer");
        let count = bytes.len().min(limit);
        writer
            .offset
            .checked_add(writer.buffered.len())
            .and_then(|end| end.checked_add(count))
            .ok_or(FileError::DiskFull)?;
        writer.buffered.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    /// Publish buffered data without persisting it.
    pub fn flush(&mut self, handle: &WriteHandle) -> Result<(), FileError> {
        let id = self.writer_id(handle)?;
        let writer = self.writers.get_mut(&id).expect("validated writer");
        if writer.buffered.is_empty() {
            return Ok(());
        }
        let end = writer.offset + writer.buffered.len();
        let file = self.files.get_mut(&writer.file).expect("open file");
        if end > file.visible.len() {
            file.visible.resize(end, 0);
        }
        file.visible[writer.offset..end].copy_from_slice(&writer.buffered);
        writer.offset = end;
        writer.buffered.clear();
        Ok(())
    }

    /// Persist only visible bytes. Process-local buffers must be flushed
    /// separately, and a newly created file still needs directory sync.
    pub fn sync_file(&mut self, handle: &WriteHandle) -> Result<(), FileError> {
        let id = self.writer_id(handle)?;
        let file = self
            .files
            .get_mut(&self.writers[&id].file)
            .expect("open file");
        file.durable.clone_from(&file.visible);
        Ok(())
    }

    /// Release the handle without flushing or syncing.
    pub fn close(&mut self, handle: &WriteHandle) -> Result<(), FileError> {
        let id = self.writer_id(handle)?;
        self.writers.remove(&id);
        self.collect_files();
        Ok(())
    }

    /// Atomically move a name within the virtual directory. The model must
    /// advertise atomic rename; existing handles retain access to the
    /// overwritten file.
    pub fn rename(
        &mut self,
        source: impl AsRef<OsStr>,
        destination: impl AsRef<OsStr>,
    ) -> Result<(), FileError> {
        if self.atomic_rename == AtomicRename::Unsupported {
            return Err(FileError::AtomicRenameUnsupported);
        }
        let (source, destination) = (source.as_ref(), destination.as_ref());
        if source == destination {
            return self
                .visible_names
                .contains_key(source)
                .then_some(())
                .ok_or(FileError::NotFound);
        }
        let id = self
            .visible_names
            .remove(source)
            .ok_or(FileError::NotFound)?;
        self.visible_names.insert(destination.into(), id);
        if self.atomic_rename == AtomicRename::PersistsOnRename {
            self.durable_names.remove(source);
            self.durable_names.insert(destination.into(), id);
        }
        self.collect_files();
        Ok(())
    }

    /// Persist directory mappings, independently of file contents.
    pub fn sync_directory(&mut self) {
        self.durable_names.clone_from(&self.visible_names);
        self.collect_files();
    }

    /// Restart loses all writer buffers and handles. Power loss additionally
    /// discards all visible namespace and byte changes that did not persist.
    pub fn crash(&mut self, crash: Crash) {
        self.writers.clear();
        self.process = Arc::new(());
        if crash == Crash::PowerLoss {
            self.visible_names.clone_from(&self.durable_names);
            for file in self.files.values_mut() {
                file.visible.clone_from(&file.durable);
            }
        }
        self.collect_files();
    }

    /// Run the same-directory replacement protocol using unbuffered short
    /// writes, then flush, file sync, close, rename and directory sync. A
    /// crash stops the sequence at its checkpoint without running cleanup or
    /// returning success. The caller can acknowledge only after `Ok(())`.
    pub fn replace_atomic(
        &mut self,
        destination: impl AsRef<OsStr>,
        bytes: &[u8],
        writes: &[WriteStep],
        injection: Option<CrashInjection>,
    ) -> Result<(), ReplaceError> {
        let result = self.run_replacement(destination.as_ref(), bytes, writes, injection, false);
        if let Err(ReplaceError::Crashed(injection)) = result {
            self.crash(injection.crash);
        }
        result
    }

    pub(super) fn run_replacement(
        &mut self,
        destination: &OsStr,
        bytes: &[u8],
        writes: &[WriteStep],
        injection: Option<CrashInjection>,
        fail_directory_sync: bool,
    ) -> Result<(), ReplaceError> {
        let before = |stage, source| ReplaceError::BeforeRename { stage, source };
        if self.atomic_rename == AtomicRename::Unsupported {
            return Err(before(
                ReplaceStage::Prepare,
                FileError::AtomicRenameUnsupported,
            ));
        }
        if !replacement_name(destination) {
            return Err(before(ReplaceStage::Prepare, FileError::InvalidName));
        }
        let checkpoint = |point| {
            if let Some(injection) = injection.filter(|injection| injection.point == point) {
                return Err(ReplaceError::Crashed(injection));
            }
            Ok(())
        };
        checkpoint(CrashPoint::BeforeCreateTemporary)?;
        let temporary = OsString::from(format!("{TEMP_PREFIX}{:032x}", self.next_temporary));
        self.next_temporary += 1;
        if self.visible_names.contains_key(&temporary) {
            checkpoint(CrashPoint::AfterCreateTemporary)?;
            return Err(before(
                ReplaceStage::CreateTemporary,
                FileError::AlreadyExists,
            ));
        }
        let file = self.create(&temporary);
        let handle = self.open(file);
        checkpoint(CrashPoint::AfterCreateTemporary)?;

        let mut remaining = bytes;
        let mut attempt = 0;
        while !remaining.is_empty() {
            let written = match writes.get(attempt) {
                Some(WriteStep::Interrupted) => None,
                Some(WriteStep::DiskFull) => Some(Err(FileError::DiskFull)),
                Some(WriteStep::Limit(limit)) => Some(self.write(&handle, remaining, *limit)),
                None => Some(self.write(&handle, remaining, remaining.len())),
            };
            attempt += 1;
            checkpoint(CrashPoint::AfterWrite(attempt))?;
            let Some(written) = written else {
                continue;
            };
            let error = match written {
                Ok(0) => FileError::ZeroProgress,
                Ok(count) => {
                    remaining = &remaining[count..];
                    continue;
                }
                Err(error) => error,
            };
            self.close(&handle).expect("staging writer");
            checkpoint(CrashPoint::AfterClose)?;
            self.unlink(&temporary);
            checkpoint(CrashPoint::AfterCleanup)?;
            return Err(before(ReplaceStage::Write, error));
        }
        self.flush(&handle).expect("staging writer");
        checkpoint(CrashPoint::AfterFlush)?;
        self.sync_file(&handle).expect("staging writer");
        checkpoint(CrashPoint::AfterSyncFile)?;
        self.close(&handle).expect("staging writer");
        checkpoint(CrashPoint::AfterClose)?;
        if let Err(error) = self.rename(&temporary, destination) {
            self.unlink(&temporary);
            checkpoint(CrashPoint::AfterCleanup)?;
            return Err(before(ReplaceStage::Rename, error));
        }
        checkpoint(CrashPoint::AfterRename)?;
        if fail_directory_sync {
            checkpoint(CrashPoint::AfterSyncDirectory)?;
            return Err(ReplaceError::CommitDurabilityUnknown);
        }
        self.sync_directory();
        checkpoint(CrashPoint::AfterSyncDirectory)
    }

    fn unlink(&mut self, temporary: &OsStr) {
        self.visible_names.remove(temporary);
        self.collect_files();
    }

    fn new_file(&mut self, file: File) -> FileId {
        let id = self.next_file;
        self.next_file += 1;
        self.files.insert(id, file);
        id
    }

    fn create(&mut self, name: &OsStr) -> FileId {
        let id = self.new_file(File::default());
        self.visible_names.insert(name.into(), id);
        id
    }

    fn open(&mut self, file: FileId) -> WriteHandle {
        let id = self.next_writer;
        self.next_writer += 1;
        self.writers.insert(
            id,
            Writer {
                file,
                offset: 0,
                buffered: Vec::new(),
            },
        );
        WriteHandle {
            process: Arc::clone(&self.process),
            id,
        }
    }

    fn writer_id(&self, handle: &WriteHandle) -> Result<u64, FileError> {
        if Arc::ptr_eq(&self.process, &handle.process) && self.writers.contains_key(&handle.id) {
            Ok(handle.id)
        } else {
            Err(FileError::Closed)
        }
    }

    fn collect_files(&mut self) {
        let live: BTreeSet<_> = self
            .visible_names
            .values()
            .chain(self.durable_names.values())
            .copied()
            .chain(self.writers.values().map(|writer| writer.file))
            .collect();
        self.files.retain(|id, _| live.contains(id));
    }
}

pub(super) fn reserved(name: &OsStr) -> bool {
    name.as_encoded_bytes()
        .split(|&byte| byte == b'/')
        .any(|part| part.starts_with(TEMP_PREFIX.as_bytes()))
}

pub(super) fn replacement_name(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    !matches!(bytes, b"" | b"." | b"..")
        && !bytes.contains(&b'/')
        && !bytes.contains(&0)
        && !reserved(name)
}
