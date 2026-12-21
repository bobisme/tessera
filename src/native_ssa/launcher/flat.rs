//! Package the existing storage-verified flat collection profile.
use super::{Launcher, append_count, append_text, json, unsupported, wire};
use crate::{
    ExecutionFailure,
    modules::Linked,
    native_ssa::{FunctionId, SiteId, Terminator, Type, Verified, sequence, storage, text},
};

#[path = "../../../runtime/native_cpu/launcher_flat_wire.rs"]
mod metadata;
pub(crate) use metadata::{FEATURE, Kind};

pub(crate) fn admitted(
    module: Verified<'_>,
) -> Vec<(&'static str, &'static crate::native_ssa::Signature)> {
    let mut helpers = sequence::admitted(module);
    helpers.extend(text::admitted(module));
    helpers
}

fn abi(kind: Kind) -> Type {
    match kind {
        Kind::Scalar(wire::Kind::I64) => Type::I64,
        Kind::Scalar(wire::Kind::F32) => Type::F32,
        Kind::Scalar(wire::Kind::F64) => Type::F64,
        Kind::Scalar(wire::Kind::Bool) => Type::BOOL,
        Kind::Scalar(wire::Kind::String) => Type::TEXT,
        _ => sequence::BUFFER,
    }
}

impl Launcher {
    pub(crate) fn flat(
        verified: storage::StorageVerified<'_>,
        entry: FunctionId,
        linked: &Linked,
        params: &[Kind],
        result: Kind,
        admission: ExecutionFailure,
        memory_refusal: Option<ExecutionFailure>,
    ) -> Result<Self, ExecutionFailure> {
        let module = verified.ssa();
        let signature = &module.functions[entry.0].signature;
        let types = if matches!(result, Kind::OptionalInt) {
            vec![Type::I64, Type::I64]
        } else {
            vec![abi(result)]
        };
        let contract = &verified.contracts()[&entry];
        let result_modes: Vec<_> = types
            .iter()
            .map(|&ty| match ty {
                Type::TEXT => text::OWNED_TEXT,
                sequence::BUFFER => sequence::OWNED,
                _ => storage::ResultMode::Scalar,
            })
            .collect();
        if params.iter().any(|kind| matches!(kind, Kind::OptionalInt))
            || !signature
                .params
                .iter()
                .copied()
                .eq(params.iter().copied().map(abi))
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
                "flat launcher requires admitted loans and one independent result",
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
        bytes.extend(params.iter().map(|kind| kind.tag()));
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
        let mut dynamic_sites = Vec::with_capacity(module.failure_sites.len());
        for index in 0..module.failure_sites.len() {
            let site = SiteId(index);
            let (dynamic, failure) = if let Some(failure) =
                linked.native_sequence_failure(module, site, None)
            {
                (false, failure)
            } else {
                let mut failure = linked
                    .native_sequence_failure(module, site, Some(0))
                    .ok_or_else(|| {
                        unsupported("the flat launcher does not admit this dynamic failure site")
                    })?;
                failure.message = failure
                    .message
                    .strip_suffix("index 0 is out of bounds")
                    .ok_or_else(|| unsupported("invalid flat bounds diagnostic"))?
                    .to_owned();
                (true, failure)
            };
            dynamic_sites.push(dynamic);
            bytes.push(u8::from(dynamic));
            append_text(&mut bytes, &failure.to_string())?;
            append_text(&mut bytes, &json(failure)?)?;
        }
        for body in module
            .functions
            .iter()
            .filter_map(|function| function.body.as_ref())
        {
            if body.blocks.iter().any(|block| {
                matches!(block.exit.as_ref().unwrap().term,
                    Terminator::Fail { site, lane } if dynamic_sites[site.0] != lane.is_some())
            }) {
                return Err(unsupported(
                    "flat launcher failure lane does not match its diagnostic site",
                ));
            }
        }
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(unsupported("launcher metadata exceeds its size limit"));
        }
        Ok(Self {
            entry,
            array_functions: None,
            text: false,
            snapshots: false,
            flat: true,
            provider: None,
            bytes,
        })
    }
}
