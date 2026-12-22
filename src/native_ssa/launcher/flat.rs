//! Package the existing storage-verified flat collection profile.
use super::{Launcher, append_count, append_text, json, unsupported, wire};
use crate::{
    ExecutionFailure,
    modules::Linked,
    native_ssa::{FunctionId, SiteId, Terminator, Type, Verified, rows, sequence, storage, text},
};

#[path = "../../../runtime/native_cpu/launcher_flat_wire.rs"]
pub(super) mod metadata;
use crate::composite::scalars::DynamicFailure as Dynamic;
use metadata::Detail;
pub(crate) use metadata::{
    Case, Container, FEATURE, Kind, MAX_FIELDS, Output, RowField, STRUCTURED_FEATURE, TEXT_FEATURE,
    VALUES_FEATURE, Value,
};

pub(crate) fn admitted(
    module: Verified<'_>,
) -> Vec<(&'static str, &'static crate::native_ssa::Signature)> {
    let mut helpers = sequence::admitted(module);
    helpers.extend(text::admitted(module));
    helpers.extend(rows::admitted(module));
    helpers
}

fn abi(kind: Kind) -> Type {
    match kind {
        Kind::Scalar(wire::Kind::I64) => Type::I64,
        Kind::Scalar(wire::Kind::F32) => Type::F32,
        Kind::Scalar(wire::Kind::F64) => Type::F64,
        Kind::Scalar(wire::Kind::Bool) => Type::BOOL,
        Kind::Scalar(wire::Kind::String) => Type::TEXT,
        Kind::Rune => Type::I64,
        Kind::Rows(..) => Type::ROWS,
        _ => sequence::BUFFER,
    }
}

/// The SSA result types of the words the launcher will decode.
fn result_types(result: &Output<'_>) -> Vec<Type> {
    match result {
        Output::Single(Kind::OptionalInt) => vec![Type::I64, Type::I64],
        Output::Single(kind) => vec![abi(*kind)],
        output => output.values().flat_map(lane_types).collect(),
    }
}

/// One type for each lane; a tag is an Int word.
fn lane_types(value: &Value<'_>) -> Vec<Type> {
    let mut types = Vec::new();
    value.lanes(&mut |kind| types.push(kind.map_or(Type::I64, abi)));
    types
}

impl Launcher {
    pub(crate) fn uses_flat_text(&self) -> bool {
        self.flat && metadata::Metadata::decode(&self.bytes).is_some_and(|flat| flat.needs_text())
    }

    pub(crate) fn uses_flat_values(&self) -> bool {
        self.flat && metadata::Metadata::decode(&self.bytes).is_some_and(|flat| flat.needs_values())
    }

    pub(crate) fn flat(
        verified: storage::StorageVerified<'_>,
        entry: FunctionId,
        linked: &Linked,
        params: &[Value<'_>],
        result: &Output<'_>,
        admission: ExecutionFailure,
        memory_refusal: Option<ExecutionFailure>,
    ) -> Result<Self, ExecutionFailure> {
        let module = verified.ssa();
        let signature = &module.functions[entry.0].signature;
        let types = result_types(result);
        let contract = &verified.contracts()[&entry];
        let result_modes: Vec<_> = types
            .iter()
            .map(|&ty| match ty {
                Type::TEXT => text::OWNED_TEXT,
                sequence::BUFFER => sequence::OWNED,
                Type::ROWS => rows::OWNED,
                _ => storage::ResultMode::Scalar,
            })
            .collect();
        if signature.params != params.iter().flat_map(lane_types).collect::<Vec<_>>()
            || signature.results != types
            || contract.results != result_modes
            || !contract
                .params
                .iter()
                .zip(&signature.params)
                .all(|(&mode, ty)| {
                    mode == if matches!(ty, Type::Buffer(_)) {
                        storage::Param::Read
                    } else {
                        storage::Param::Scalar
                    }
                })
        {
            return Err(unsupported(
                "flat launcher requires admitted loans and independent result owners",
            ));
        }
        let helpers = admitted(module);
        if module.functions.iter().any(|function| {
            function.body.is_none()
                && !helpers.contains(&(function.name.as_str(), &function.signature))
        }) {
            return Err(unsupported(
                "the flat launcher does not admit this external call",
            ));
        }
        let mut bytes = metadata::MAGIC.to_vec();
        append_count(&mut bytes, params.len())?;
        append_count(&mut bytes, module.failure_sites.len())?;
        bytes.push(result.tag());
        metadata::encode_param_tags(params, &mut bytes);
        result.encode_layout(&mut bytes);
        metadata::encode_param_layouts(params, &mut bytes);
        append_text(&mut bytes, &admission.message)?;
        append_text(
            &mut bytes,
            &admission
                .declaration
                .map(json)
                .transpose()?
                .unwrap_or_default(),
        )?;
        if let Some(failure) = memory_refusal {
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        } else {
            append_text(&mut bytes, "")?;
            append_text(&mut bytes, "")?;
        }
        let mut details = Vec::with_capacity(module.failure_sites.len());
        for index in 0..module.failure_sites.len() {
            let site = SiteId(index);
            let detail = match Dynamic::of(module, site) {
                None => Detail::Static,
                Some(Dynamic::Index) => Detail::Index,
                Some(Dynamic::Slice) => Detail::Slice,
                Some(Dynamic::Filter) => Detail::Filter,
                Some(Dynamic::Shape) => Detail::Shape,
            };
            // Render sample lanes, then keep only the static prefix.
            let sample: &[u64] = match detail {
                Detail::Static => &[],
                Detail::Index => &[0],
                Detail::Slice | Detail::Filter | Detail::Shape => &[0, 0],
            };
            let mut failure = linked
                .native_sequence_failure(module, site, sample)
                .ok_or_else(|| {
                    unsupported("the flat launcher does not admit this dynamic failure site")
                })?;
            if let Some(suffix) = detail.message(sample) {
                failure.message = failure
                    .message
                    .strip_suffix(&suffix)
                    .ok_or_else(|| unsupported("invalid flat failure diagnostic"))?
                    .to_owned();
            }
            details.push(detail);
            bytes.push(detail as u8);
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        }
        for body in module
            .functions
            .iter()
            .filter_map(|function| function.body.as_ref())
        {
            if body.blocks.iter().any(|block| {
                let (site, lanes) = match block.exit.as_ref().unwrap().term {
                    Terminator::Fail { site, lane } => (site, usize::from(lane.is_some())),
                    Terminator::FailPair { site, .. } => (site, 2),
                    _ => return false,
                };
                !matches!(
                    (details[site.0], lanes),
                    (Detail::Static, 0)
                        | (Detail::Index, 1)
                        | (Detail::Slice, 1 | 2)
                        | (Detail::Filter | Detail::Shape, 2)
                )
            }) {
                return Err(unsupported(
                    "flat launcher failure lanes do not match their diagnostic site",
                ));
            }
        }
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(unsupported("launcher metadata exceeds its size limit"));
        }
        if metadata::Metadata::decode(&bytes).is_none() {
            return Err(unsupported(
                "the entry layout exceeds the launcher's limits",
            ));
        }
        Ok(Self {
            entry,
            array_functions: None,
            text: false,
            snapshots: false,
            flat: true,
            structured: !matches!(result, Output::Single(_))
                || details
                    .iter()
                    .any(|detail| !matches!(detail, Detail::Static | Detail::Index)),
            provider: None,
            bytes,
        })
    }
}
