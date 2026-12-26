//! Metadata of a benchmark. The launcher only has to free values and never
//! shows one, so it gets what each word is and no layout. It has no messages
//! either: `tessera bench` words a failure.
use super::{
    Launcher, unsupported,
    wire::{self, Lane},
};
use crate::{
    ExecutionFailure,
    native_ssa::{FunctionId, Type, sequence, storage},
};

fn lane(ty: Type) -> Lane {
    match ty {
        Type::TEXT => Lane::Text,
        Type::BYTES => Lane::Bytes,
        Type::ROWS => Lane::Rows,
        sequence::BUFFER => Lane::Ints,
        _ => Lane::Word,
    }
}

impl Launcher {
    /// `setup` returns what `measured` takes.
    pub(crate) fn bench(
        verified: storage::StorageVerified<'_>,
        [setup, measured]: [FunctionId; 2],
    ) -> Result<Self, ExecutionFailure> {
        let module = verified.ssa();
        let function = |id: FunctionId| {
            let signature = &module.functions[id.0].signature;
            (signature, &verified.contracts()[&id])
        };
        let ((inputs, made), (call, used)) = (function(setup), function(measured));
        // The launcher owns every result, and a call only reads its arguments.
        let owned = |results: &[Type], modes: &[storage::ResultMode]| {
            results.iter().zip(modes).all(|(&ty, mode)| match mode {
                storage::ResultMode::Allocate { .. } => lane(ty) != Lane::Word,
                storage::ResultMode::Scalar => !matches!(ty, Type::Buffer(_)),
                _ => false,
            })
        };
        let read = [storage::Param::Read, storage::Param::Scalar];
        if !inputs.params.is_empty()
            || inputs.results != call.params
            || !owned(&inputs.results, &made.results)
            || !owned(&call.results, &used.results)
            || !used.params.iter().all(|mode| read.contains(mode))
        {
            return Err(unsupported("a benchmark has to own its inputs and results"));
        }
        let lanes = [&inputs.results, &call.results]
            .map(|types| types.iter().map(|&ty| lane(ty)).collect::<Vec<_>>());
        let bytes = wire::encode_bench(&lanes);
        if bytes.len() > wire::MAX_METADATA_BYTES {
            return Err(super::metadata_too_large());
        }
        Ok(Self {
            entry: setup,
            array_functions: None,
            array_maps: false,
            entry_axes: false,
            array_bounds: false,
            nested_results: false,
            text: false,
            snapshots: false,
            flat: true,
            structured: false,
            provider: None,
            tasks: None,
            error_set: false,
            streams: false,
            files: false,
            // `tessera bench` reads the times only.
            warnings: Vec::new(),
            bench: Some([setup.0, measured.0]),
            bytes,
        })
    }
}
