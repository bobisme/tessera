use super::{Builder, Lowering, guard_with_lane, one};
use crate::composite::scalars::native_ssa::tables::Operation;
use crate::native_ssa::{BlockId, Compare, Constant, Error, Math, Op, ValueId};

impl Lowering<'_> {
    pub(super) fn table(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.value(self.plan.steps[index].src);
        let metadata = &self.steps[index].metadata;
        match op {
            Operation::Length => {
                let len = one(builder, *block, Op::Len(source), metadata)?;
                let two = one(builder, *block, Op::Const(Constant::I64(2)), metadata)?;
                let len = one(builder, *block, Op::Checked(Math::Div, len, two), metadata)?;
                Ok(vec![len])
            }
            Operation::Pair {
                callee,
                offset,
                failure,
            } => {
                let offset = self.value(offset);
                let call = Op::Call(callee, vec![source, offset]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                let bad = Op::Compare(Compare::Eq, result[2], no);
                let bad = one(builder, *block, bad, metadata)?;
                guard_with_lane(builder, block, bad, failure, Some(offset), metadata)?;
                Ok(vec![result[0], result[1]])
            }
        }
    }
}
