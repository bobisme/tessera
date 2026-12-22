//! Emit collections with String or Rune fields. A cell write copies its bytes
//! in; a cell read borrows them from the collection.
use super::{Builder, Lowering, guard, guard_with_lane, one, sequences::guard_pair};
use crate::composite::scalars::native_ssa::{
    rows::{Access, Field, Operation, Row},
    tables::Update,
};
use crate::native_ssa::{BlockId, Compare, Constant, Error, Metadata, Op, SiteId, Type, ValueId};

impl<'a> Lowering<'a> {
    pub(in crate::composite::scalars::native_ssa) fn enable_rows(&mut self, access: Access) {
        self.rows = Some(access);
    }

    pub(super) fn access(&self) -> Access {
        self.rows.expect("rows are lowered in their own profile")
    }

    /// Track an owner that a helper just returned, so that joins and loops
    /// carry it and its scope releases it. Other profiles leave text owners
    /// to the exits of the function.
    pub(in crate::composite::scalars::native_ssa) fn own_text(&mut self, value: ValueId) {
        if self.rows.is_some() {
            self.collection_owners.push((Type::TEXT, value));
        }
    }

    pub(super) fn rows(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation<'_>,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = self.steps[index].metadata.clone();
        let metadata = &metadata;
        // A literal has no source, which an entry without inputs cannot supply.
        if let Operation::Literal {
            items,
            row,
            refused,
            invalid,
        } = op
        {
            let count = int(builder, *block, items.len() as i64, metadata)?;
            let owner = self.allocate_rows(builder, block, row, count, refused, metadata)?;
            for (at, &item) in items.iter().enumerate() {
                let at = int(builder, *block, at as i64, metadata)?;
                self.write_row(
                    builder,
                    block,
                    (owner, row),
                    at,
                    item,
                    [refused, invalid],
                    metadata,
                )?;
            }
            return Ok(vec![self.collection_owners[owner].1]);
        }
        let source = self.value(self.plan.steps[index].src);
        match op {
            Operation::Alias => Ok(vec![source]),
            Operation::Length => Ok(vec![one(builder, *block, Op::Len(source), metadata)?]),
            Operation::Index {
                offset,
                row,
                failure,
                invalid,
            } => {
                let at = self.value(offset);
                // Check once, so a rejected offset reports its own lane.
                let zero = int(builder, *block, 0, metadata)?;
                let len = one(builder, *block, Op::Len(source), metadata)?;
                for (cmp, bound) in [(Compare::Lt, zero), (Compare::Ge, len)] {
                    let bad = one(builder, *block, Op::Compare(cmp, at, bound), metadata)?;
                    guard_with_lane(builder, block, bad, failure, Some(at), metadata)?;
                }
                self.read_row(builder, block, source, row, at, invalid, metadata)
            }
            Operation::Literal { .. } => unreachable!("handled above"),
            Operation::Build {
                callee,
                schema,
                result,
                refused,
            } => {
                let mut args = vec![source];
                if let Some(schema) = schema {
                    args.push(int(builder, *block, schema, metadata)?);
                }
                let call = Op::Call(callee, args);
                self.build(builder, block, call, result, refused, metadata)
            }
            Operation::Split {
                callee,
                separator,
                refused,
            } => {
                let call = Op::Call(callee, vec![source, self.value(separator)]);
                self.build(builder, block, call, Type::ROWS, refused, metadata)
            }
            Operation::Slice {
                callee,
                range,
                bounds,
                refused,
            } => {
                let [start, end] = range.map(|slot| self.value(slot));
                let zero = int(builder, *block, 0, metadata)?;
                for at in [start, end] {
                    let bad = one(
                        builder,
                        *block,
                        Op::Compare(Compare::Lt, at, zero),
                        metadata,
                    )?;
                    guard_with_lane(builder, block, bad, bounds, Some(at), metadata)?;
                }
                let len = one(builder, *block, Op::Len(source), metadata)?;
                for (lhs, rhs) in [(end, start), (len, end)] {
                    let bad = one(
                        builder,
                        *block,
                        Op::Compare(Compare::Lt, lhs, rhs),
                        metadata,
                    )?;
                    guard_pair(builder, block, bad, bounds, [start, end], metadata)?;
                }
                let call = Op::Call(callee, vec![source, start, end]);
                self.build(builder, block, call, Type::ROWS, refused, metadata)
            }
            Operation::Filter {
                callee,
                mask,
                mismatch,
                refused,
            } => {
                let mask = self.value(mask);
                let lengths = [
                    one(builder, *block, Op::Len(mask), metadata)?,
                    one(builder, *block, Op::Len(source), metadata)?,
                ];
                let differ = Op::Compare(Compare::Ne, lengths[0], lengths[1]);
                let differ = one(builder, *block, differ, metadata)?;
                guard_pair(builder, block, differ, mismatch, lengths, metadata)?;
                let call = Op::Call(callee, vec![source, mask]);
                self.build(builder, block, call, Type::ROWS, refused, metadata)
            }
            Operation::Change {
                callee,
                row,
                key,
                update,
                refused,
            } => {
                let mut args = vec![source, int(builder, *block, row.schema(), metadata)?];
                let key = self.value(key);
                args.extend(lanes(builder, *block, Some((row.key, key)), metadata)?);
                let (value, insert) = match update {
                    Update::Remove => (None, int(builder, *block, 0, metadata)?),
                    Update::Insert(slot) => (
                        slot.map(|slot| self.value(slot)),
                        int(builder, *block, 1, metadata)?,
                    ),
                    Update::Optional(slot) => {
                        let [tag, payload @ ..] = self.values(slot) else {
                            unreachable!("typed Option layout")
                        };
                        (payload.first().copied(), *tag)
                    }
                };
                args.extend(lanes(builder, *block, row.value.zip(value), metadata)?);
                args.push(insert);
                let call = Op::Call(callee, args);
                self.build(builder, block, call, Type::ROWS, refused, metadata)
            }
            Operation::Find {
                callee,
                row,
                key,
                value,
            } => {
                let key = self.value(key);
                let mut args = vec![source];
                args.extend(lanes(builder, *block, Some((row.key, key)), metadata)?);
                let found = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                let Some(absent) = value else {
                    return Ok(vec![found[1]]);
                };
                let bad = not(builder, *block, found[1], metadata)?;
                guard(builder, block, bad, absent, metadata)?;
                let field = row.value.expect("map value");
                let value = self.read(
                    builder,
                    block,
                    source,
                    (field, 1),
                    found[0],
                    absent,
                    metadata,
                )?;
                Ok(vec![value])
            }
            Operation::Equal {
                callee,
                rhs,
                negate,
            } => {
                let call = Op::Call(callee, vec![source, self.value(rhs)]);
                let equal = one(builder, *block, call, metadata)?;
                Ok(vec![if negate {
                    not(builder, *block, equal, metadata)?
                } else {
                    equal
                }])
            }
            Operation::Compare {
                callee,
                rhs,
                op,
                invalid,
            } => {
                let call = Op::Call(callee, vec![source, self.value(rhs)]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let zero = int(builder, *block, 0, metadata)?;
                let bad = Op::Compare(Compare::Ne, result[1], zero);
                let bad = one(builder, *block, bad, metadata)?;
                guard(builder, block, bad, invalid, metadata)?;
                let holds = Op::Compare(op, result[0], zero);
                Ok(vec![one(builder, *block, holds, metadata)?])
            }
        }
    }

    /// Call a helper that returns `(owner, refused)`.
    pub(super) fn build(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        call: Op,
        result: Type,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let built = builder.emit(*block, call, metadata.clone())?;
        guard(builder, block, built[1], refused, metadata)?;
        self.collection_owners.push((result, built[0]));
        Ok(vec![built[0]])
    }

    /// Allocate zeroed rows and return the owner index.
    pub(super) fn allocate_rows(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        row: Row,
        count: ValueId,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let schema = int(builder, *block, row.schema(), metadata)?;
        let call = Op::Call(self.access().allocate, vec![count, schema]);
        self.build(builder, block, call, Type::ROWS, refused, metadata)?;
        Ok(self.collection_owners.len() - 1)
    }

    #[allow(clippy::too_many_arguments)]
    fn read(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        rows: ValueId,
        (field, position): (Field, i64),
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let access = self.access();
        let callee = if field == Field::String {
            access.text
        } else {
            access.word
        };
        let position = int(builder, *block, position, metadata)?;
        let call = Op::Call(callee, vec![rows, at, position]);
        let cell = builder.emit(*block, call, metadata.clone())?;
        let bad = not(builder, *block, cell[1], metadata)?;
        guard(builder, block, bad, invalid, metadata)?;
        Ok(cell[0])
    }

    /// Read every field of row `at`. Text fields borrow from `rows`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        rows: ValueId,
        row: Row,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        row.fields()
            .zip(0..)
            .map(|field| self.read(builder, block, rows, field, at, invalid, metadata))
            .collect()
    }

    /// Copy the fields in `slot` into row `at` of an owner under construction.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (owner, row): (usize, Row),
        at: ValueId,
        slot: usize,
        [refused, invalid]: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let access = self.access();
        let output = self.collection_owners[owner].1;
        let values = self.values(slot).to_vec();
        for ((field, value), position) in row.fields().zip(values).zip(0..) {
            let (callee, site) = if field == Field::String {
                (access.set_text, refused)
            } else {
                (access.set_word, invalid)
            };
            let position = int(builder, *block, position, metadata)?;
            let call = Op::Call(callee, vec![output, at, position, value]);
            let stored = one(builder, *block, call, metadata)?;
            let bad = not(builder, *block, stored, metadata)?;
            guard(builder, block, bad, site, metadata)?;
        }
        Ok(())
    }

    /// Own a copy of `value` for a loop to carry, and return its owner index.
    pub(super) fn begin_text_state(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        value: ValueId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let copy = self.access().copy_text;
        let owner = copy.emit(builder, block, value, metadata)?;
        self.collection_owners.push((Type::TEXT, owner));
        Ok(self.collection_owners.len() - 1)
    }

    /// Make `value` the next state. An owner acquired by this iteration moves;
    /// anything borrowed is copied. The previous state ends with the iteration.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance_text_state(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        state: usize,
        carried: usize,
        value: ValueId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let previous = self.collection_owners[state].1;
        if value == previous {
            return Ok(());
        }
        let local = self.collection_owners[carried..]
            .iter()
            .position(|&(_, owner)| owner == value);
        let next = if let Some(local) = local {
            self.collection_owners.remove(carried + local);
            value
        } else {
            let copy = self.access().copy_text;
            copy.emit(builder, block, value, metadata)?
        };
        self.collection_owners[state].1 = next;
        self.collection_owners.push((Type::TEXT, previous));
        Ok(())
    }
}

/// The `(text, word)` argument lanes of one field; unused lanes are empty.
fn lanes(
    builder: &mut Builder<'_>,
    block: BlockId,
    field: Option<(Field, ValueId)>,
    metadata: &Metadata,
) -> Result<[ValueId; 2], Error> {
    Ok(match field {
        Some((Field::String, value)) => [value, int(builder, block, 0, metadata)?],
        Some((_, value)) => [one(builder, block, Op::EmptyText, metadata)?, value],
        None => [
            one(builder, block, Op::EmptyText, metadata)?,
            int(builder, block, 0, metadata)?,
        ],
    })
}

fn int(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}

fn not(
    builder: &mut Builder<'_>,
    block: BlockId,
    flag: ValueId,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    let no = one(builder, block, Op::Const(Constant::Bool(false)), metadata)?;
    one(builder, block, Op::Compare(Compare::Eq, flag, no), metadata)
}
