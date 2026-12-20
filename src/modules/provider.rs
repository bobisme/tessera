//! Explicit host dispatch for the ordered scalar interpreter.
use crate::ExecutionFailure;

/// Host operations available to an ordered scalar plan. The caller supplies
/// all three implementations; Tessera does not fall back to ambient I/O.
pub trait EffectProvider {
    fn read_text(&mut self, path: &str) -> Result<String, ExecutionFailure>;
    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ExecutionFailure>;
    fn print(&mut self, text: &str) -> Result<(), ExecutionFailure>;
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostOp {
    ReadText,
    WriteText,
    Print,
}

impl HostOp {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadText => "readText",
            Self::WriteText => "writeText",
            Self::Print => "print",
        }
    }

    pub(crate) fn effect(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::WriteText => "fs.write",
            Self::Print => "io.stdout",
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::ReadText | Self::Print => 1,
            Self::WriteText => 2,
        }
    }
}
