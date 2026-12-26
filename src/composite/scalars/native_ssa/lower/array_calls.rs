//! Emit the call of an array helper.
use super::{Builder, Lowering};
use crate::composite::scalars::native_ssa::array_calls::Call;
use crate::native_ssa::{BlockId, Error, Terminator, Type, ValueId};

impl Lowering<'_> {
    /// Lend the arguments, and own what comes back.
    pub(super) fn array_call(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        call: &Call<'_>,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = self.steps[index].metadata.clone();
        let mut args = Vec::new();
        for &slot in call.args {
            args.extend(self.values(slot));
        }
        if let Some(row) = call.row {
            args.extend(self.schema(builder, *block, row, &metadata)?);
        }
        let success = builder.block(&call.results, metadata.clone())?;
        let term = Terminator::TryCall {
            callee: call.callee,
            args,
            success,
            cleanup: None,
            sites: call.sites,
        };
        builder.terminate(*block, term, metadata)?;
        *block = success;
        let values = builder.params(success)?.to_vec();
        for (&ty, &value) in call.results.iter().zip(&values) {
            if matches!(ty, Type::Buffer(_)) {
                self.collection_owners.push((ty, value));
            }
        }
        Ok(values)
    }
}
