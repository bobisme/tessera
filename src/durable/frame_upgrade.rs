// Included after the generated program identity, so adding the maintenance
// interface does not change the pin of an otherwise identical program.
use crate::{
    COMPILED_MANIFEST, PROGRAM_IDENTITY, SCHEMA_IDENTITY, TIMER_ORDER,
    continuation_codec::{Codec, MAX_BYTES, Schema},
};

use serde::{Deserialize, Serialize};

const FRAME_MAGIC: &[u8] = b"TESFRAME\x01";
const FORMAT: &str = "tessera.timer-migration/1";
pub(crate) const MAX_DESCRIPTOR_BYTES: usize = MAX_BYTES * 4;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    format: String,
    program: String,
    state_codec: String,
    manifest: String,
    timer_order: Vec<String>,
}

#[derive(Deserialize)]
struct Version {
    workflow: String,
    version: u32,
}

pub(crate) fn descriptor() -> Result<String> {
    serde_json::to_string(&Descriptor {
        format: FORMAT.into(),
        program: PROGRAM_IDENTITY.into(),
        state_codec: SCHEMA_IDENTITY.into(),
        manifest: std::str::from_utf8(COMPILED_MANIFEST)
            .map_err(|error| error.to_string())?
            .into(),
        timer_order: TIMER_ORDER.iter().map(|site| (*site).into()).collect(),
    })
    .map_err(|error| error.to_string())
}

pub(crate) struct Source {
    pub(crate) program: String,
    schema: Schema,
}

impl Source {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_DESCRIPTOR_BYTES {
            return Err("migration descriptor exceeds the size limit".into());
        }
        let old: Descriptor = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if old.format != FORMAT
            || !old.program.starts_with("tessera.durable_native/1:")
            || !old
                .timer_order
                .iter()
                .map(String::as_str)
                .eq(TIMER_ORDER.iter().copied())
        {
            return Err("incompatible native frame format or ordered timer identities".into());
        }
        let old_version: Version =
            serde_json::from_str(&old.manifest).map_err(|error| error.to_string())?;
        let target_version: Version =
            serde_json::from_slice(COMPILED_MANIFEST).map_err(|error| error.to_string())?;
        if old_version.workflow != target_version.workflow
            || old_version.version >= target_version.version
        {
            return Err("migration requires the same workflow and a higher schema version".into());
        }
        let schema = Schema::from_compiled_manifest(old.manifest.as_bytes(), &old.state_codec)?;
        let target = crate::durable_frame::schema().map_err(|error| error.to_string())?;
        if schema.continuations().len() != target.continuations().len() {
            return Err("migration cannot add or remove timer sites".into());
        }
        for (site, before) in schema.continuations() {
            let after = target
                .continuations()
                .get(site)
                .ok_or("missing target timer site")?;
            if before.effect() != after.effect() || before.fields().len() != after.fields().len() {
                return Err(format!("incompatible effect or live fields at {site}"));
            }
            for (name, codec) in before.fields() {
                let replacement = after
                    .fields()
                    .get(name)
                    .ok_or("missing target live field")?;
                if !compatible(codec, replacement)? {
                    return Err(format!("incompatible live field {name} at {site}"));
                }
            }
        }
        Ok(Self {
            program: old.program,
            schema,
        })
    }

    pub(crate) fn state_codec(&self) -> &str {
        self.schema.schema_identity()
    }

    pub(crate) fn validate(&self, frame: &[u8]) -> Result<String> {
        Ok(self.decode(frame)?.suspension)
    }

    pub(crate) fn migrate(&self, frame: &[u8]) -> Result<Vec<u8>> {
        let state = self.decode(frame)?;
        let payload = crate::durable_frame::schema()
            .map_err(|error| error.to_string())?
            .encode(&state)?;
        let mut bytes =
            Vec::with_capacity(FRAME_MAGIC.len() + PROGRAM_IDENTITY.len() + 32 + payload.len());
        bytes.extend_from_slice(FRAME_MAGIC);
        bytes.extend_from_slice(PROGRAM_IDENTITY.as_bytes());
        bytes.extend_from_slice(blake3::hash(&payload).as_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    fn decode(&self, frame: &[u8]) -> Result<crate::continuation_codec::State> {
        let (checksum, payload) = frame
            .strip_prefix(FRAME_MAGIC)
            .and_then(|bytes| bytes.strip_prefix(self.program.as_bytes()))
            .and_then(|bytes| bytes.split_first_chunk::<32>())
            .ok_or("incompatible source frame format or program")?;
        if payload.len() > MAX_BYTES || blake3::hash(payload).as_bytes() != checksum {
            return Err("damaged source frame payload".into());
        }
        self.schema.decode(payload)
    }
}

fn compatible(before: &Codec, after: &Codec) -> Result<bool> {
    if let (Codec::Int { bounds: before }, Codec::Int { bounds: after }) = (before, after) {
        let (low, high) = before.unwrap_or((i64::MIN, i64::MAX));
        let (target_low, target_high) = after.unwrap_or((i64::MIN, i64::MAX));
        return Ok(target_low <= low && high <= target_high);
    }
    let value = |codec| serde_json::to_value(codec).map_err(|error| error.to_string());
    Ok(value(before)? == value(after)?)
}
