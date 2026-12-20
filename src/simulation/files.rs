//! The `files/1` namespace and durable contents. Open writers refer to a
//! file, not to whatever later occupies the same name.

use std::{collections::BTreeMap, sync::Arc};

use crate::modules::IoError;

use super::TaskId;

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
