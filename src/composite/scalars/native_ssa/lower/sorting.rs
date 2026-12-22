//! Emit `sort` and `sortBy`.
use super::{Builder, Lowering, one, sequences::guard_pair};
use crate::composite::scalars::native_ssa::{
    rows::Field,
    sequence::{BUFFER, Cell},
    sorting::Sort,
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Op, Type, ValueId};

impl Lowering<'_> {
    pub(super) fn sort(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: Sort,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = self.steps[index].metadata.clone();
        let metadata = &metadata;
        let source = self.plan.steps[index].src;
        let int = |builder: &mut Builder<'_>, block, value| {
            one(builder, block, Op::Const(Constant::I64(value)), metadata)
        };
        let (cell, explicit) = spec.keys;
        if let Some((keys, mismatch)) = explicit {
            let lengths = [
                self.item_count(builder, *block, keys, cell, metadata)?,
                self.item_count(builder, *block, source, spec.items, metadata)?,
            ];
            let differ = Op::Compare(Compare::Ne, lengths[0], lengths[1]);
            let differ = one(builder, *block, differ, metadata)?;
            guard_pair(builder, block, differ, mismatch, lengths, metadata)?;
        }
        let mut args = vec![self.value(explicit.map_or(source, |(keys, _)| keys))];
        if cell.is_words() {
            let field = Field::Int as i64;
            let schema = if cell == Cell::Pair {
                field | field << 2
            } else {
                field
            };
            args.push(int(builder, *block, schema)?);
        }
        let order = Op::Call(spec.order, args);
        let order = self.build(builder, block, order, BUFFER, spec.refused, metadata)?[0];
        let mut args = vec![self.value(source), order];
        let result = if spec.items.is_words() {
            let width = if spec.items == Cell::Pair { 2 } else { 1 };
            args.push(int(builder, *block, width)?);
            BUFFER
        } else {
            Type::ROWS
        };
        let sorted = Op::Call(spec.pick, args);
        self.build(builder, block, sorted, result, spec.refused, metadata)
    }
}
