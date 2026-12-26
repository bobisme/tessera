//! Emit arrays of rank two to eight. `native_ssa/matrices.rs` states what the
//! lanes hold and why the offsets here cannot overflow.
use super::{
    Builder, Lowering, guard, guard_with_lane, one,
    sequences::{Extent, guard_lanes},
};
use crate::composite::scalars::native_ssa::matrices::{
    LIMIT, Level, Limit, List, Literal, Operation, Row, Stack, Store,
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Metadata, Op, SiteId, Type, ValueId};

impl Lowering<'_> {
    pub(super) fn matrix(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        op: &Operation<'_>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        match op {
            Operation::Length => Ok(vec![self.values(source)[1]]),
            &Operation::Index {
                offset,
                bounds,
                row,
            } => {
                let at = self.value(offset);
                let rows = self.values(source)[1];
                let zero = int(builder, *block, 0, metadata)?;
                for (cmp, bound) in [(Compare::Lt, zero), (Compare::Ge, rows)] {
                    let bad = one(builder, *block, Op::Compare(cmp, at, bound), metadata)?;
                    guard_with_lane(builder, block, bad, bounds, Some(at), metadata)?;
                }
                self.matrix_row(builder, block, source, at, row, metadata)
            }
            Operation::Literal(spec) => self.matrix_literal(builder, block, spec, metadata),
            Operation::Stack(spec) => self.stack(builder, block, source, spec, metadata),
            Operation::List(spec) => self.list_rows(builder, block, source, spec, metadata),
        }
    }

    fn list_rows(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        spec: &List,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let extents = self.values(source)[1..].to_vec();
        if let Some((declared, site)) = &spec.declared {
            let mut pairs = Vec::new();
            for (&extent, fixed) in extents[1..].iter().zip(declared) {
                if let &Some(fixed) = fixed {
                    pairs.push((extent, int(builder, *block, fixed, metadata)?));
                }
            }
            let differ = any_differs(builder, *block, &pairs, metadata)?;
            // Without a row there is nothing to compare.
            let zero = int(builder, *block, 0, metadata)?;
            let rows = Op::Compare(Compare::Gt, extents[0], zero);
            let rows = one(builder, *block, rows, metadata)?;
            let no = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
            let differ = one(builder, *block, Op::Select(rows, differ, no), metadata)?;
            guard_lanes(
                builder,
                block,
                differ,
                *site,
                extents[1..].to_vec(),
                metadata,
            )?;
        }
        let List { row, item, .. } = *spec;
        let owner = self.allocate_rows(builder, block, item, extents[0], row.refused, metadata)?;
        self.counted_loop(
            builder,
            block,
            Extent::Owner(owner),
            vec![],
            row.invalid,
            metadata,
            |this, builder, work, lane, _| {
                let values = this.matrix_row(builder, work, source, lane, row, metadata)?;
                let output = this.collection_owners[owner].1;
                let shape = this.layouts().shape(item);
                let sites = [row.refused, row.invalid];
                this.write_lanes(
                    builder, work, output, shape, 0, lane, &values, sites, metadata,
                )?;
                Ok(vec![])
            },
        )?;
        Ok(vec![self.collection_owners[owner].1])
    }

    /// A copy of row `at`, which exists.
    pub(super) fn matrix_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        at: ValueId,
        row: Row,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let Row {
            store,
            refused,
            invalid,
        } = row;
        let (cells, extents) = self.values(source).split_first().expect("a matrix");
        let (cells, extents) = (*cells, extents.to_vec());
        let mut count = extents[1];
        for &extent in &extents[2..] {
            count = one(builder, *block, Op::WrapMul(count, extent), metadata)?;
        }
        let start = one(builder, *block, Op::WrapMul(at, count), metadata)?;
        let row = match store {
            Store::Words(allocate) => {
                let allocation = (allocate, refused);
                self.copy_range(
                    builder, block, source, start, count, allocation, invalid, metadata,
                )?
            }
            Store::Rows { slice, .. } => {
                let end = one(builder, *block, Op::WrapAdd(start, count), metadata)?;
                let call = Op::Call(slice, vec![cells, start, end]);
                self.build(builder, block, call, Type::ROWS, refused, metadata)?[0]
            }
        };
        let mut values = vec![row];
        // A vector carries its length in the lane of its cells.
        if extents.len() > 2 {
            values.extend(&extents[1..]);
        }
        Ok(values)
    }

    fn stack(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        spec: &Stack,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let items = self.value(source);
        let extents =
            self.stack_extents(builder, block, items, &spec.levels, spec.invalid, metadata)?;
        let Some(store) = spec.store else {
            return Ok(vec![items]);
        };
        let zero = int(builder, *block, 0, metadata)?;
        let owner = match store {
            Store::Words(allocate) => {
                let mut words = extents[0];
                for &extent in &extents[1..] {
                    words = one(builder, *block, Op::WrapMul(words, extent), metadata)?;
                }
                self.allocate(builder, block, allocate, spec.refused, words, metadata)?
            }
            Store::Rows { item, .. } => {
                self.allocate_rows(builder, block, item, zero, spec.refused, metadata)?
            }
        };
        self.stack_cells(
            builder,
            block,
            items,
            &spec.levels,
            spec,
            owner,
            zero,
            metadata,
        )?;
        let mut values = vec![self.collection_owners[owner].1];
        // A vector carries its length in the lane of its cells.
        if extents.len() > 1 {
            values.extend(extents);
        }
        Ok(values)
    }

    /// Measure and compare the items of a level, each before the next, then
    /// the level itself. Return its extents.
    fn stack_extents(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        items: ValueId,
        levels: &[Level],
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let (level, inside) = levels.split_first().expect("a level");
        let zero = int(builder, *block, 0, metadata)?;
        let count = one(builder, *block, Op::Len(items), metadata)?;
        let empty = level.empty.iter();
        let mut inner = empty
            .map(|&extent| int(builder, *block, extent, metadata))
            .collect::<Result<Vec<_>, _>>()?;
        if let (Some(row), Some(ragged)) = (level.row, level.ragged) {
            inner = self.counted_loop(
                builder,
                block,
                Extent::Value(items),
                inner,
                invalid,
                metadata,
                |this, builder, work, at, first| {
                    let lanes = this.read_row(builder, work, items, row, at, invalid, metadata)?;
                    let actual = match (inside, &*lanes) {
                        ([], &[cells]) => vec![one(builder, *work, Op::Len(cells), metadata)?],
                        ([], lanes) => lanes[1..].to_vec(),
                        (inside, lanes) => {
                            this.stack_extents(builder, work, lanes[0], inside, invalid, metadata)?
                        }
                    };
                    let is_first =
                        one(builder, *work, Op::Compare(Compare::Eq, at, zero), metadata)?;
                    let mut expected = Vec::with_capacity(actual.len());
                    for (&actual, &first) in actual.iter().zip(first) {
                        let value = Op::Select(is_first, actual, first);
                        expected.push(one(builder, *work, value, metadata)?);
                    }
                    let pairs: Vec<_> = actual
                        .iter()
                        .copied()
                        .zip(expected.iter().copied())
                        .collect();
                    let differ = any_differs(builder, *work, &pairs, metadata)?;
                    let unit = int(builder, *work, 1, metadata)?;
                    // The header proved at < count, so at + 1 cannot wrap.
                    let mut lanes = vec![one(builder, *work, Op::WrapAdd(at, unit), metadata)?];
                    lanes.extend(actual);
                    lanes.extend(&expected);
                    guard_lanes(builder, work, differ, ragged, lanes, metadata)?;
                    Ok(expected)
                },
            )?;
        }
        if let Some(unknown) = level.unknown {
            let empty = Op::Compare(Compare::Eq, count, zero);
            let empty = one(builder, *block, empty, metadata)?;
            guard(builder, block, empty, unknown, metadata)?;
        }
        let mut extents = vec![count];
        extents.extend(&inner);
        self.check_declared(builder, block, &level.declared, &extents, metadata)?;
        self.check_limit(builder, block, level.limit, count, &inner, metadata)?;
        Ok(extents)
    }

    /// Append the cells of a level to `owner`, in words from `at` on. Return
    /// the offset behind them.
    #[allow(clippy::too_many_arguments)]
    fn stack_cells(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        items: ValueId,
        levels: &[Level],
        spec: &Stack,
        owner: usize,
        at: ValueId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let row = levels.first().and_then(|level| level.row);
        let words = matches!(spec.store, Some(Store::Words(_)));
        let Some(row) = row else {
            if let ([_], Some(row)) = (levels, spec.bounded) {
                let end = self.counted_loop(
                    builder,
                    block,
                    Extent::Value(items),
                    vec![at],
                    spec.invalid,
                    metadata,
                    |this, builder, work, lane, state| {
                        let word =
                            this.read_row(builder, work, items, row, lane, spec.invalid, metadata)?;
                        let at = state[0];
                        this.store(builder, work, owner, at, word[0], spec.invalid, metadata)?;
                        let unit = int(builder, *work, 1, metadata)?;
                        // The store proved at < len(owner) <= i64::MAX.
                        Ok(vec![one(builder, *work, Op::WrapAdd(at, unit), metadata)?])
                    },
                )?;
                return Ok(end[0]);
            }
            if words {
                return self.copy_value(builder, block, items, owner, at, spec.invalid, metadata);
            }
            self.extend_rows(builder, block, owner, items, spec.refused, metadata)?;
            return Ok(at);
        };
        // Words are stored in place; rows can move when they grow.
        let state = if words {
            at
        } else {
            self.collection_owners[owner].1
        };
        let state = self.counted_loop(
            builder,
            block,
            Extent::Value(items),
            vec![state],
            spec.invalid,
            metadata,
            |this, builder, work, lane, state| {
                let lanes =
                    this.read_row(builder, work, items, row, lane, spec.invalid, metadata)?;
                let at = if words { state[0] } else { at };
                let inside = &levels[1..];
                let end =
                    this.stack_cells(builder, work, lanes[0], inside, spec, owner, at, metadata)?;
                Ok(vec![if words {
                    end
                } else {
                    this.collection_owners[owner].1
                }])
            },
        )?;
        Ok(if words { state[0] } else { at })
    }

    fn check_declared(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        declared: &Option<(Vec<Option<i64>>, SiteId)>,
        extents: &[ValueId],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let Some((declared, site)) = declared else {
            return Ok(());
        };
        let mut pairs = Vec::new();
        for (&extent, declared) in extents.iter().zip(declared) {
            if let &Some(declared) = declared {
                pairs.push((extent, int(builder, *block, declared, metadata)?));
            }
        }
        let differ = any_differs(builder, *block, &pairs, metadata)?;
        guard_lanes(builder, block, differ, *site, extents.to_vec(), metadata)
    }

    /// The extents of an array of any rank.
    pub(super) fn array_extents(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        slot: usize,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        match self.values(slot) {
            &[cells] => Ok(vec![one(builder, block, Op::Len(cells), metadata)?]),
            values => Ok(values[1..].to_vec()),
        }
    }

    fn matrix_literal(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        spec: &Literal<'_>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let inner = match spec.items.first() {
            Some(&first) => self.array_extents(builder, *block, first, metadata)?,
            None => {
                let extents = spec.empty.iter();
                extents
                    .map(|&extent| int(builder, *block, extent, metadata))
                    .collect::<Result<_, _>>()?
            }
        };
        for &at in &spec.compared {
            let actual = self.array_extents(builder, *block, spec.items[at], metadata)?;
            let pairs: Vec<_> = actual.iter().copied().zip(inner.iter().copied()).collect();
            let differ = any_differs(builder, *block, &pairs, metadata)?;
            let mut lanes = vec![int(builder, *block, at as i64 + 1, metadata)?];
            lanes.extend(actual);
            lanes.extend(&inner);
            let site = spec.ragged.expect("a site for each comparison");
            guard_lanes(builder, block, differ, site, lanes, metadata)?;
        }
        let count = int(builder, *block, spec.items.len() as i64, metadata)?;
        let mut extents = vec![count];
        extents.extend(&inner);
        self.check_declared(builder, block, &spec.declared, &extents, metadata)?;
        if let Some(limit) = spec.limit {
            self.check_limit(builder, block, limit, count, &inner, metadata)?;
        }
        let owner = match spec.store {
            Store::Words(allocate) => {
                let zero = int(builder, *block, 0, metadata)?;
                let words = match spec.items.first() {
                    Some(&first) => {
                        let len = Op::Len(self.value(first));
                        let len = one(builder, *block, len, metadata)?;
                        one(builder, *block, Op::WrapMul(count, len), metadata)?
                    }
                    None => zero,
                };
                let refused = spec.refused;
                let owner = self.allocate(builder, block, allocate, refused, words, metadata)?;
                let mut at = zero;
                for &item in spec.items {
                    at = self.copy_into(builder, block, item, owner, at, spec.invalid, metadata)?;
                }
                owner
            }
            Store::Rows { item: row, .. } => {
                let zero = int(builder, *block, 0, metadata)?;
                let refused = spec.refused;
                let owner = self.allocate_rows(builder, block, row, zero, refused, metadata)?;
                for &item in spec.items {
                    let cells = self.value(item);
                    self.extend_rows(builder, block, owner, cells, refused, metadata)?;
                }
                owner
            }
        };
        let mut values = vec![self.collection_owners[owner].1];
        values.extend(extents);
        Ok(values)
    }

    /// Refuse an array of `count` items whose product of `max(extent, 1)`
    /// exceeds the limit. That of the items alone does not.
    pub(super) fn check_limit(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        limit: Limit,
        count: ValueId,
        inner: &[ValueId],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let (bad, site) = match limit {
            Limit::Exceeded(site) => {
                let yes = Op::Const(Constant::Bool(true));
                (one(builder, *block, yes, metadata)?, site)
            }
            Limit::Compared(site) => {
                let unit = int(builder, *block, 1, metadata)?;
                let mut product = unit;
                for &extent in [count].iter().chain(inner) {
                    let empty = Op::Compare(Compare::Lt, extent, unit);
                    let empty = one(builder, *block, empty, metadata)?;
                    let factor = Op::Select(empty, unit, extent);
                    let factor = one(builder, *block, factor, metadata)?;
                    product = one(builder, *block, Op::WrapMul(product, factor), metadata)?;
                }
                // The product cannot wrap unless the count alone is too much.
                let most = int(builder, *block, LIMIT, metadata)?;
                let above = Op::Compare(Compare::Gt, product, most);
                let above = one(builder, *block, above, metadata)?;
                let yes = one(builder, *block, Op::Const(Constant::Bool(true)), metadata)?;
                let long = Op::Compare(Compare::Gt, count, most);
                let long = one(builder, *block, long, metadata)?;
                (
                    one(builder, *block, Op::Select(long, yes, above), metadata)?,
                    site,
                )
            }
        };
        guard(builder, block, bad, site, metadata)
    }

    /// Append rows to an owner under construction.
    fn extend_rows(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        owner: usize,
        rows: ValueId,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let extend = self
            .access()
            .nested
            .expect("matrices are general values")
            .extend;
        let call = Op::Call(extend, vec![self.collection_owners[owner].1, rows]);
        let result = builder.emit(*block, call, metadata.clone())?;
        guard(builder, block, result[1], refused, metadata)?;
        self.collection_owners[owner].1 = result[0];
        Ok(())
    }
}

/// Whether some pair holds two different words.
pub(super) fn any_differs(
    builder: &mut Builder<'_>,
    block: BlockId,
    pairs: &[(ValueId, ValueId)],
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    let yes = one(builder, block, Op::Const(Constant::Bool(true)), metadata)?;
    let mut found = one(builder, block, Op::Const(Constant::Bool(false)), metadata)?;
    for &(left, right) in pairs {
        let differ = Op::Compare(Compare::Ne, left, right);
        let differ = one(builder, block, differ, metadata)?;
        found = one(builder, block, Op::Select(differ, yes, found), metadata)?;
    }
    Ok(found)
}

fn int(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}
