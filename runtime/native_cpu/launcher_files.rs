//! Host interface of the production filesystem provider.
//!
//! The confined open, path rules, OS error mapping, bounded reads and atomic
//! replacement are the same source files the interpreter compiles and stock Rust embeds. This
//! module supplies only the names those files import from `crate::modules`.
#![allow(dead_code)] // The provider's plain writes and renames are not dispatched here.

pub(crate) use crate::provider_wire::IoError;
use std::ffi::OsStr;

#[derive(Debug)]
pub(crate) enum ProviderError {
    Modeled(IoError),
}

impl From<IoError> for ProviderError {
    fn from(error: IoError) -> Self {
        Self::Modeled(error)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capability {
    ReadText,
    ReadFile,
    WriteText,
    Rename,
    ReplaceFileAtomic,
}

pub(crate) trait ScopedFile {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError>;

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        Ok(())
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError>;
}

pub(crate) trait EffectProvider {
    fn supports(&self, capability: Capability) -> bool;
    fn read_text(&mut self, key: &str) -> Result<String, ProviderError>;
    fn read_native_text(&mut self, key: &OsStr) -> Result<String, ProviderError>;
    fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError>;
    fn supports_bounded_read(&self) -> bool;
    fn read_bounded(
        &mut self,
        key: &OsStr,
        request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError>;
    fn write_text(&mut self, key: &str, text: &str) -> Result<(), ProviderError>;
    fn write_native_text(&mut self, key: &OsStr, text: &str) -> Result<(), ProviderError>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), ProviderError>;
    fn rename_native(&mut self, from: &OsStr, to: &OsStr) -> Result<(), ProviderError>;
    fn replace_file_atomic(&mut self, key: &str, bytes: &[u8]) -> Result<(), ProviderError>;
    fn replace_native_file_atomic(
        &mut self,
        key: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError>;
}

pub(crate) use bounded_read::{DEFAULT_READ_LIMIT, ReadOutput, ReadRequest};
pub(crate) use directory_provider::DirectoryProvider;
pub(crate) use file_write::write_all;

#[path = "../../src/modules/bounded_read.rs"]
pub(crate) mod bounded_read;
#[path = "../../src/modules/directory_provider/atomic.rs"]
mod directory_atomic;
#[path = "../../src/modules/directory_provider/linux.rs"]
mod directory_linux;
#[path = "../../src/modules/directory_provider.rs"]
mod directory_provider;
#[path = "../../src/modules/file_write.rs"]
mod file_write;
