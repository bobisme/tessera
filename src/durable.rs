//! Checked continuation schemas for the ordered scalar frontend.
use crate::{
    SourceSpan,
    modules::{Capability, ProviderSignature},
};
use serde::Serialize;
use std::{collections::BTreeMap, fmt};

mod codec;
pub use codec::{Codec, Continuation, Effect, FORMAT, Schema, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    InvalidIdentity,
    MissingSuspension,
    UnnamedSuspension,
    AmbiguousSuspension,
    NestedSuspension,
    DynamicExtents,
    LiveSocket,
    LiveBorrow,
    VolatileIdentity,
    SecretWithoutPolicy,
    MissingCodec,
    UnnamedSlot,
    UnclassifiedEffect,
    SchemaTooLarge,
}

#[derive(Debug, Serialize)]
pub struct Ineligible {
    pub reason: Refusal,
    pub message: String,
    pub acquisition: Option<SourceSpan>,
    pub suspension: Option<SourceSpan>,
    pub next_use: Option<SourceSpan>,
}

impl fmt::Display for Ineligible {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "durable execution: {}", self.message)?;
        for (label, span) in [
            ("acquisition", &self.acquisition),
            ("suspension", &self.suspension),
            ("next use", &self.next_use),
        ] {
            if let Some(span) = span {
                write!(f, "  {label}: ")?;
                if let Some(file) = &span.file {
                    write!(f, "{}:", file.display())?;
                }
                writeln!(f, "{}:{}..{}", span.line, span.start + 1, span.end + 1)?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for Ineligible {}

impl Effect {
    pub fn signature(self) -> ProviderSignature {
        match self {
            Self::RelativeTimer => ProviderSignature::V1(Capability::Timer),
        }
    }
}

/// Links a schema to this compilation for recovery code generation. These
/// indices are ephemeral and intentionally absent from the manifest and wire.
#[derive(Debug)]
pub struct Lowering {
    pub statement: usize,
    pub request_slot: usize,
    pub completion_slot: usize,
    pub live_slots: BTreeMap<String, usize>,
}

/// A checked schema paired with the current compilation's lowering.
#[derive(Debug)]
pub struct Plan {
    schema: Schema,
    lowering: BTreeMap<String, Lowering>,
}

impl Plan {
    pub(crate) fn new(
        workflow: &str,
        version: u32,
        checked: BTreeMap<String, (Continuation, Lowering)>,
    ) -> Result<Self, &'static str> {
        let (continuations, lowering) = checked
            .into_iter()
            .map(|(name, (continuation, link))| ((name.clone(), continuation), (name, link)))
            .unzip();
        Ok(Self {
            schema: Schema::new(workflow, version, continuations)?,
            lowering,
        })
    }

    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Compiler-local slot linkage. Regenerate this for each compilation;
    /// use the logical suspension label, never a saved statement index.
    pub fn lowering(&self, suspension: &str) -> Option<&Lowering> {
        self.lowering.get(suspension)
    }
}
