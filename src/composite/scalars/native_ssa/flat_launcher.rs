//! Keep source kinds at the packaged boundary: the verified word signature
//! alone cannot distinguish a sequence from interleaved map entries.
use super::*;
use crate::native_ssa::{
    Verified,
    launcher::{Launcher, flat::Kind as WireKind},
};

fn kind(kind: &Kind) -> Result<WireKind, ExecutionFailure> {
    Ok(match kind {
        Kind::Seq(_) if sequence::is_sequence(kind) => WireKind::Sequence,
        Kind::Seq(_) if tables::is_pairs(kind) => WireKind::Pairs,
        Kind::Map(..) if tables::is_table(kind) => WireKind::Map,
        Kind::Set(_) if tables::is_table(kind) => WireKind::Set,
        Kind::String => WireKind::STRING,
        kind => WireKind::Scalar(crate::native_ssa::launcher::tag(
            plain_type(kind).ok_or_else(|| {
                unsupported(
                    "launcher",
                    format!("unsupported packaged flat collection boundary type {kind}"),
                )
            })?,
        )?),
    })
}

impl Plan {
    pub(in crate::composite) fn has_native_flat_collections(&self) -> bool {
        self.slots
            .iter()
            .any(|kind| sequence::is_sequence(kind) || tables::storage(kind).is_some())
    }

    pub(in crate::composite) fn with_flat_launcher<T>(
        &self,
        linked: &Linked,
        consume: impl FnOnce(Verified<'_>, FunctionId, Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let ([result], [(name, _)]) = (self.output_kinds.as_slice(), self.outputs.as_slice())
        else {
            return Err(unsupported(
                "launcher",
                "the flat launcher requires one result value",
            ));
        };
        if name != "result" || self.result_layout.leaf().is_none() {
            return Err(unsupported(
                "launcher",
                "the flat launcher requires an unnamed result",
            ));
        }
        let (admission, _) = self.launcher_admission(linked)?;
        let params = self
            .inputs
            .iter()
            .map(kind)
            .collect::<Result<Vec<_>, _>>()?;
        let result = match result {
            Kind::Option(payload) if **payload == Kind::INT => WireKind::OptionalInt,
            _ => kind(result)?,
        };
        let (module, entry, contracts) = if self
            .slots
            .iter()
            .any(|kind| tables::storage(kind).is_some())
        {
            self.lower_native_tables(linked)?
        } else {
            self.lower_native_sequence(linked)?
        };
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(text::invalid_storage)?;
        let memory_refusal = self
            .check_execution_limits(crate::ExecutionLimits {
                memory: Some(0),
                ..Default::default()
            })
            .err()
            .map(|failure| linked.execution_failure(failure));
        let launcher = Launcher::flat(
            verified,
            entry,
            linked,
            &params,
            result,
            admission,
            memory_refusal,
        )?;
        Ok(consume(verified.ssa(), entry, launcher))
    }
}
