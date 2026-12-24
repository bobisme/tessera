//! Runtime included in generated durable Rust crates. No clock, storage or
//! provider is opened here; the driver commits and completes timer intents.
use crate::{
    COMPILED_MANIFEST, FailureClass, NativeFailure, PROGRAM_IDENTITY, SCHEMA_IDENTITY, Site,
    continuation_codec::{MAX_BYTES, Schema, State},
    scalar::{Kind, Scalar},
    time_values::{Duration, Timestamp, sleep_duration},
};
use serde_json::{Number, Value};
use std::{collections::BTreeMap, sync::OnceLock};

const MAGIC: &[u8] = b"TESFRAME\x01";
const FRAME_SITE: Site = Site::new("durable state");

#[derive(Debug)]
pub enum FrameStep {
    Park {
        state: Vec<u8>,
        delay_ns: u64,
        operation_id: &'static str,
        warnings: Vec<String>,
    },
    Complete {
        output: String,
        warnings: Vec<String>,
    },
}

fn invalid(reason: impl Into<String>) -> NativeFailure {
    FRAME_SITE.fail(FailureClass::Diagnostic, reason)
}

pub(crate) fn schema() -> Result<&'static Schema, NativeFailure> {
    static SCHEMA: OnceLock<Result<Schema, String>> = OnceLock::new();
    SCHEMA
        .get_or_init(|| Schema::from_compiled_manifest(COMPILED_MANIFEST, SCHEMA_IDENTITY))
        .as_ref()
        .map_err(|message| invalid(message.clone()))
}

pub(crate) fn park(
    operation_id: &'static str,
    delay: &Scalar,
    slots: &[(&str, &Scalar)],
    warnings: Vec<String>,
    site: Site,
) -> Result<FrameStep, NativeFailure> {
    let Scalar::Duration(delay) = delay else {
        return Err(invalid("timer request has no duration"));
    };
    sleep_duration(*delay).map_err(|failure| failure.at_site(site))?;
    let delay_ns = delay.as_nanos() as u64;
    let slots = slots
        .iter()
        .map(|&(name, value)| Ok((name.to_owned(), save(value)?)))
        .collect::<Result<_, NativeFailure>>()?;
    let payload = schema()?
        .encode(&State {
            suspension: operation_id.into(),
            slots,
        })
        .map_err(invalid)?;
    let checksum = blake3::hash(&payload);
    let mut state = Vec::with_capacity(MAGIC.len() + PROGRAM_IDENTITY.len() + 32 + payload.len());
    state.extend_from_slice(MAGIC);
    state.extend_from_slice(PROGRAM_IDENTITY.as_bytes());
    state.extend_from_slice(checksum.as_bytes());
    state.extend(payload);
    Ok(FrameStep::Park {
        state,
        delay_ns,
        operation_id,
        warnings,
    })
}

pub(crate) fn decode(bytes: &[u8]) -> Result<State, NativeFailure> {
    let Some((checksum, payload)) = bytes
        .strip_prefix(MAGIC)
        .and_then(|bytes| bytes.strip_prefix(PROGRAM_IDENTITY.as_bytes()))
        .and_then(|bytes| bytes.split_first_chunk::<32>())
    else {
        return Err(invalid("incompatible durable frame format or program"));
    };
    if payload.len() > MAX_BYTES || blake3::hash(payload).as_bytes() != checksum {
        return Err(invalid("damaged durable frame payload"));
    }
    schema()?.decode(payload).map_err(invalid)
}

/// Validate a saved frame and return the logical operation it awaits.
/// This does not complete the timer or run program code.
pub fn validate_state(bytes: &[u8]) -> Result<String, NativeFailure> {
    Ok(decode(bytes)?.suspension)
}

fn save(value: &Scalar) -> Result<Value, NativeFailure> {
    let sequence = |items: &[Scalar]| {
        Ok(Value::Array(
            items
                .iter()
                .map(save)
                .collect::<Result<_, NativeFailure>>()?,
        ))
    };
    Ok(match value {
        Scalar::Unit => Value::Null,
        Scalar::Bool(b) => (*b).into(),
        Scalar::Int(n) => (*n).into(),
        Scalar::Real(n) => Number::from_f64(*n)
            .ok_or_else(|| invalid("nonfinite durable F64"))?
            .into(),
        Scalar::Rune(rune) => rune.to_string().into(),
        Scalar::String(value) => value.to_string().into(),
        Scalar::Bytes(bytes) => Value::Array(bytes.iter().copied().map(Value::from).collect()),
        Scalar::Duration(delay) => delay.as_nanos().into(),
        Scalar::Timestamp(time) => time.unix_nanos().into(),
        Scalar::Seq(items) => return sequence(items),
        Scalar::Tuple(items) => return sequence(items),
        Scalar::Option(None) => Value::Array(vec![]),
        Scalar::Option(Some(value)) => Value::Array(vec![save(value)?]),
        Scalar::Result(Ok(value)) => Value::Array(vec!["ok".into(), save(value)?]),
        Scalar::Result(Err(value)) => Value::Array(vec!["err".into(), save(value)?]),
        Scalar::Record(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| Ok((name.to_string(), save(value)?)))
                .collect::<Result<_, NativeFailure>>()?,
        ),
        _ => return Err(invalid("native value has no durable codec")),
    })
}

pub(crate) fn restore(
    slots: &BTreeMap<String, Value>,
    name: &str,
    kind: &Kind,
) -> Result<Scalar, NativeFailure> {
    slots
        .get(name)
        .and_then(|value| thaw(value, kind))
        .ok_or_else(|| invalid(format!("invalid restored field '{name}'")))
}

// The shared codec has already checked types and refinement bounds and
// decoded the wire representation. Rebuild the scalar representation, using
// declaration order for records rather than the JSON map's key order.
fn thaw(value: &Value, kind: &Kind) -> Option<Scalar> {
    let list = || value.as_array().map(Vec::as_slice);
    Some(match kind {
        Kind::Unit if value.is_null() => Scalar::Unit,
        Kind::Bool => Scalar::Bool(value.as_bool()?),
        Kind::Int(_) | Kind::I64 | Kind::U8 => Scalar::Int(value.as_i64()?),
        Kind::Real => Scalar::Real(value.as_f64()?),
        Kind::Rune => Scalar::Rune(value.as_str()?.chars().next()?),
        Kind::String => Scalar::String(value.as_str()?.into()),
        Kind::Bytes => Scalar::Bytes(
            list()?
                .iter()
                .map(|value| u8::try_from(value.as_u64()?).ok())
                .collect::<Option<_>>()?,
        ),
        Kind::Duration => Scalar::Duration(Duration::from_nanos(value.as_i64()?)),
        Kind::Timestamp => Scalar::Timestamp(Timestamp::from_unix_nanos(value.as_i64()?)),
        Kind::Seq(item) => Scalar::Seq(
            list()?
                .iter()
                .map(|value| thaw(value, item))
                .collect::<Option<_>>()?,
        ),
        Kind::Tuple(kinds) => {
            let values = list()?;
            if values.len() != kinds.len() {
                return None;
            }
            Scalar::Tuple(
                values
                    .iter()
                    .zip(kinds.iter())
                    .map(|(value, kind)| thaw(value, kind))
                    .collect::<Option<_>>()?,
            )
        }
        Kind::Option(item) => match list()? {
            [] => Scalar::Option(None),
            [value] => Scalar::Option(Some(thaw(value, item)?.into())),
            _ => return None,
        },
        Kind::Result(ok, err) => match list()? {
            [tag, value] if tag == "ok" => Scalar::ok(thaw(value, ok)?),
            [tag, value] if tag == "err" => Scalar::Result(Err(thaw(value, err)?.into())),
            _ => return None,
        },
        Kind::Record(fields) => Scalar::Record(
            fields
                .iter()
                .map(|(name, kind)| Some((name.as_str().into(), thaw(value.get(name)?, kind)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}
