//! Emit arrays of rank two to eight. `native_ssa/matrices.rs` states what the
//! lanes hold and why the offsets here cannot overflow.
use super::{Builder, Lowering, guard, guard_with_lane, one, sequences::guard_lanes};
use crate::composite::scalars::native_ssa::matrices::{LIMIT, Limit, Literal, Operation, Store};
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
                store,
                refused,
                invalid,
            } => {
                let at = self.value(offset);
                let (cells, extents) = self.values(source).split_first().expect("a matrix");
                let (cells, extents) = (*cells, extents.to_vec());
                let zero = int(builder, *block, 0, metadata)?;
                for (cmp, bound) in [(Compare::Lt, zero), (Compare::Ge, extents[0])] {
                    let bad = one(builder, *block, Op::Compare(cmp, at, bound), metadata)?;
                    guard_with_lane(builder, block, bad, bounds, Some(at), metadata)?;
                }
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
            Operation::Literal(spec) => self.matrix_literal(builder, block, spec, metadata),
        }
    }

    /// The extents of an array of any rank.
    fn array_extents(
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
        if let Some((declared, site)) = &spec.declared {
            let mut pairs = Vec::new();
            for (&extent, declared) in extents.iter().zip(declared) {
                if let &Some(declared) = declared {
                    pairs.push((extent, int(builder, *block, declared, metadata)?));
                }
            }
            let differ = any_differs(builder, *block, &pairs, metadata)?;
            guard_lanes(builder, block, differ, *site, extents.clone(), metadata)?;
        }
        if let Some(limit) = spec.limit {
            self.check_limit(builder, block, limit, spec.items.len(), &inner, metadata)?;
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

    /// Refuse a literal whose product of `max(extent, 1)` exceeds the limit.
    /// The items are arrays, so their own product does not overflow.
    fn check_limit(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        limit: Limit,
        items: usize,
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
                for &extent in inner {
                    let empty = Op::Compare(Compare::Lt, extent, unit);
                    let empty = one(builder, *block, empty, metadata)?;
                    let factor = Op::Select(empty, unit, extent);
                    let factor = one(builder, *block, factor, metadata)?;
                    product = one(builder, *block, Op::WrapMul(product, factor), metadata)?;
                }
                let most = int(builder, *block, LIMIT / items as i64, metadata)?;
                let above = Op::Compare(Compare::Gt, product, most);
                (one(builder, *block, above, metadata)?, site)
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
