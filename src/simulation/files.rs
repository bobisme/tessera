//! The `files/1` namespace and durable contents. Open writers refer to a
//! file, not to whatever later occupies the same name.

use std::{collections::BTreeMap, ffi::OsStr, sync::Arc};

use crate::modules::IoError;

use super::{
    TaskId,
    files_v2::{self, AtomicRename, Crash, FileError, FilesV2},
};

type FileId = usize;

/// Opaque authority to write one virtual file in the process that opened it.
#[derive(Clone, Debug)]
pub struct WriteHandle {
    pub(super) owner: Arc<()>,
    pub(super) task: TaskId,
    pub(super) ordinal: usize,
}

impl WriteHandle {
    pub(crate) fn replay_id(&self) -> usize {
        self.ordinal
    }
}

pub(super) enum FileSystem {
    Immediate(Files),
    Persistent {
        model: FilesV2,
        handles: BTreeMap<usize, (String, files_v2::WriteHandle)>,
    },
}

impl FileSystem {
    pub(super) fn replay_state(&self) -> String {
        match self {
            Self::Immediate(files) => files.replay_state(),
            Self::Persistent { model, handles } => crate::replay::state_key(&(
                "files/2",
                model.replay_state(),
                handles
                    .iter()
                    .map(|(ordinal, (path, handle))| (ordinal, path, handle.replay_id()))
                    .collect::<Vec<_>>(),
            )),
        }
    }

    pub(super) fn new(
        persistent: bool,
        atomic: AtomicRename,
        initial: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Self {
        if persistent {
            return Self::Persistent {
                model: FilesV2::new(atomic, initial),
                handles: BTreeMap::new(),
            };
        }
        let mut files = Files::default();
        for (name, bytes) in initial {
            files.replace(&name, bytes);
        }
        Self::Immediate(files)
    }

    pub(super) fn atomic(&self) -> bool {
        matches!(self, Self::Persistent { model, .. }
            if model.atomic_rename() != AtomicRename::Unsupported)
    }

    pub(super) fn check_name(&self, name: &OsStr) -> Result<(), IoError> {
        if self.atomic() && files_v2::reserved(name) {
            return Err(IoError::Denied);
        }
        Ok(())
    }

    pub(super) fn bytes(&self, name: &OsStr) -> Option<&[u8]> {
        match self {
            Self::Immediate(files) => files.bytes(name.to_str()?),
            Self::Persistent { model, .. } => model.bytes(name),
        }
    }

    pub(super) fn durable_bytes(&self, name: &OsStr) -> Option<&[u8]> {
        match self {
            Self::Immediate(files) => files.bytes(name.to_str()?),
            Self::Persistent { model, .. } => model.durable_bytes(name),
        }
    }

    pub(super) fn write_text(&mut self, name: &str, bytes: &[u8]) -> Result<(), IoError> {
        match self {
            Self::Immediate(files) => files.replace(name, bytes.to_owned()),
            Self::Persistent { model, .. } => {
                let handle = model.open_truncate(name);
                model.write(&handle, bytes, bytes.len()).map_err(io_error)?;
                model.close(&handle).map_err(io_error)?;
            }
        }
        Ok(())
    }

    pub(super) fn rename(&mut self, source: &str, destination: &str) -> Result<(), IoError> {
        match self {
            Self::Immediate(files) => files.rename(source, destination),
            Self::Persistent { model, .. } => model.rename(source, destination).map_err(io_error),
        }
    }

    pub(super) fn open_truncate(&mut self, path: &str, ordinal: usize) {
        match self {
            Self::Immediate(files) => files.open_truncate(path, ordinal),
            Self::Persistent { model, handles } => {
                handles.insert(ordinal, (path.into(), model.open_truncate(path)));
            }
        }
    }

    pub(super) fn writer_path(&self, ordinal: usize) -> Option<&str> {
        match self {
            Self::Immediate(files) => Some(&files.writer(ordinal)?.path),
            Self::Persistent { handles, .. } => Some(&handles.get(&ordinal)?.0),
        }
    }

    pub(super) fn write(&mut self, ordinal: usize, bytes: &[u8]) -> Result<(), IoError> {
        match self {
            Self::Immediate(files) => files.write(ordinal, bytes),
            Self::Persistent { model, handles } => model
                .write(&handles[&ordinal].1, bytes, bytes.len())
                .map(|_| ())
                .map_err(io_error),
        }
    }

    pub(super) fn on_writer<T>(
        &mut self,
        ordinal: usize,
        apply: impl FnOnce(&mut FilesV2, &files_v2::WriteHandle) -> Result<T, FileError>,
    ) -> Result<T, IoError> {
        let Self::Persistent { model, handles } = self else {
            unreachable!("files/2 operation requires its model");
        };
        apply(model, &handles[&ordinal].1).map_err(io_error)
    }

    pub(super) fn close(&mut self, ordinal: usize) {
        match self {
            Self::Immediate(files) => files.close(ordinal),
            Self::Persistent { model, handles } => {
                let (_, handle) = handles.remove(&ordinal).expect("open writer");
                model.close(&handle).expect("open writer");
            }
        }
    }

    pub(super) fn crash(&mut self, crash: Crash) {
        match self {
            Self::Immediate(files) => files.close_all(),
            Self::Persistent { model, handles } => {
                model.crash(crash);
                handles.clear();
            }
        }
    }

    pub(super) fn persistent(&mut self) -> &mut FilesV2 {
        match self {
            Self::Persistent { model, .. } => model,
            Self::Immediate(_) => unreachable!("files/2 operation requires its model"),
        }
    }
}

pub(super) fn io_error(error: FileError) -> IoError {
    match error {
        FileError::Closed => IoError::Closed,
        FileError::NotFound => IoError::NotFound,
        FileError::InvalidName => IoError::Denied,
        FileError::DiskFull => IoError::DiskFull,
        FileError::ZeroProgress => IoError::NoProgress,
        FileError::AlreadyExists | FileError::AtomicRenameUnsupported => IoError::Unavailable,
    }
}

#[derive(Default)]
struct File {
    bytes: Vec<u8>,
    linked: bool,
    writers: usize,
}

pub(super) struct Writer {
    pub(super) path: String,
    file: FileId,
    offset: usize,
}

#[derive(Default)]
pub(super) struct Files {
    names: BTreeMap<String, FileId>,
    contents: BTreeMap<FileId, File>,
    writers: BTreeMap<usize, Writer>,
    next_file: FileId,
}

impl Files {
    pub(super) fn replay_state(&self) -> String {
        crate::replay::state_key(&(
            &self.names,
            self.contents
                .iter()
                .map(|(id, file)| (id, &file.bytes, file.linked, file.writers))
                .collect::<Vec<_>>(),
            self.writers
                .iter()
                .map(|(id, writer)| (id, &writer.path, writer.file, writer.offset))
                .collect::<Vec<_>>(),
            self.next_file,
        ))
    }

    pub(super) fn bytes(&self, path: &str) -> Option<&[u8]> {
        let id = self.names.get(path)?;
        Some(&self.contents[id].bytes)
    }

    fn get_or_create(&mut self, path: &str) -> FileId {
        *self.names.entry(path.into()).or_insert_with(|| {
            let id = self.next_file;
            self.next_file += 1;
            self.contents.insert(
                id,
                File {
                    linked: true,
                    ..File::default()
                },
            );
            id
        })
    }

    pub(super) fn replace(&mut self, path: &str, bytes: Vec<u8>) {
        let id = self.get_or_create(path);
        self.contents.get_mut(&id).expect("linked file").bytes = bytes;
    }

    pub(super) fn rename(&mut self, source: &str, destination: &str) -> Result<(), IoError> {
        if source == destination {
            return self
                .names
                .contains_key(source)
                .then_some(())
                .ok_or(IoError::NotFound);
        }
        let id = self.names.remove(source).ok_or(IoError::NotFound)?;
        if let Some(displaced) = self.names.insert(destination.into(), id) {
            let file = self.contents.get_mut(&displaced).expect("linked file");
            file.linked = false;
            self.collect_unlinked(displaced);
        }
        Ok(())
    }

    pub(super) fn open_truncate(&mut self, path: &str, ordinal: usize) {
        let id = self.get_or_create(path);
        let file = self.contents.get_mut(&id).expect("linked file");
        file.bytes.clear();
        file.writers += 1;
        self.writers.insert(
            ordinal,
            Writer {
                path: path.into(),
                file: id,
                offset: 0,
            },
        );
    }

    pub(super) fn writer(&self, ordinal: usize) -> Option<&Writer> {
        self.writers.get(&ordinal)
    }

    pub(super) fn write(&mut self, ordinal: usize, bytes: &[u8]) -> Result<(), IoError> {
        let writer = self.writers.get_mut(&ordinal).expect("open writer");
        if bytes.is_empty() {
            return Ok(());
        }
        let file = self.contents.get_mut(&writer.file).expect("open file");
        let end = writer
            .offset
            .checked_add(bytes.len())
            .ok_or(IoError::DiskFull)?;
        if end > file.bytes.len() {
            file.bytes.resize(end, 0);
        }
        file.bytes[writer.offset..end].copy_from_slice(bytes);
        writer.offset = end;
        Ok(())
    }

    pub(super) fn close(&mut self, ordinal: usize) {
        let writer = self.writers.remove(&ordinal).expect("open writer");
        self.contents
            .get_mut(&writer.file)
            .expect("open file")
            .writers -= 1;
        self.collect_unlinked(writer.file);
    }

    pub(super) fn close_all(&mut self) {
        for (_, writer) in std::mem::take(&mut self.writers) {
            self.contents
                .get_mut(&writer.file)
                .expect("open file")
                .writers -= 1;
            self.collect_unlinked(writer.file);
        }
    }

    fn collect_unlinked(&mut self, id: FileId) {
        let file = &self.contents[&id];
        if !file.linked && file.writers == 0 {
            self.contents.remove(&id);
        }
    }
}
