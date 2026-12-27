//! Emit elementwise arithmetic as one loop over the items.
use super::{
    Builder, Lowering, from_int, guard, guard_u8, guard_with_lane, one,
    sequences::{Extent, guard_pair},
};
use crate::composite::scalars::native_ssa::{
    elementwise::{self, Arithmetic, Elementwise, Operand},
    sequence::Cell,
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Metadata, Op, Type, ValueId, ratio};

/// The result for one pair of items, which are number `lane` in the result.
pub(super) fn arithmetic(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    each: &Arithmetic,
    [left, right]: [ValueId; 2],
    lane: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    if let Some(site) = each.divide_by_zero {
        let zero = Op::Const(match each.ty {
            _ if each.quotient.is_some() => Constant::I64(0),
            Type::I64 => Constant::I64(0),
            Type::F32 => Constant::F32(0),
            _ => Constant::F64(0),
        });
        let zero = one(builder, *block, zero, metadata)?;
        let bad = Op::Compare(Compare::Eq, right, zero);
        let bad = one(builder, *block, bad, metadata)?;
        guard_with_lane(builder, block, bad, site, Some(lane), metadata)?;
    }
    let next = if let Some(small) = each.quotient {
        ratio::quotient(builder, block, [left, right], small, metadata)?
    } else {
        let next = Op::Checked(each.op, left, right);
        let next = builder.emit(*block, next, metadata.clone())?;
        guard_with_lane(builder, block, next[1], each.failure, Some(lane), metadata)?;
        next[0]
    };
    if each.narrow {
        guard_u8(builder, block, next, each.failure, Some(lane), metadata)?;
    }
    Ok(next)
}

impl Lowering<'_> {
    pub(super) fn elementwise(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        spec: Elementwise,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let mut counts = Vec::new();
        for operand in spec.operands {
            if let Operand::Items(slot, cell, _) = operand {
                counts.push((slot, cell));
            }
        }
        let (slot, cell) = counts[0];
        let count = self.item_count(builder, *block, slot, cell, metadata)?;
        if let Some(compare) = spec.lengths {
            let (slot, cell) = counts[1];
            let other = self.item_count(builder, *block, slot, cell, metadata)?;
            let differ = Op::Compare(Compare::Ne, count, other);
            let differ = one(builder, *block, differ, metadata)?;
            match compare {
                elementwise::Compare::Program(site) => {
                    guard_pair(builder, block, differ, site, [count, other], metadata)?;
                }
                elementwise::Compare::Compiler(site) => {
                    guard(builder, block, differ, site, metadata)?;
                }
            }
        }
        let mut scalars = [None; 2];
        for (scalar, operand) in scalars.iter_mut().zip(spec.operands) {
            if let Operand::Scalar(slot, convert) = operand {
                let value = self.value(slot);
                *scalar = Some(if convert {
                    one(builder, *block, from_int(spec.each.ty, value), metadata)?
                } else {
                    value
                });
            }
        }
        let owner = if let Cell::Row(row) = spec.output {
            self.allocate_rows(builder, block, row, count, spec.refused, metadata)?
        } else {
            self.allocate(builder, block, spec.allocate, spec.refused, count, metadata)?
        };
        self.counted_loop(
            builder,
            block,
            Extent::Items(slot, cell),
            vec![],
            spec.invalid,
            metadata,
            |this, builder, work, lane, _| {
                let mut args = Vec::with_capacity(2);
                for (operand, scalar) in spec.operands.into_iter().zip(scalars) {
                    let (value, convert) = match operand {
                        Operand::Items(slot, cell, convert) => (
                            this.number(builder, work, slot, cell, lane, spec.invalid, metadata)?,
                            convert,
                        ),
                        Operand::Scalar(slot, convert) => (this.value(slot), convert),
                    };
                    args.push(match scalar {
                        Some(converted) => converted,
                        None if convert => {
                            one(builder, *work, from_int(spec.each.ty, value), metadata)?
                        }
                        None => value,
                    });
                }
                let next = arithmetic(
                    builder,
                    work,
                    &spec.each,
                    [args[0], args[1]],
                    lane,
                    metadata,
                )?;
                let output = this.collection_owners[owner].1;
                if let Cell::Row(row) = spec.output {
                    let shape = this.layouts().shape(row);
                    let sites = [spec.refused, spec.invalid];
                    this.write_lanes(
                        builder,
                        work,
                        output,
                        shape,
                        0,
                        lane,
                        &[next],
                        sites,
                        metadata,
                    )?;
                } else {
                    let len = one(builder, *work, Op::Len(output), metadata)?;
                    let outside = Op::Compare(Compare::Ge, lane, len);
                    let outside = one(builder, *work, outside, metadata)?;
                    guard(builder, work, outside, spec.invalid, metadata)?;
                    one(builder, *work, Op::Store(output, lane, next), metadata)?;
                }
                Ok(vec![])
            },
        )?;
        Ok(vec![self.collection_owners[owner].1])
    }

    /// Item `lane` of a sequence of numbers. The loop header proved that the
    /// first sequence has it, and equal lengths that the second one does.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn number(
        &mut self,
        builder: &mut Builder<'_>,
        work: &mut BlockId,
        slot: usize,
        cell: Cell,
        lane: ValueId,
        invalid: crate::native_ssa::SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let input = self.value(slot);
        if let Cell::Row(row) = cell {
            return Ok(self.read_row(builder, work, input, row, lane, invalid, metadata)?[0]);
        }
        let len = one(builder, *work, Op::Len(input), metadata)?;
        let outside = Op::Compare(Compare::Ge, lane, len);
        let outside = one(builder, *work, outside, metadata)?;
        guard(builder, work, outside, invalid, metadata)?;
        one(builder, *work, Op::Load(input, lane), metadata)
    }
}
