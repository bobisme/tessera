//! Package the existing storage-verified flat collection profile.
use super::{
    Admission, Launcher, append_count, append_text, json, metadata_too_large, provider_wire,
    unsupported, wire,
};
use std::collections::{HashMap, hash_map::Entry};

use crate::{
    ExecutionFailure,
    modules::Linked,
    native_ssa::{FunctionId, SiteId, Type, Verified, groups, rows, sequence, storage, text},
};

#[path = "../../../runtime/native_cpu/launcher_flat_wire.rs"]
pub(super) mod metadata;
use crate::composite::scalars::DynamicFailure as Dynamic;
use metadata::Detail;
pub(crate) use metadata::{
    ARRAY_FEATURE, BOXED_FEATURE, BUILDER_FEATURE, BYTE_ROWS_FEATURE, BYTES_FEATURE, CELLS_FEATURE,
    COMPOSITE_KEY_FEATURE, Case, Container, DEEP_FEATURE, DURATION_FEATURE, ELEMENTS_FEATURE,
    EXTENT_FEATURE, F64_MATH_FEATURE, FAILURE_LANES, FAILURE_WORDS, FEATURE, FIND_FEATURE,
    FROM_RUNES_FEATURE, HOLE, JOIN_BYTES_FEATURE, Kind, LOSSY_FEATURE, MAX_FIELDS, MEMBER_FEATURE,
    MOVES_FEATURE, NESTED_FEATURE, Output, PACK_FEATURE, RANDOM_FEATURE, RANDOM_OPERATIONS_FEATURE,
    RECURSION_FEATURE, REGEX_FEATURE, REPEATED_FEATURE, ROWS_GROW_FEATURE, RowField,
    SCHEMA_FEATURE, SHA256_FEATURE, SHAPE_FEATURE, SHOW_FEATURE, SORTED_FEATURE,
    STRUCTURED_FEATURE, TEXT_EXTEND_FEATURE, TEXT_FEATURE, TEXT_KEEP_FEATURE, TIMESTAMP_FEATURE,
    TIMESTAMP_TEXT_FEATURE, TOKENS_FEATURE, UNICODE_FEATURE, VALUES_FEATURE, Value, descriptor,
    fill,
};

pub(crate) fn admitted<'a>(
    module: Verified<'a>,
) -> Vec<(&'a str, &'a crate::native_ssa::Signature)> {
    let mut helpers = sequence::admitted(module);
    helpers.extend(text::admitted(module));
    helpers.extend(rows::admitted(module));
    helpers.extend(crate::native_ssa::bytes::admitted(module));
    helpers.extend(groups::admitted(module));
    helpers.extend(crate::native_ssa::f64_math::admitted(module));
    helpers
}

fn abi(kind: Kind) -> Type {
    match kind {
        Kind::Scalar(wire::Kind::I64) => Type::I64,
        Kind::Scalar(wire::Kind::F32) => Type::F32,
        Kind::Scalar(wire::Kind::F64) => Type::F64,
        Kind::Scalar(wire::Kind::Bool) => Type::BOOL,
        Kind::Scalar(wire::Kind::String) => Type::TEXT,
        Kind::Rune | Kind::IoError | Kind::Utf8Error => Type::I64,
        Kind::Timestamp | Kind::Duration | Kind::Instant => Type::I64,
        Kind::Bytes | Kind::Key => Type::BYTES,
        Kind::Rows(..) | Kind::Nested(_) | Kind::Boxed => Type::ROWS,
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
    fn flat_metadata(&self) -> Option<metadata::Metadata<'_>> {
        if !self.flat {
            return None;
        }
        let provided = wire::split_provider(&self.bytes);
        metadata::Metadata::decode(provided.map_or(&self.bytes, |(_, _, bytes)| bytes))
    }

    pub(crate) fn uses_flat_text(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_text())
    }

    pub(crate) fn uses_flat_bytes(&self) -> bool {
        let provider = self.provider.is_some();
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_bytes(provider))
    }

    pub(crate) fn uses_timestamps(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_timestamps())
    }

    pub(crate) fn uses_durations(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_durations())
    }

    pub(crate) fn uses_keys(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_keys())
    }

    pub(crate) fn uses_named_extents(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_extents())
    }

    pub(crate) fn uses_arrays(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_arrays())
    }

    pub(crate) fn uses_bounds(&self) -> bool {
        self.array_bounds || self.flat_metadata().is_some_and(|flat| flat.needs_bounds())
    }

    pub(crate) fn uses_shapes(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_shapes())
    }

    /// Whether some failure sites are equal, and stored once.
    pub(crate) fn uses_repeated_sites(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_repeated())
    }

    pub(crate) fn uses_flat_values(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_values())
    }

    pub(crate) fn uses_byte_rows(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_byte_rows())
    }

    pub(crate) fn uses_elements(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_elements())
    }

    pub(crate) fn uses_boxes(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_boxes())
    }

    pub(crate) fn uses_composite_keys(&self) -> bool {
        self.flat_metadata()
            .is_some_and(|flat| flat.needs_composite_keys())
    }

    pub(crate) fn uses_flat_nested(&self) -> bool {
        self.flat_metadata().is_some_and(|flat| flat.needs_nested())
    }

    pub(crate) fn flat(
        verified: storage::StorageVerified<'_>,
        entry: FunctionId,
        linked: &Linked,
        params: &[Value<'_>],
        result: &Output<'_>,
        admission: Admission,
        memory_refusal: Option<ExecutionFailure>,
        provider: Option<(&[u8], usize)>,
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
                Type::BYTES => crate::native_ssa::bytes::OWNED,
                _ => storage::ResultMode::Scalar,
            })
            .collect();
        let mut inputs: Vec<_> = params.iter().flat_map(lane_types).collect();
        // The invocation context follows the entry's own arguments.
        inputs.extend(provider.map(|_| Type::I64));
        if signature.params != inputs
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
        let helpers = if provider.is_some() {
            crate::composite::scalars::admitted_provider_imports(module)
        } else {
            admitted(module)
        };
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
        append_text(&mut bytes, &admission.input.message)?;
        append_text(
            &mut bytes,
            &admission
                .input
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
        // Where each different site is.
        let first = bytes.len();
        let mut known: HashMap<Vec<u8>, usize> = HashMap::new();
        for index in 0..module.failure_sites.len() {
            let site = SiteId(index);
            let detail = match Dynamic::of(module, site) {
                None => Detail::Static,
                Some(Dynamic::Index) => Detail::Index,
                Some(Dynamic::Slice) => Detail::Slice,
                Some(Dynamic::Filter) => Detail::Filter,
                Some(Dynamic::SortBy) => Detail::SortBy,
                Some(Dynamic::Item) => Detail::Item,
                Some(Dynamic::Lengths) => Detail::Lengths,
                Some(Dynamic::Shape) => Detail::Shape,
                Some(Dynamic::Overflow) => Detail::Overflow,
                Some(Dynamic::Holes) => Detail::Holes,
                Some(Dynamic::Elements) => Detail::Elements,
                Some(Dynamic::Text) => Detail::Text,
            };
            // Render sample lanes, then keep only the static prefix.
            let sample: &[u64] = match detail {
                Detail::Static | Detail::Holes => &[],
                Detail::Index | Detail::Overflow | Detail::Item | Detail::Elements => &[0],
                Detail::Slice
                | Detail::Filter
                | Detail::Shape
                | Detail::SortBy
                | Detail::Lengths
                | Detail::Text => &[0, 0],
            };
            // A message with holes is complete as it is.
            let whole = (detail == Detail::Holes)
                .then(|| module.static_failure(site))
                .flatten()
                .map(|failure| linked.execution_failure(failure));
            let mut failure = whole
                .or_else(|| linked.native_sequence_failure(module, site, sample))
                .or_else(|| {
                    // The provider reports the effect that failed here.
                    provider?;
                    let message = "missing native provider diagnostic";
                    let failure = module.failure_with_message(site, message)?;
                    Some(linked.execution_failure(failure))
                })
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
            let named = module.failure_sites[index].operation.as_str();
            if detail == Detail::Static
                && named == groups::DEPTH_CHECK
                && !module.recursive.is_empty()
                && failure.message.contains(groups::TOO_DEEP)
            {
                let last = usize::try_from(groups::LAST).expect("a positive limit");
                failure = failure.with_counts(groups::DEPTH_CHECK, last + 2, last + 1);
            }
            details.push(detail);
            let mut entry = vec![detail as u8];
            append_text(&mut entry, &failure.to_string())?;
            if detail == Detail::Elements {
                // The launcher writes the number of elements where the zero is.
                let failure = failure.with_counts("elements", 0, crate::array_view::LIMIT);
                let hole = format!("\"observed\":{HOLE}");
                let json = json(failure)?.replace("\"observed\":0", &hole);
                append_text(&mut entry, &json)?;
            } else {
                append_text(&mut entry, &json(failure)?)?;
            }
            let at = bytes.len() - first;
            match known.entry(entry) {
                Entry::Occupied(same) => {
                    bytes.push(metadata::REPEATED);
                    append_count(&mut bytes, *same.get())?;
                }
                Entry::Vacant(new) => {
                    bytes.extend_from_slice(new.key());
                    new.insert(at);
                }
            }
            if bytes.len() > wire::MAX_METADATA_BYTES {
                return Err(metadata_too_large());
            }
        }
        for body in module
            .functions
            .iter()
            .filter_map(|function| function.body.as_ref())
        {
            let mismatched = body.blocks.iter().find_map(|block| {
                let (site, lanes) = block.exit.as_ref().unwrap().term.failure()?;
                let lanes = lanes.len();
                let agree = matches!(
                    (details[site.0], lanes),
                    (Detail::Static, 0)
                        | (Detail::Index | Detail::Overflow | Detail::Item | Detail::Elements, 1)
                        | (Detail::Slice, 1 | 2)
                        // The verifier has counted the holes.
                        | (Detail::Holes, _)
                        | (
                            Detail::Filter
                                | Detail::Shape
                                | Detail::SortBy
                                | Detail::Lengths
                                | Detail::Text,
                            2
                        )
                );
                (!agree).then_some((site, lanes))
            });
            if let Some((site, lanes)) = mismatched {
                let site = &module.failure_sites[site.0];
                return Err(unsupported(&format!(
                    "a failure of '{}' has {lanes} lanes, which its diagnostic {:?} does not expect",
                    site.operation, site.message,
                )));
            }
        }
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(metadata_too_large());
        }
        let Some(flat) = metadata::Metadata::decode(&bytes) else {
            return Err(unsupported(
                "the entry layout exceeds the launcher's limits",
            ));
        };
        let [argument, result_needs] = flat.needs_host();
        if argument || result_needs && provider.is_none() {
            return Err(unsupported("only an effect makes IOError values"));
        }
        let host_effects = provider
            .map(|(payload, slots)| {
                provider_wire::Provider::decode(payload, slots, module.failure_sites.len())
                    .map(|provider| {
                        let wraps =
                            matches!(provider.entry_error, provider_wire::EntryError::Wrapped);
                        let has = |op| provider.sites.iter().flatten().any(|site| site.op == op);
                        let opens = [provider_wire::Op::StreamFile, provider_wire::Op::WithFile];
                        (provider.effects(), wraps, opens.map(has))
                    })
                    .ok_or_else(|| unsupported("invalid standalone provider metadata"))
            })
            .transpose()?;
        let mut launcher = Self {
            entry,
            array_functions: None,
            array_maps: false,
            entry_axes: false,
            array_bounds: false,
            nested_results: false,
            text: false,
            snapshots: false,
            flat: true,
            structured: !matches!(result, Output::Single(_))
                || details
                    .iter()
                    .any(|detail| !matches!(detail, Detail::Static | Detail::Index)),
            error_set: host_effects.as_ref().is_some_and(|&(_, wraps, _)| wraps),
            streams: host_effects
                .as_ref()
                .is_some_and(|&(.., [streams, _])| streams),
            files: host_effects.as_ref().is_some_and(|&(.., [_, files])| files),
            provider: host_effects.map(|(effects, ..)| effects),
            tasks: None,
            warnings: admission.warnings,
            bench: None,
            bytes,
        };
        if let Some((payload, slots)) = provider {
            let mut bytes = wire::PROVIDER_MAGIC.to_vec();
            append_count(&mut bytes, slots)?;
            append_count(&mut bytes, payload.len())?;
            bytes.extend_from_slice(payload);
            bytes.append(&mut launcher.bytes);
            if bytes.len() > wire::MAX_METADATA_BYTES {
                return Err(metadata_too_large());
            }
            launcher.bytes = bytes;
        }
        Ok(launcher)
    }
}
