//! Loop nests over canonical buffers whose shapes arrive as extents. Kernels
//! derive strides here and check every buffer length against them; the
//! launcher supplies no strides or offsets.
use super::*;

/// One loop, with the step each tracked offset takes per iteration.
pub(super) struct Axis {
    pub(super) extent: ValueId,
    pub(super) steps: Vec<Option<ValueId>>,
}

/// A read-only operand. Rank-zero slots cross the private ABI as scalars.
#[derive(Clone, Copy)]
pub(super) enum Cells {
    Scalar(ValueId),
    Buffer(ValueId),
}

type State = Option<ValueId>;
type Body<'a, B> = dyn FnMut(&mut B, &[ValueId], State) -> Result<State, Error> + 'a;

impl LoopBuilder<'_, '_> {
    pub(super) fn number(&mut self, element: Scalar, value: f64) -> Result<ValueId, Error> {
        self.one(Op::Const(match element {
            Scalar::F32 => Constant::F32((value as f32).to_bits()),
            Scalar::F64 => Constant::F64(value.to_bits()),
            _ => unreachable!("floating kernel"),
        }))
    }

    /// Checked arithmetic whose reference diagnostic names no position.
    pub(super) fn calc(
        &mut self,
        op: Math,
        lhs: ValueId,
        rhs: ValueId,
        site: SiteId,
    ) -> Result<ValueId, Error> {
        self.flagged(Op::Checked(op, lhs, rhs), site)
    }

    pub(super) fn flagged(&mut self, op: Op, site: SiteId) -> Result<ValueId, Error> {
        let results = self.b.emit(self.current, op, self.metadata.clone())?;
        self.guard(results[1], site, None)?;
        Ok(results[0])
    }

    /// Row-major strides of `extents`, requiring each buffer to hold exactly
    /// that many cells.
    pub(super) fn strides(
        &mut self,
        extents: &[ValueId],
        buffers: impl IntoIterator<Item = ValueId>,
    ) -> Result<Vec<ValueId>, Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.int(0)?;
        let mut stride = self.int(1)?;
        let mut strides = Vec::with_capacity(extents.len());
        for &extent in extents.iter().rev() {
            let negative = self.one(Op::Compare(Compare::Lt, extent, zero))?;
            self.guard(negative, bounds, None)?;
            strides.push(stride);
            stride = self.calc(Math::Mul, stride, extent, bounds)?;
        }
        strides.reverse();
        for buffer in buffers {
            self.exact_len(buffer, stride)?;
        }
        Ok(strides)
    }

    /// Require two extents to agree.
    pub(super) fn same_extent(&mut self, left: ValueId, right: ValueId) -> Result<(), Error> {
        if left == right {
            return Ok(());
        }
        let differs = self.one(Op::Compare(Compare::Ne, left, right))?;
        self.guard(differs, self.sites.bounds.unwrap(), None)
    }

    /// Guards that let the storage verifier admit accesses at `index`.
    fn prove(&mut self, buffer: ValueId, index: ValueId) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.int(0)?;
        let negative = self.one(Op::Compare(Compare::Lt, index, zero))?;
        self.guard(negative, bounds, None)?;
        let len = self.one(Op::Len(buffer))?;
        let outside = self.one(Op::Compare(Compare::Ge, index, len))?;
        self.guard(outside, bounds, None)
    }

    pub(super) fn get(&mut self, buffer: ValueId, index: ValueId) -> Result<ValueId, Error> {
        self.prove(buffer, index)?;
        // The guards above already cover the load's own failure flag.
        self.one(Op::Load(buffer, index))
    }

    pub(super) fn put(
        &mut self,
        buffer: ValueId,
        index: ValueId,
        value: ValueId,
    ) -> Result<(), Error> {
        self.prove(buffer, index)?;
        self.one(Op::Store(buffer, index, value)).map(drop)
    }

    pub(super) fn read(&mut self, cells: Cells, index: ValueId) -> Result<ValueId, Error> {
        match cells {
            Cells::Scalar(value) => Ok(value),
            Cells::Buffer(buffer) => self.get(buffer, index),
        }
    }

    /// Add one contribution to an adjoint cell, as `Adjoints::add` does.
    pub(super) fn accumulate(
        &mut self,
        adjoint: ValueId,
        index: ValueId,
        value: ValueId,
    ) -> Result<(), Error> {
        self.prove(adjoint, index)?;
        let old = self.one(Op::Load(adjoint, index))?;
        let new = self.calc(Math::Add, old, value, self.sites.arithmetic.unwrap())?;
        self.one(Op::Store(adjoint, index, new)).map(drop)
    }

    /// `base + index * step`. Each loop index is below an extent whose
    /// product was checked against a buffer length, so neither can wrap.
    pub(super) fn offset(
        &mut self,
        base: ValueId,
        index: ValueId,
        step: ValueId,
    ) -> Result<ValueId, Error> {
        let distance = self.one(Op::WrapMul(index, step))?;
        self.one(Op::WrapAdd(base, distance))
    }

    /// Visit `axes` in row-major order, threading an optional state.
    pub(super) fn nest(
        &mut self,
        axes: &[Axis],
        offsets: &[ValueId],
        state: Option<(Type, ValueId)>,
        body: &mut Body<'_, Self>,
    ) -> Result<State, Error> {
        let Some((axis, rest)) = axes.split_first() else {
            return body(self, offsets, state.map(|(_, value)| value));
        };
        self.fold(axis.extent, state, |b, index, carry| {
            let mut next = offsets.to_vec();
            for (offset, step) in next.iter_mut().zip(&axis.steps) {
                if let Some(step) = *step {
                    *offset = b.offset(*offset, index, step)?;
                }
            }
            let state = state.map(|(ty, _)| (ty, carry.unwrap()));
            b.nest(rest, &next, state, body)
        })
    }

    /// `nest` without a carried state.
    pub(super) fn each(
        &mut self,
        axes: &[Axis],
        offsets: &[ValueId],
        mut body: impl FnMut(&mut Self, &[ValueId]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.nest(axes, offsets, None, &mut |b, at, _| {
            body(b, at).map(|()| None)
        })
        .map(drop)
    }

    /// Fold `count` iterations from `start` with a state of type `ty`.
    pub(super) fn total(
        &mut self,
        count: ValueId,
        ty: Type,
        start: ValueId,
        body: impl FnOnce(&mut Self, ValueId, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let result = self.fold(count, Some((ty, start)), |b, index, state| {
            body(b, index, state.unwrap()).map(Some)
        })?;
        Ok(result.unwrap())
    }

    /// Evaluate only the selected arm.
    pub(super) fn choose(
        &mut self,
        condition: ValueId,
        ty: Type,
        yes: impl FnOnce(&mut Self) -> Result<ValueId, Error>,
        no: impl FnOnce(&mut Self) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let [taken, other] = [self.block(&[])?, self.block(&[])?];
        let join = self.block(&[ty])?;
        self.end(Terminator::Branch(
            condition,
            Edge::new(taken, []),
            Edge::new(other, []),
        ))?;
        self.current = taken;
        let value = yes(self)?;
        self.end(Terminator::Jump(Edge::new(join, [value])))?;
        self.current = other;
        let value = no(self)?;
        self.end(Terminator::Jump(Edge::new(join, [value])))?;
        self.current = join;
        Ok(self.b.params(join)?[0])
    }

    /// The reference `softmax` over `count >= 1` binary64 cells, written to
    /// `(buffer, base, step)`. That may be the buffer `read` observes: a cell
    /// is read before it is replaced and never again.
    pub(super) fn softmax_lane(
        &mut self,
        count: ValueId,
        (out, base, step): (ValueId, ValueId, ValueId),
        read: impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.number(Scalar::F64, 0.)?;
        let max = self.largest(Scalar::F64, count, &read)?;
        let floor = self.number(Scalar::F64, -746.)?;
        let nonnegative = self.one(Op::Compare(Compare::Ge, max, zero))?;
        let sum = self.total(count, Type::F64, zero, |b, i, sum| {
            let x = read(b, i)?;
            let low = b.one(Op::Compare(Compare::Lt, x, floor))?;
            let flush = b.one(Op::Select(low, nonnegative, low))?;
            // Nothing below can overflow; `bounds` marks impossible failures.
            let weight = b.choose(
                flush,
                Type::F64,
                |_| Ok(zero),
                |b| {
                    let difference = b.calc(Math::Sub, x, max, bounds)?;
                    b.flagged(Op::CheckedExp(difference), bounds)
                },
            )?;
            let at = b.offset(base, i, step)?;
            b.put(out, at, weight)?;
            b.calc(Math::Add, sum, weight, bounds)
        })?;
        self.shares(count, (out, base, step), sum)
    }

    /// A count as a cell of the kernel's floating type.
    pub(super) fn cells(&mut self, element: Scalar, count: ValueId) -> Result<ValueId, Error> {
        self.one(match element {
            Scalar::F32 => Op::I64ToF32(count),
            _ => Op::I64ToF64(count),
        })
    }

    /// The reference `layer32` over `count >= 1` binary32 cells, returning the
    /// reciprocal standard deviation. The reference checks only the sum of
    /// squares, which every non-finite step before it makes non-finite too, so
    /// each step can fail at `site`. Nothing after it can overflow.
    pub(super) fn layer_lane32(
        &mut self,
        count: ValueId,
        (out, base, step): (ValueId, ValueId, ValueId),
        site: SiteId,
        read: impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let origin = self.int(0)?;
        let zero = self.number(Scalar::F32, 0.)?;
        let first = read(self, origin)?;
        let sum = self.total(count, Type::F32, zero, |b, i, sum| {
            let x = read(b, i)?;
            let x = b.calc(Math::Sub, x, first, site)?;
            let at = b.offset(base, i, step)?;
            b.put(out, at, x)?;
            b.calc(Math::Add, sum, x, site)
        })?;
        let cells = self.cells(Scalar::F32, count)?;
        let mean = self.calc(Math::Div, sum, cells, bounds)?;
        let squares = self.total(count, Type::F32, zero, |b, i, sum| {
            let at = b.offset(base, i, step)?;
            let x = b.get(out, at)?;
            let x = b.calc(Math::Sub, x, mean, site)?;
            b.put(out, at, x)?;
            let square = b.calc(Math::Mul, x, x, site)?;
            b.calc(Math::Add, sum, square, site)
        })?;
        let variance = self.calc(Math::Div, squares, cells, bounds)?;
        let least = self.number(Scalar::F32, 1e-5)?;
        let padded = self.calc(Math::Add, variance, least, bounds)?;
        let deviation = self.flagged(Op::CheckedSqrt(padded), bounds)?;
        let one = self.number(Scalar::F32, 1.)?;
        let inverse = self.calc(Math::Div, one, deviation, bounds)?;
        self.fold(count, None, |b, i, _| {
            let at = b.offset(base, i, step)?;
            let x = b.get(out, at)?;
            let x = b.calc(Math::Mul, x, inverse, bounds)?;
            b.put(out, at, x).map(|()| None)
        })?;
        Ok(inverse)
    }

    /// The largest of `count >= 1` cells. The sign of a zero cannot change any
    /// `exp(x - max)`.
    pub(super) fn largest(
        &mut self,
        element: Scalar,
        count: ValueId,
        read: &impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let origin = self.int(0)?;
        let first = read(self, origin)?;
        self.total(count, Type::Scalar(element), first, |b, i, max| {
            let x = read(b, i)?;
            let greater = b.one(Op::Compare(Compare::Gt, x, max))?;
            b.one(Op::Select(greater, x, max))
        })
    }

    /// `exp(x - max)` in binary32. The difference can overflow to negative
    /// infinity, which the reference accepts: its exponential is zero.
    pub(super) fn weight32(&mut self, x: ValueId, max: ValueId) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let difference = Op::Checked(Math::Sub, x, max);
        let difference = self
            .b
            .emit(self.current, difference, self.metadata.clone())?;
        let weight = self.flagged(Op::CheckedExp(difference[0]), bounds)?;
        let zero = self.number(Scalar::F32, 0.)?;
        self.one(Op::Select(difference[1], zero, weight))
    }

    /// The reference `probabilities` over `count >= 1` binary32 cells, written
    /// like `softmax_lane`. Unlike there, no weight is skipped. Nothing can
    /// overflow: the weights are at most 1, and the largest is 1.
    pub(super) fn softmax_lane32(
        &mut self,
        count: ValueId,
        (out, base, step): (ValueId, ValueId, ValueId),
        read: impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.number(Scalar::F32, 0.)?;
        let max = self.largest(Scalar::F32, count, &read)?;
        let sum = self.total(count, Type::F32, zero, |b, i, sum| {
            let x = read(b, i)?;
            let weight = b.weight32(x, max)?;
            let at = b.offset(base, i, step)?;
            b.put(out, at, weight)?;
            b.calc(Math::Add, sum, weight, bounds)
        })?;
        self.shares(count, (out, base, step), sum)
    }

    /// Divide the weights in a lane by their sum.
    fn shares(
        &mut self,
        count: ValueId,
        (out, base, step): (ValueId, ValueId, ValueId),
        sum: ValueId,
    ) -> Result<(), Error> {
        let bounds = self.sites.bounds.unwrap();
        self.fold(count, None, |b, i, _| {
            let at = b.offset(base, i, step)?;
            let weight = b.get(out, at)?;
            let share = b.calc(Math::Div, weight, sum, bounds)?;
            b.put(out, at, share).map(|()| None)
        })
        .map(drop)
    }

    /// The token ID in cell `at`, below `limit`, or a failure at `site`.
    pub(super) fn token(
        &mut self,
        ids: Cells,
        at: ValueId,
        limit: ValueId,
        site: SiteId,
    ) -> Result<ValueId, Error> {
        let value = self.read(ids, at)?;
        let id = self.flagged(Op::CheckedFloatToI64(value), site)?;
        let zero = self.int(0)?;
        let negative = self.one(Op::Compare(Compare::Lt, id, zero))?;
        self.guard(negative, site, None)?;
        let large = self.one(Op::Compare(Compare::Ge, id, limit))?;
        self.guard(large, site, None)?;
        Ok(id)
    }

    /// The reference `layer_norm` over `count >= 1` binary64 cells, returning
    /// the reciprocal standard deviation that the reverse pass needs.
    pub(super) fn layer_lane(
        &mut self,
        count: ValueId,
        (out, base, step): (ValueId, ValueId, ValueId),
        read: impl Fn(&mut Self, ValueId) -> Result<ValueId, Error>,
    ) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let origin = self.int(0)?;
        let zero = self.number(Scalar::F64, 0.)?;
        let one = self.number(Scalar::F64, 1.)?;
        let deviation = 1e-5f64.sqrt();
        let first = read(self, origin)?;
        let yes = self.one(Op::Const(Constant::Bool(true)))?;
        let constant = self.total(count, Type::BOOL, yes, |b, i, same| {
            let x = read(b, i)?;
            let equal = b.one(Op::Compare(Compare::Eq, x, first))?;
            b.one(Op::Select(same, equal, same))
        })?;
        self.choose(
            constant,
            Type::F64,
            |b| {
                b.fold(count, None, |b, i, _| {
                    let at = b.offset(base, i, step)?;
                    b.put(out, at, zero).map(|()| None)
                })?;
                b.number(Scalar::F64, 1. / deviation)
            },
            |b| {
                // Zeros count by their sign bit, as in the reference.
                let sign = b.one(Op::SignBit(first))?;
                let aligned = b.total(count, Type::BOOL, yes, |b, i, same| {
                    let x = read(b, i)?;
                    let other = b.one(Op::SignBit(x))?;
                    let equal = b.one(Op::Compare(Compare::Eq, other, sign))?;
                    b.one(Op::Select(same, equal, same))
                })?;
                // Subtracting +0 leaves every cell, including -0, unchanged.
                let shift = b.one(Op::Select(aligned, first, zero))?;
                let scale = b.total(count, Type::F64, one, |b, i, scale| {
                    let x = read(b, i)?;
                    let x = b.calc(Math::Sub, x, shift, bounds)?;
                    let at = b.offset(base, i, step)?;
                    b.put(out, at, x)?;
                    let negated = b.calc(Math::Sub, zero, x, bounds)?;
                    let negative = b.one(Op::Compare(Compare::Lt, x, zero))?;
                    let size = b.one(Op::Select(negative, negated, x))?;
                    let greater = b.one(Op::Compare(Compare::Gt, size, scale))?;
                    b.one(Op::Select(greater, size, scale))
                })?;
                let cells = b.one(Op::I64ToF64(count))?;
                // `Iterator::sum` may start at -0. Some cell is nonzero
                // here, so the start cannot reach the mean.
                let sum = b.total(count, Type::F64, zero, |b, i, sum| {
                    let at = b.offset(base, i, step)?;
                    let x = b.get(out, at)?;
                    let x = b.calc(Math::Div, x, scale, bounds)?;
                    b.calc(Math::Add, sum, x, bounds)
                })?;
                let mean = b.calc(Math::Div, sum, cells, bounds)?;
                let squares = b.total(count, Type::F64, zero, |b, i, sum| {
                    let at = b.offset(base, i, step)?;
                    let x = b.get(out, at)?;
                    let x = b.calc(Math::Div, x, scale, bounds)?;
                    let x = b.calc(Math::Sub, x, mean, bounds)?;
                    b.put(out, at, x)?;
                    let square = b.calc(Math::Mul, x, x, bounds)?;
                    b.calc(Math::Add, sum, square, bounds)
                })?;
                let variance = b.calc(Math::Div, squares, cells, bounds)?;
                let spread = b.flagged(Op::CheckedSqrt(variance), bounds)?;
                let deviation = b.number(Scalar::F64, deviation)?;
                let least = b.calc(Math::Div, deviation, scale, bounds)?;
                let denominator = b.flagged(Op::CheckedHypot(spread, least), bounds)?;
                b.fold(count, None, |b, i, _| {
                    let at = b.offset(base, i, step)?;
                    let x = b.get(out, at)?;
                    let x = b.calc(Math::Div, x, denominator, bounds)?;
                    b.put(out, at, x).map(|()| None)
                })?;
                let inverse = b.calc(Math::Div, one, scale, bounds)?;
                b.calc(Math::Div, inverse, denominator, bounds)
            },
        )
    }
}
