//! Emit the order of tuples, and operations on two arrays cell by cell.
use super::{
    Builder, Lowering, elementwise, from_int, guard, one,
    sequences::{Extent, guard_lanes, in_bounds},
};
use crate::composite::scalars::native_ssa::{
    comparisons::{self, Axis, Cellwise, Order, Side, Work},
    sequence::Cell,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId,
};

/// Neighbouring axes that one loop walks.
struct Walk {
    count: ValueId,
    /// What one step adds to the offset of each operand and of the result.
    /// `None` adds nothing.
    steps: [Option<ValueId>; 3],
}

impl Lowering<'_> {
    pub(super) fn order(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        spec: &Order,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let left = self.widen(builder, *block, source, &spec.shape, metadata)?;
        let right = self.widen(builder, *block, spec.rhs, &spec.shape, metadata)?;
        let zero = int(builder, *block, 0, metadata)?;
        let [below, above] = [-1, 1].map(|word| int(builder, *block, word, metadata));
        let (below, above) = (below?, above?);
        let done = builder.block(&[Type::I64], metadata.clone())?;
        // Negative, zero or positive, as for two texts.
        let mut order = zero;
        for (at, (left, right)) in left.into_iter().zip(right).enumerate() {
            let next = if builder.ty(left) == Type::TEXT {
                if at > 0 {
                    // Compare no text that cannot matter.
                    let decided = Op::Compare(Compare::Ne, order, zero);
                    let decided = one(builder, *block, decided, metadata)?;
                    let text = builder.block(&[], metadata.clone())?;
                    let edges = [Edge::new(done, [order]), Edge::new(text, [])];
                    let [yes, no] = edges;
                    let branch = Terminator::Branch(decided, yes, no);
                    builder.terminate(*block, branch, metadata.clone())?;
                    *block = text;
                }
                let (callee, invalid) = spec.text.expect("a tuple with a text");
                let call = Op::Call(callee, vec![left, right]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let bad = Op::Compare(Compare::Ne, result[1], zero);
                let bad = one(builder, *block, bad, metadata)?;
                guard(builder, block, bad, invalid, metadata)?;
                // The parts before it are equal.
                order = result[0];
                continue;
            } else {
                let less = Op::Compare(Compare::Lt, left, right);
                let less = one(builder, *block, less, metadata)?;
                let more = Op::Compare(Compare::Gt, left, right);
                let more = one(builder, *block, more, metadata)?;
                let next = one(builder, *block, Op::Select(more, above, zero), metadata)?;
                one(builder, *block, Op::Select(less, below, next), metadata)?
            };
            let decided = Op::Compare(Compare::Ne, order, zero);
            let decided = one(builder, *block, decided, metadata)?;
            order = one(builder, *block, Op::Select(decided, order, next), metadata)?;
        }
        let jump = Terminator::Jump(Edge::new(done, [order]));
        builder.terminate(*block, jump, metadata.clone())?;
        *block = done;
        let order = builder.params(done)?[0];
        let holds = Op::Compare(spec.op, order, zero);
        Ok(vec![one(builder, *block, holds, metadata)?])
    }

    pub(super) fn cellwise(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        spec: &Cellwise,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let axes = comparisons::axes(&spec.sides);
        let mut own = Vec::with_capacity(2);
        for side in &spec.sides {
            own.push(match side.cell {
                Some(_) => self.array_extents(builder, *block, side.slot, metadata)?,
                None => vec![],
            });
        }
        let unit = int(builder, *block, 1, metadata)?;
        let zero = int(builder, *block, 0, metadata)?;
        // The extents on one axis, where a missing one counts as one.
        let pair = |axis: usize| {
            [0, 1].map(|side: usize| {
                let missing = axes.len() - own[side].len();
                axis.checked_sub(missing).map_or(unit, |at| own[side][at])
            })
        };
        if let Some(site) = spec.shapes {
            let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
            let mut unfit = no;
            for (axis, _) in (axes.iter().enumerate()).filter(|(_, axis)| **axis == Axis::Unknown) {
                let [a, b] = pair(axis);
                let mut bad = one(builder, *block, Op::Compare(Compare::Ne, a, b), metadata)?;
                for extent in [a, b] {
                    let single = Op::Compare(Compare::Eq, extent, unit);
                    let single = one(builder, *block, single, metadata)?;
                    bad = one(builder, *block, Op::Select(single, no, bad), metadata)?;
                }
                let yes = one(builder, *block, Op::Const(Constant::Bool(true)), metadata)?;
                unfit = one(builder, *block, Op::Select(bad, yes, unfit), metadata)?;
            }
            let lanes = own.concat();
            guard_lanes(builder, block, unfit, site, lanes, metadata)?;
        }
        let mut extents = Vec::with_capacity(axes.len());
        for (at, axis) in axes.iter().enumerate() {
            let [a, b] = pair(at);
            extents.push(match axis {
                Axis::Both | Axis::Left => a,
                Axis::Right => b,
                Axis::Unknown => {
                    let single = Op::Compare(Compare::Eq, a, unit);
                    let single = one(builder, *block, single, metadata)?;
                    one(builder, *block, Op::Select(single, b, a), metadata)?
                }
            });
        }
        if let Some(limit) = spec.limit {
            self.check_limit(builder, block, limit, extents[0], &extents[1..], metadata)?;
        }

        // From the innermost axis outwards. The volumes of the operands and of
        // the result are within the limit, so no product here can wrap.
        let mut walks: Vec<(Axis, Walk)> = Vec::new();
        let mut strides = [unit; 3];
        for (at, &axis) in axes.iter().enumerate().rev() {
            let count = extents[at];
            let [a, b] = pair(at);
            match walks.last_mut() {
                Some((last, walk)) if *last == axis && axis != Axis::Unknown => {
                    walk.count = times(builder, *block, walk.count, count, unit, metadata)?;
                }
                _ => {
                    let mut steps = strides.map(Some);
                    match axis {
                        Axis::Both => {}
                        Axis::Left => steps[1] = None,
                        Axis::Right => steps[0] = None,
                        Axis::Unknown => {
                            for (step, extent) in steps.iter_mut().zip([a, b]) {
                                let single = Op::Compare(Compare::Eq, extent, unit);
                                let single = one(builder, *block, single, metadata)?;
                                let stride = step.expect("a stride");
                                let select = Op::Select(single, zero, stride);
                                *step = Some(one(builder, *block, select, metadata)?);
                            }
                        }
                    }
                    walks.push((axis, Walk { count, steps }));
                }
            }
            for (stride, extent) in strides.iter_mut().zip([a, b, count]) {
                *stride = times(builder, *block, *stride, extent, unit, metadata)?;
            }
        }
        let count = strides[2];
        let owner = if let Cell::Row(row) = spec.output {
            self.allocate_rows(builder, block, row, count, spec.refused, metadata)?
        } else {
            self.allocate(builder, block, spec.allocate, spec.refused, count, metadata)?
        };
        let mut single = [None; 2];
        for (at, side) in spec.sides.iter().enumerate() {
            if side.cell.is_none() {
                let own = self.value(side.slot);
                single[at] = Some(operand(builder, *block, spec, at, own, metadata)?);
            }
        }
        let walks: Vec<_> = walks.into_iter().rev().map(|(_, walk)| walk).collect();
        self.cells(
            builder, block, spec, &walks, unit, single, owner, [zero; 3], metadata,
        )?;
        let mut values = vec![self.collection_owners[owner].1];
        // A vector carries its length in the lane of its cells.
        if extents.len() > 1 {
            values.extend(extents);
        }
        Ok(values)
    }

    /// Fill the part of the result that starts at these offsets.
    #[allow(clippy::too_many_arguments)]
    fn cells(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        spec: &Cellwise,
        walks: &[Walk],
        unit: ValueId,
        single: [Option<ValueId>; 2],
        owner: usize,
        offsets: [ValueId; 3],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let Some((walk, inside)) = walks.split_first() else {
            let mut words = [offsets[0]; 2];
            for (at, side) in spec.sides.iter().enumerate() {
                words[at] = match single[at] {
                    Some(value) => value,
                    None => {
                        let own =
                            self.cell_word(builder, block, side, offsets[at], spec, metadata)?;
                        operand(builder, *block, spec, at, own, metadata)?
                    }
                };
            }
            let at = offsets[2];
            let made = match &spec.work {
                &Work::Compare(op) => {
                    let holds = Op::Compare(op, words[0], words[1]);
                    let holds = one(builder, *block, holds, metadata)?;
                    word(builder, *block, holds, metadata)?
                }
                Work::Arithmetic(each, _) => {
                    elementwise::arithmetic(builder, block, each, words, at, metadata)?
                }
            };
            if let Cell::Row(row) = spec.output {
                let output = self.collection_owners[owner].1;
                let shape = self.layouts().shape(row);
                let sites = [spec.refused, spec.invalid];
                self.write_lanes(
                    builder,
                    block,
                    output,
                    shape,
                    0,
                    at,
                    &[made],
                    sites,
                    metadata,
                )?;
                return Ok(());
            }
            return self.store(builder, block, owner, at, made, spec.invalid, metadata);
        };
        let outermost = offsets.map(|at| is_zero(builder, at));
        self.counted_loop(
            builder,
            block,
            Extent::Count(walk.count),
            vec![],
            spec.invalid,
            metadata,
            |this, builder, work, lane, _| {
                let mut next = offsets;
                for ((next, step), outermost) in next.iter_mut().zip(walk.steps).zip(outermost) {
                    let Some(step) = step else { continue };
                    let ahead = times(builder, *work, step, lane, unit, metadata)?;
                    *next = if outermost {
                        ahead
                    } else {
                        one(builder, *work, Op::WrapAdd(*next, ahead), metadata)?
                    };
                }
                this.cells(
                    builder, work, spec, inside, unit, single, owner, next, metadata,
                )?;
                Ok(vec![])
            },
        )?;
        Ok(())
    }

    /// One cell of an array as it is stored, so a Bool is zero or one.
    fn cell_word(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        side: &Side,
        at: ValueId,
        spec: &Cellwise,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let cells = self.value(side.slot);
        if let Some(Cell::Row(row)) = side.cell {
            let lanes = self.read_row(builder, block, cells, row, at, spec.invalid, metadata)?;
            return Ok(lanes[0]);
        }
        in_bounds(builder, block, cells, at, spec.invalid, metadata)?;
        one(builder, *block, Op::Load(cells, at), metadata)
    }
}

/// A value of one side as the work takes it.
fn operand(
    builder: &mut Builder<'_>,
    block: BlockId,
    spec: &Cellwise,
    side: usize,
    value: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    match &spec.work {
        Work::Compare(_) => word(builder, block, value, metadata),
        Work::Arithmetic(each, convert) if convert[side] => {
            one(builder, block, from_int(each.ty, value), metadata)
        }
        Work::Arithmetic(..) => Ok(value),
    }
}

fn is_zero(builder: &Builder<'_>, value: ValueId) -> bool {
    matches!(
        builder.definition(value),
        Some((Op::Const(Constant::I64(0)), _))
    )
}

/// `a * b`, without a step if one of them is the constant `unit`.
fn times(
    builder: &mut Builder<'_>,
    block: BlockId,
    a: ValueId,
    b: ValueId,
    unit: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    if a == unit {
        Ok(b)
    } else if b == unit {
        Ok(a)
    } else {
        one(builder, block, Op::WrapMul(a, b), metadata)
    }
}

/// A Bool as a word, and any other value as it is.
fn word(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    if builder.ty(value) != Type::BOOL {
        return Ok(value);
    }
    let zero = int(builder, block, 0, metadata)?;
    let unit = int(builder, block, 1, metadata)?;
    one(builder, block, Op::Select(value, unit, zero), metadata)
}

fn int(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}
