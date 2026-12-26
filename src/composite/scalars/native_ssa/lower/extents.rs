//! Emit the comparisons that `extents.rs` planned. They only read, and a
//! mismatch leaves like any other failure, so cleanup releases what is live.
use super::{
    Builder, Lowering, guard,
    matrices::any_differs,
    one,
    sequences::{guard_lanes, guard_pair},
};
use crate::composite::scalars::native_ssa::{
    Operation,
    extents::{Check, Extent, Part, Test},
    sequence::BUFFER,
    values,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId,
};
use std::collections::{BTreeMap, btree_map::Entry};

/// The lanes of the compared value that a comparison reads.
type Lanes = BTreeMap<usize, ValueId>;

impl Lowering<'_> {
    /// The comparisons that a step makes before its own work.
    pub(super) fn check_step(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
    ) -> Result<(), Error> {
        let steps = self.steps;
        if let Operation::Value(values::Operation::Repeat(_)) = steps[index].op {
            return Ok(());
        }
        for check in &steps[index].checks {
            let slot = check.slot.expect("a step compares slots");
            let lanes = self.values(slot).iter().copied().enumerate().collect();
            let metadata = &steps[index].metadata;
            self.compare(builder, block, check, &check.parts, &lanes, metadata)?;
            self.checked.insert(index);
        }
        Ok(())
    }

    /// The comparison that a loop makes with each state its body returns, or
    /// with what it returns to `stop`. The lanes are those of the state.
    pub(super) fn check_state(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        state: &[ValueId],
        stop: bool,
    ) -> Result<(), Error> {
        let steps = self.steps;
        for check in steps[index].checks.iter().filter(|c| c.stop == stop) {
            let lanes = state.iter().copied().enumerate().collect();
            let metadata = &steps[index].metadata;
            self.compare(builder, block, check, &check.parts, &lanes, metadata)?;
            self.checked.insert(index);
        }
        Ok(())
    }

    pub(super) fn compare(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        check: &Check,
        parts: &[Part],
        lanes: &Lanes,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        for part in parts {
            match &part.test {
                &Test::Length(extent) => {
                    let length = Op::Len(lanes[&part.lane]);
                    let length = one(builder, *block, length, metadata)?;
                    let extent = self.extent(builder, *block, extent, metadata)?;
                    let differ = Op::Compare(Compare::Ne, length, extent);
                    let differ = one(builder, *block, differ, metadata)?;
                    let differ = selected(builder, *block, part, lanes, differ, metadata)?;
                    let lengths = [length, extent];
                    guard_pair(builder, block, differ, check.mismatch, lengths, metadata)?;
                }
                Test::Shape(extents, site) => {
                    let mut words: Vec<_> = part.reads().map(|lane| lanes[&lane]).collect();
                    let mut pairs = Vec::new();
                    let mut named = Vec::new();
                    for (&word, extent) in words.iter().zip(extents) {
                        let &Some(extent) = extent else { continue };
                        let value = self.extent(builder, *block, extent, metadata)?;
                        pairs.push((word, value));
                        if !matches!(extent, Extent::Fixed(_)) {
                            named.push(value);
                        }
                    }
                    let differ = any_differs(builder, *block, &pairs, metadata)?;
                    let differ = selected(builder, *block, part, lanes, differ, metadata)?;
                    words.extend(named);
                    let site = site.expect("a comparison with a site");
                    guard_lanes(builder, block, differ, site, words, metadata)?;
                }
                // An inert collection has no items.
                Test::Items { row, parts } => {
                    let value = lanes[&part.lane];
                    self.compare_items(builder, block, check, value, *row, parts, metadata)?;
                }
            }
        }
        Ok(())
    }

    /// The word that a length has to equal.
    fn extent(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        extent: Extent,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        match extent {
            Extent::Fixed(extent) => int(builder, block, extent, metadata),
            Extent::Input { argument, lane } => {
                let input = self.params[argument][lane];
                one(builder, block, Op::Len(input), metadata)
            }
            Extent::Word { argument, lane } => Ok(self.params[argument][lane]),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compare_items(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        check: &Check,
        items: ValueId,
        row: usize,
        parts: &[Part],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let zero = int(builder, *block, 0, metadata)?;
        let unit = int(builder, *block, 1, metadata)?;
        let count = one(builder, *block, Op::Len(items), metadata)?;
        let header = builder.block(&[Type::I64], metadata.clone())?;
        let mut work = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(header, [zero])),
            metadata.clone(),
        )?;
        let at = builder.params(header)?[0];
        let more = Op::Compare(Compare::Lt, at, count);
        let more = one(builder, header, more, metadata)?;
        builder.terminate(
            header,
            Terminator::Branch(more, Edge::new(work, []), Edge::new(done, [])),
            metadata.clone(),
        )?;
        let types = self.layouts().shape(row).types();
        let mut lanes = Lanes::new();
        for part in parts {
            let tags = part.when.iter().map(|&(tag, _)| tag);
            for lane in tags.chain(part.reads()) {
                if let Entry::Vacant(entry) = lanes.entry(lane) {
                    let place = [items, at];
                    let value =
                        self.read_lane(builder, &mut work, place, &types, lane, check, metadata)?;
                    entry.insert(value);
                }
            }
        }
        self.compare(builder, &mut work, check, parts, &lanes, metadata)?;
        // The header proved at < count, so at + 1 cannot wrap.
        let next = one(builder, work, Op::WrapAdd(at, unit), metadata)?;
        builder.terminate(
            work,
            Terminator::Jump(Edge::new(header, [next])),
            metadata.clone(),
        )?;
        *block = done;
        Ok(())
    }

    /// Read a tag, or borrow a collection, from the row `at` of `items`.
    #[allow(clippy::too_many_arguments)]
    fn read_lane(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        [items, at]: [ValueId; 2],
        types: &[Type],
        lane: usize,
        check: &Check,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let access = self.access();
        let nested = access.nested.expect("rows of values have every helper");
        let callee = match types[lane] {
            Type::ROWS => nested.child,
            BUFFER => nested.span,
            _ => access.word,
        };
        let words = |ty: &Type| i64::from(matches!(ty, Type::Buffer(_))) + 1;
        let width = types.iter().map(words).sum();
        let first = types[..lane].iter().map(words).sum();
        let mut args = vec![items, at];
        for word in [lane as i64, width, first] {
            args.push(int(builder, *block, word, metadata)?);
        }
        let cell = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
        let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
        let absent = Op::Compare(Compare::Eq, cell[1], no);
        let absent = one(builder, *block, absent, metadata)?;
        guard(builder, block, absent, check.invalid, metadata)?;
        Ok(cell[0])
    }
}

/// Whether a comparison failed in a case that is selected. The lanes of any
/// other are inert.
fn selected(
    builder: &mut Builder<'_>,
    block: BlockId,
    part: &Part,
    lanes: &Lanes,
    mut differ: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    for &(tag, case) in &part.when {
        let case = int(builder, block, case as i64, metadata)?;
        let selected = Op::Compare(Compare::Eq, lanes[&tag], case);
        let selected = one(builder, block, selected, metadata)?;
        let no = one(builder, block, Op::Const(Constant::Bool(false)), metadata)?;
        differ = one(builder, block, Op::Select(selected, differ, no), metadata)?;
    }
    Ok(differ)
}

fn int(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}
