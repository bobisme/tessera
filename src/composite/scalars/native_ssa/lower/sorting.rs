//! Emit `sort`, `sortBy` and `reverse`.
use super::{
    Builder, Lowering, guard, one,
    sequences::{Extent, guard_pair, in_bounds},
};
use crate::composite::scalars::native_ssa::{
    rows::Field,
    sequence::{BUFFER, Cell},
    sorting::{By, Sort},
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
        let (result, width) = match spec.items {
            Cell::Pair => (BUFFER, Some(2)),
            items if items.is_words() => (BUFFER, Some(1)),
            _ => (Type::ROWS, None),
        };
        let mut args = vec![self.value(source)];
        let sort = match spec.by {
            By::Items(sort) => sort,
            By::Keys {
                cell,
                slot,
                mismatch,
                order,
                pick,
            } => {
                let lengths = [
                    self.item_count(builder, *block, slot, cell, metadata)?,
                    self.item_count(builder, *block, source, spec.items, metadata)?,
                ];
                let differ = Op::Compare(Compare::Ne, lengths[0], lengths[1]);
                let differ = one(builder, *block, differ, metadata)?;
                guard_pair(builder, block, differ, mismatch, lengths, metadata)?;
                let mut keys = vec![self.value(slot)];
                if cell.is_words() {
                    let field = Field::Int as i64;
                    let schema = if cell == Cell::Pair {
                        field | field << 2
                    } else {
                        field
                    };
                    keys.push(int(builder, *block, schema)?);
                }
                let order = Op::Call(order, keys);
                args.push(self.build(builder, block, order, BUFFER, spec.refused, metadata)?[0]);
                pick
            }
            By::Backwards {
                allocate,
                pick,
                invalid,
            } => {
                let count = self.item_count(builder, *block, source, spec.items, metadata)?;
                let made =
                    self.allocate(builder, block, allocate, spec.refused, count, metadata)?;
                self.counted_loop(
                    builder,
                    block,
                    Extent::Owner(made),
                    vec![],
                    invalid,
                    metadata,
                    |this, builder, work, lane, _| {
                        let left = one(builder, *work, Op::WrapSub(count, lane), metadata)?;
                        let unit = int(builder, *work, 1)?;
                        let mut item = one(builder, *work, Op::WrapSub(left, unit), metadata)?;
                        if pick.is_none() {
                            let input = this.value(source);
                            in_bounds(builder, work, input, item, invalid, metadata)?;
                            item = one(builder, *work, Op::Load(input, item), metadata)?;
                        }
                        let output = this.collection_owners[made].1;
                        one(builder, *work, Op::Store(output, lane, item), metadata)?;
                        Ok(vec![])
                    },
                )?;
                let made = self.collection_owners[made].1;
                let Some(pick) = pick else {
                    return Ok(vec![made]);
                };
                args.push(made);
                pick
            }
        };
        if let (Some(reorder), &[rows, order]) = (spec.reorder, &args[..])
            && let Some(owner) = self.takes(builder, rows, &[order], self.after(index))
        {
            let call = Op::Call(reorder, args);
            let moved = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, moved[1], spec.refused, metadata)?;
            self.collection_owners[owner].1 = moved[0];
            return Ok(vec![moved[0]]);
        }
        if let Some(width) = width {
            args.push(int(builder, *block, width)?);
        }
        let sorted = Op::Call(sort, args);
        self.build(builder, block, sorted, result, spec.refused, metadata)
    }
}
