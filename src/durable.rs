//! Checked continuation schemas for the ordered scalar frontend.
//!
//! This module describes what can be persisted. The execution driver owns
//! journal commits, program identity, timer scheduling and restoration.
use crate::{
    SourceSpan,
    modules::{Capability, ProviderSignature},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, io};

pub const FORMAT: &str = "tessera.continuation/1";
const MAX_BYTES: usize = 8 * 1024 * 1024;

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

/// A checked schema paired with the current compilation's lowering.
#[derive(Debug)]
pub struct Plan {
    schema: Schema,
    lowering: BTreeMap<String, Lowering>,
}

/// Codec data a native driver can load from its compiled artifact without
/// needing source or the compiler's slot layout.
#[derive(Debug, Serialize)]
pub struct Schema {
    #[serde(flatten)]
    manifest: Manifest,
    #[serde(skip)]
    identity: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: String,
    workflow: String,
    version: u32,
    continuations: BTreeMap<String, Continuation>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Continuation {
    effect: Effect,
    fields: BTreeMap<String, Codec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// `std.time.sleep`: issue a durable timer intent carrying a relative
    /// duration in nanoseconds; inject Unit when the intent completes.
    RelativeTimer,
}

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

/// The typed wire shape generated from a checked live scalar slot.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Codec {
    Unit,
    Bool,
    Int { bounds: Option<(i64, i64)> },
    Real,
    Rune,
    String,
    Bytes,
    Duration,
    Timestamp,
    Seq { item: Box<Codec> },
    Option { some: Box<Codec> },
    Result { ok: Box<Codec>, err: Box<Codec> },
    Tuple { fields: Vec<Codec> },
    Record { fields: Vec<(String, Codec)> },
    Never,
}

#[derive(Debug, PartialEq)]
pub struct State {
    pub suspension: String,
    pub slots: BTreeMap<String, Value>,
}

impl Continuation {
    pub(crate) fn relative_timer(fields: BTreeMap<String, Codec>) -> Self {
        Self {
            effect: Effect::RelativeTimer,
            fields,
        }
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn fields(&self) -> &BTreeMap<String, Codec> {
        &self.fields
    }
}

impl Plan {
    pub(crate) fn new(
        workflow: &str,
        version: u32,
        checked: BTreeMap<String, (Continuation, Lowering)>,
    ) -> Result<Self, &'static str> {
        let mut continuations = BTreeMap::new();
        let mut lowering = BTreeMap::new();
        for (name, (continuation, link)) in checked {
            lowering.insert(name.clone(), link);
            continuations.insert(name, continuation);
        }
        let manifest = Manifest {
            format: FORMAT.into(),
            workflow: workflow.into(),
            version,
            continuations,
        };
        let mut bytes = LimitedBytes(Vec::new());
        serde_json::to_writer(&mut bytes, &manifest)
            .map_err(|_| "continuation manifest exceeds the wire size limit")?;
        let schema = Schema {
            manifest,
            identity: identity(&bytes.0),
        };
        Ok(Self { schema, lowering })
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

impl Schema {
    /// Load the compact JSON emitted by `serde_json::to_vec(schema)` during
    /// code generation. Pin the identity from that trusted build separately.
    pub fn from_compiled_manifest(bytes: &[u8], expected_identity: &str) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES || identity(bytes) != expected_identity {
            return Err("incompatible compiled continuation manifest".into());
        }
        let manifest: Manifest =
            serde_json::from_slice(bytes).map_err(|_| "invalid compiled continuation manifest")?;
        if manifest.format != FORMAT || manifest.version == 0 || manifest.continuations.is_empty() {
            return Err("unsupported compiled continuation manifest".into());
        }
        Ok(Self {
            manifest,
            identity: expected_identity.into(),
        })
    }

    pub fn continuations(&self) -> &BTreeMap<String, Continuation> {
        &self.manifest.continuations
    }

    /// Suitable for the journal's state codec identity. The executable's
    /// independent program identity still needs to be pinned.
    pub fn schema_identity(&self) -> &str {
        &self.identity
    }

    /// Encode only the named live fields of this checked suspension.
    pub fn encode(&self, state: &State) -> Result<Vec<u8>, String> {
        let continuation = self.continuation(&state.suspension)?;
        if state.slots.len() != continuation.fields.len() {
            return Err("expected exactly the live continuation fields".into());
        }
        let entries = continuation
            .fields
            .iter()
            .map(|(name, codec)| {
                let value = state
                    .slots
                    .get(name)
                    .ok_or_else(|| format!("missing live field '{name}'"))?;
                let value = codec
                    .convert(value, false)
                    .map_err(|error| format!("live field '{name}': {error}"))?;
                Ok((name, value))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut bytes = LimitedBytes(Vec::new());
        serde_json::to_writer(
            &mut bytes,
            &(FORMAT, self.schema_identity(), &state.suspension, entries),
        )
        .map_err(|_| "continuation exceeds wire size limit")?;
        Ok(bytes.0)
    }

    /// Fail closed on a different format, version, schema, site or slot shape.
    pub fn decode(&self, bytes: &[u8]) -> Result<State, String> {
        if bytes.len() > MAX_BYTES {
            return Err("continuation exceeds wire size limit".into());
        }
        let Wire(format, identity, suspension, entries) =
            serde_json::from_slice(bytes).map_err(|_| "invalid continuation envelope")?;
        if format != FORMAT || identity != self.schema_identity() {
            return Err("incompatible continuation format or schema".into());
        }
        let continuation = self.continuation(&suspension)?;
        let slots = ordered_fields(
            &continuation.fields,
            entries.iter().map(|(name, value)| (name.as_str(), value)),
        )?
        .into_iter()
        .collect();
        Ok(State { suspension, slots })
    }

    fn continuation(&self, suspension: &str) -> Result<&Continuation, String> {
        self.continuations()
            .get(suspension)
            .ok_or_else(|| "unknown logical suspension".into())
    }
}

fn identity(bytes: &[u8]) -> String {
    format!("{FORMAT}:{}", blake3::hash(bytes).to_hex())
}

#[derive(Deserialize)]
struct Wire(String, String, String, Vec<(String, Value)>);

fn ordered_fields<'a, 'b>(
    fields: impl IntoIterator<Item = (&'a String, &'a Codec), IntoIter: ExactSizeIterator>,
    entries: impl ExactSizeIterator<Item = (&'b str, &'b Value)>,
) -> Result<Vec<(String, Value)>, String> {
    let fields = fields.into_iter();
    if fields.len() != entries.len() {
        return Err("wrong number of wire fields".into());
    }
    fields
        .zip(entries)
        .map(|((name, codec), (actual, value))| {
            if name != actual {
                return Err(format!("expected ordered wire field '{name}'"));
            }
            let value = codec
                .convert(value, true)
                .map_err(|error| format!("field '{name}': {error}"))?;
            Ok((name.clone(), value))
        })
        .collect()
}

impl Codec {
    fn convert(&self, value: &Value, decoding: bool) -> Result<Value, String> {
        let array = || value.as_array().ok_or("expected an array");
        let convert = |codec: &Codec, value| codec.convert(value, decoding);
        Ok(match self {
            Self::Unit if value.is_null() => Value::Null,
            Self::Bool if value.is_boolean() => value.clone(),
            Self::String if value.is_string() => value.clone(),
            Self::Rune if value.as_str().is_some_and(|s| s.chars().count() == 1) => value.clone(),
            Self::Int { bounds }
                if value.as_i64().is_some_and(|n| {
                    bounds.is_none_or(|(low, high)| (low..=high).contains(&n))
                }) =>
            {
                value.clone()
            }
            Self::Duration | Self::Timestamp if value.as_i64().is_some() => value.clone(),
            Self::Real if decoding => {
                let bits = value.as_u64().ok_or("expected Real wire bits")?;
                serde_json::Number::from_f64(f64::from_bits(bits))
                    .ok_or("expected finite Real")?
                    .into()
            }
            Self::Real => value
                .as_f64()
                .ok_or("expected finite Real")?
                .to_bits()
                .into(),
            Self::Bytes
                if array()?
                    .iter()
                    .all(|b| b.as_u64().is_some_and(|n| n <= 255)) =>
            {
                value.clone()
            }
            Self::Tuple { fields } if array()?.len() == fields.len() => Value::Array(
                fields
                    .iter()
                    .zip(array()?)
                    .map(|(codec, value)| convert(codec, value))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Seq { item } => Value::Array(
                array()?
                    .iter()
                    .map(|value| convert(item, value))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Option { some } => match array()?.as_slice() {
                [] => Value::Array(vec![]),
                [value] => Value::Array(vec![convert(some, value)?]),
                _ => return Err("expected [] or [value]".into()),
            },
            Self::Result { ok, err } => match array()?.as_slice() {
                [tag, value] if tag == "ok" => Value::Array(vec![tag.clone(), convert(ok, value)?]),
                [tag, value] if tag == "err" => {
                    Value::Array(vec![tag.clone(), convert(err, value)?])
                }
                _ => return Err("expected [\"ok\", value] or [\"err\", value]".into()),
            },
            Self::Record { fields } if decoding => {
                let entries = array()?
                    .iter()
                    .map(|entry| match entry.as_array().map(Vec::as_slice) {
                        Some([Value::String(name), value]) => Ok((name.as_str(), value)),
                        _ => Err("expected [field name, value]"),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let fields = fields.iter().map(|(name, ty)| (name, ty));
                Value::Object(
                    ordered_fields(fields, entries.into_iter())?
                        .into_iter()
                        .collect(),
                )
            }
            Self::Record { fields } => {
                let map = value.as_object().ok_or("expected an object")?;
                if map.len() != fields.len() {
                    return Err("wrong number of record fields".into());
                }
                Value::Array(
                    fields
                        .iter()
                        .map(|(name, codec)| {
                            let value = map
                                .get(name)
                                .ok_or_else(|| format!("missing field '{name}'"))?;
                            Ok(Value::Array(vec![
                                Value::String(name.clone()),
                                convert(codec, value)?,
                            ]))
                        })
                        .collect::<Result<_, String>>()?,
                )
            }
            _ => return Err("value does not match the checked codec".into()),
        })
    }
}

struct LimitedBytes(Vec<u8>);

impl io::Write for LimitedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(io::Error::other("continuation wire size limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
