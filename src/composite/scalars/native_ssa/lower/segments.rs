//! Loops that start again from the seed at each offset.
use super::{
    Builder, Lowering, guard, one,
    sequences::{Extent, in_bounds},
};
use crate::composite::scalars::{
    native_ssa::{
        aggregate::{Case, Emit},
        sequence::Cell,
        values::{BadOffset, Repeat, Segments},
    },
    patterns::SumCase,
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Metadata, Op, SiteId, ValueId};

impl<'a> Lowering<'a> {
    pub(super) fn repeat_segments(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: &Repeat<'a>,
        segments: Segments,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let (cell, _) = spec.items.expect("segments have items");
        let items = self.item_count(builder, *block, source, cell, metadata)?;
        let [zero, unit] = [0, 1].map(|value| Op::Const(Constant::I64(value)));
        let zero = one(builder, *block, zero, metadata)?;
        let unit = one(builder, *block, unit, metadata)?;
        let slot = segments.offsets;
        let [bad, last] = self.bad_offset(builder, block, slot, items, spec.invalid, metadata)?;
        let offsets = self.value(slot);
        let count = one(builder, *block, Op::Len(offsets), metadata)?;
        for wrong in [
            Op::Compare(Compare::Eq, count, zero),
            Op::Compare(Compare::Ge, bad, zero),
            Op::Compare(Compare::Ne, last, items),
        ] {
            let wrong = one(builder, *block, wrong, metadata)?;
            guard(builder, block, wrong, segments.wrong, metadata)?;
        }
        // There is at least one offset.
        let count = one(builder, *block, Op::WrapSub(count, unit), metadata)?;
        let storage = spec.output.expect("segments have an output");
        let length = if segments.reduce { count } else { items };
        let owner = self.allocate_items(builder, block, storage, length, metadata)?;
        self.counted_loop(
            builder,
            block,
            Extent::Count(count),
            vec![zero],
            spec.invalid,
            metadata,
            |this, builder, work, lane, state| {
                // The loop header proved that another offset follows.
                let next = one(builder, *work, Op::WrapAdd(lane, unit), metadata)?;
                let offsets = this.value(slot);
                in_bounds(builder, work, offsets, next, spec.invalid, metadata)?;
                let end = one(builder, *work, Op::Load(offsets, next), metadata)?;
                let segment = Some((state[0], end));
                let scanned = (!segments.reduce).then_some((storage, owner));
                let last = this.cycle(builder, work, index, spec, segment, scanned, metadata)?;
                if segments.reduce {
                    let (state, _) = spec.state.expect("segments have a state");
                    let shape = this.shape(state);
                    let sites = [storage.2, spec.invalid];
                    let to = (owner, storage.0);
                    this.store_state(builder, work, to, lane, shape, &last, sites, metadata)?;
                }
                Ok(vec![end])
            },
        )?;
        Ok(vec![self.collection_owners[owner].1])
    }

    /// The index of the first offset that is out of order or outside the
    /// items, or -1, and the last offset, which is 0 if there is none.
    fn bad_offset(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        offsets: usize,
        items: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<[ValueId; 2], Error> {
        let zero = one(builder, *block, Op::Const(Constant::I64(0)), metadata)?;
        let none = one(builder, *block, Op::Const(Constant::I64(-1)), metadata)?;
        let found = self.counted_loop(
            builder,
            block,
            Extent::Items(offsets, Cell::Int),
            // The first offset has to be 0, so 0 is its upper limit as well.
            vec![none, zero, zero],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                let (mut bad, previous, limit) = (state[0], state[1], state[2]);
                let mut emit = Emit {
                    builder,
                    block: *work,
                    metadata,
                };
                let at = emit.one(Op::Load(this.value(offsets), lane))?;
                for wrong in [
                    Op::Compare(Compare::Lt, at, previous),
                    Op::Compare(Compare::Gt, at, limit),
                ] {
                    let wrong = emit.one(wrong)?;
                    let first = emit.one(Op::Compare(Compare::Lt, bad, zero))?;
                    let here = emit.one(Op::Select(first, lane, bad))?;
                    bad = emit.one(Op::Select(wrong, here, bad))?;
                }
                Ok(vec![bad, at, items])
            },
        )?;
        Ok([found[0], found[1]])
    }

    pub(super) fn bad_segment_offset(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: BadOffset,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let items = self.item_count(builder, *block, source, spec.cell, metadata)?;
        let slot = spec.offsets;
        let [bad, _] = self.bad_offset(builder, block, slot, items, spec.invalid, metadata)?;
        let shape = &self.steps[index].shape;
        let [some, none] = [SumCase::Some, SumCase::None].map(Case::Sum);
        let [some, none] = [some, none].map(|case| shape.alternative(&case));
        let mut emit = Emit {
            builder,
            block: *block,
            metadata,
        };
        let [yes, no] = [some.0, none.0].map(|tag| Op::Const(Constant::I64(tag as i64)));
        let (yes, no) = (emit.one(yes)?, emit.one(no)?);
        let zero = emit.one(Op::Const(Constant::I64(0)))?;
        let absent = emit.one(Op::Compare(Compare::Lt, bad, zero))?;
        let tag = emit.one(Op::Select(absent, no, yes))?;
        let mut values = vec![tag; shape.width()];
        values[some.2.start] = emit.one(Op::Select(absent, zero, bad))?;
        Ok(values)
    }
}
