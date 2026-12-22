//! Emit collections with String or Rune fields. A cell write copies its bytes
//! in; a cell read borrows them from the collection.
use super::{Builder, Lowering, guard, guard_with_lane, one, sequences::guard_pair};
use crate::composite::scalars::native_ssa::{
    aggregate::{Case, Emit, Shape},
    layouts::{Schema, Table},
    rows::{Access, Nested, Operation},
    sequence::BUFFER,
    tables::Update,
    uses::Uses,
    values::Concat,
};
use crate::composite::scalars::patterns::SumCase;
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Metadata, Op, SiteId, Terminator, Type,
    ValueId, storage::Contracts,
};

impl<'a> Lowering<'a> {
    pub(in crate::composite::scalars::native_ssa) fn enable_rows(
        &mut self,
        access: Access,
        layouts: &'a Table,
        contracts: &'a Contracts,
        uses: Option<&'a Uses>,
    ) {
        self.rows = Some(access);
        self.layouts = Some(layouts);
        self.enable_ownership(contracts, uses);
    }

    pub(super) fn layouts(&self) -> &'a Table {
        self.layouts.expect("rows have layouts")
    }

    fn nested(&self) -> Nested {
        let access = self.access();
        access
            .nested
            .expect("the value profile has every row helper")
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
            item: row,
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
                item: row,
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
            Operation::DistinctInts {
                table,
                items,
                schema,
                refused,
            } => {
                let schema = int(builder, *block, schema, metadata)?;
                let table = Op::Call(table, vec![source, schema]);
                let table = self.build(builder, block, table, Type::ROWS, refused, metadata)?;
                let items = Op::Call(items, table);
                self.build(builder, block, items, BUFFER, refused, metadata)
            }
            Operation::Group {
                callee,
                item,
                refused,
            } => {
                let mut args = vec![source];
                args.extend(self.schema(builder, *block, item, metadata)?);
                self.build(
                    builder,
                    block,
                    Op::Call(callee, args),
                    Type::ROWS,
                    refused,
                    metadata,
                )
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
                item,
                key,
                update,
                refused,
            } => self.change(
                builder, block, index, callee, item, key, update, refused, metadata,
            ),
            Operation::Find {
                callee,
                item,
                key,
                value,
            } => {
                let mut args = vec![source];
                args.extend(self.key(builder, *block, item, key, metadata)?);
                let found = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                let Some(absent) = value else {
                    return Ok(vec![found[1]]);
                };
                let bad = not(builder, *block, found[1], metadata)?;
                guard(builder, block, bad, absent, metadata)?;
                self.read_lanes(builder, block, source, item, 1, found[0], absent, metadata)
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
            Operation::CountPieces {
                callee,
                separator,
                invalid,
            } => {
                let call = Op::Call(callee, vec![source, self.value(separator)]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let zero = int(builder, *block, 0, metadata)?;
                let bad = Op::Compare(Compare::Ne, result[1], zero);
                let bad = one(builder, *block, bad, metadata)?;
                guard(builder, block, bad, invalid, metadata)?;
                Ok(vec![result[0]])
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

    /// The descriptor and entry of a layout.
    fn schema(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        item: usize,
        metadata: &Metadata,
    ) -> Result<[ValueId; 2], Error> {
        let layouts = self.layouts();
        let (descriptor, entry) = match layouts.schema(item) {
            Schema::Small(schema) => (Op::EmptyText, schema),
            Schema::Entry(entry) => (Op::Text(layouts.descriptor.as_str().into()), entry),
        };
        Ok([
            one(builder, block, descriptor, metadata)?,
            int(builder, block, entry, metadata)?,
        ])
    }

    /// Allocate zeroed rows and return the owner index.
    pub(super) fn allocate_rows(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        item: usize,
        count: ValueId,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let call = if let Schema::Small(schema) = self.layouts().schema(item) {
            let schema = int(builder, *block, schema, metadata)?;
            Op::Call(self.access().allocate, vec![count, schema])
        } else {
            let [descriptor, entry] = self.schema(builder, *block, item, metadata)?;
            Op::Call(self.nested().make, vec![count, descriptor, entry])
        };
        self.build(builder, block, call, Type::ROWS, refused, metadata)?;
        Ok(self.collection_owners.len() - 1)
    }

    /// Read every lane of row `at`. Text and collections borrow from `rows`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        rows: ValueId,
        item: usize,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        self.read_lanes(builder, block, rows, item, 0, at, invalid, metadata)
    }

    /// Read the lanes of row `at` from the lane `first` on.
    #[allow(clippy::too_many_arguments)]
    fn read_lanes(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        rows: ValueId,
        item: usize,
        first: usize,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let access = self.access();
        let types = self.layouts().shape(item).types();
        let mut lanes = Vec::with_capacity(types.len() - first);
        for (position, ty) in types.into_iter().enumerate().skip(first) {
            let callee = match ty {
                Type::TEXT => access.text,
                Type::ROWS => self.nested().child,
                Type::F32 => self.nested().f32,
                Type::F64 => self.nested().f64,
                BUFFER => self.nested().span,
                _ => access.word,
            };
            let position = int(builder, *block, position as i64, metadata)?;
            let call = Op::Call(callee, vec![rows, at, position]);
            let cell = builder.emit(*block, call, metadata.clone())?;
            let bad = not(builder, *block, cell[1], metadata)?;
            guard(builder, block, bad, invalid, metadata)?;
            lanes.push(if ty == Type::BOOL {
                let zero = int(builder, *block, 0, metadata)?;
                let holds = Op::Compare(Compare::Ne, cell[0], zero);
                one(builder, *block, holds, metadata)?
            } else {
                cell[0]
            });
        }
        Ok(lanes)
    }

    /// Copy the value in `slot` into row `at` of an owner under construction.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        (owner, item): (usize, usize),
        at: ValueId,
        slot: usize,
        sites: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let shape = self.layouts().shape(item);
        let values = self.widen(builder, *block, slot, shape, metadata)?;
        let output = self.collection_owners[owner].1;
        self.write_lanes(
            builder, block, output, shape, 0, at, &values, sites, metadata,
        )
    }

    /// Copy `values` into the lanes of row `at` from the lane `first` on.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn write_lanes(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        output: ValueId,
        shape: &Shape,
        first: usize,
        at: ValueId,
        values: &[ValueId],
        [refused, invalid]: [SiteId; 2],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let access = self.access();
        let types = shape.types().into_iter().enumerate().skip(first);
        for ((position, ty), &value) in types.zip(values) {
            let (callee, site) = match ty {
                Type::TEXT => (access.set_text, refused),
                Type::ROWS => (self.nested().set_child, refused),
                BUFFER => (self.nested().set_span, refused),
                Type::F32 => (self.nested().set_f32, invalid),
                Type::F64 => (self.nested().set_f64, invalid),
                _ => (access.set_word, invalid),
            };
            let value = if ty == Type::BOOL {
                let unit = int(builder, *block, 1, metadata)?;
                let zero = int(builder, *block, 0, metadata)?;
                one(builder, *block, Op::Select(value, unit, zero), metadata)?
            } else {
                value
            };
            let position = int(builder, *block, position as i64, metadata)?;
            let call = Op::Call(callee, vec![output, at, position, value]);
            let stored = one(builder, *block, call, metadata)?;
            let bad = not(builder, *block, stored, metadata)?;
            guard(builder, block, bad, site, metadata)?;
        }
        Ok(())
    }

    /// The key in `slot` as the `(text, word)` argument lanes of a helper.
    fn key(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        item: usize,
        slot: usize,
        metadata: &Metadata,
    ) -> Result<[ValueId; 2], Error> {
        let text = self.layouts().shape(item).types()[0] == Type::TEXT;
        cell(builder, block, Some((text, self.value(slot))), metadata)
    }

    /// Update one key of a table: in place when nothing reads the old table
    /// again, and otherwise in a copy.
    #[allow(clippy::too_many_arguments)]
    fn change(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        callee: FunctionId,
        item: usize,
        key: usize,
        update: Update,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let table = self.value(self.plan.steps[index].src);
        let shape = self.layouts().shape(item);
        // The key comes first; a table's value is the rest of its row.
        let (_, value_shape) = match shape {
            Shape::Product(fields) => (&fields[0], &fields[1]),
            _ => (shape, &Shape::Empty),
        };
        let (value, tag) = match update {
            Update::Remove => (None, None),
            Update::Insert(None) => (Some(vec![]), None),
            Update::Insert(Some(slot)) => (
                Some(self.widen(builder, *block, slot, value_shape, metadata)?),
                None,
            ),
            Update::Optional(slot) => {
                let some = Case::Sum(SumCase::Some);
                let (_, payload, range) = self.shape(slot).alternative(&some);
                let values = self.values(slot);
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let value = emit.widen(payload, value_shape, &values[range])?;
                (Some(value), Some(values[0]))
            }
        };
        let mut others = value.clone().unwrap_or_default();
        others.push(self.value(key));
        let owner = self.takes(builder, table, &others, self.after(index));
        if owner.is_none() && self.layouts().small(item) {
            let Schema::Small(schema) = self.layouts().schema(item) else {
                unreachable!("small layout")
            };
            let mut args = vec![table, int(builder, *block, schema, metadata)?];
            args.extend(self.key(builder, *block, item, key, metadata)?);
            let insert = match tag {
                Some(tag) => tag,
                None => int(builder, *block, value.is_some().into(), metadata)?,
            };
            let text = value_shape.types().first() == Some(&Type::TEXT);
            let cell_of = value.as_ref().and_then(|value| value.first());
            args.extend(cell(
                builder,
                *block,
                cell_of.map(|&value| (text, value)),
                metadata,
            )?);
            args.push(insert);
            let call = Op::Call(callee, args);
            return self.build(builder, block, call, Type::ROWS, refused, metadata);
        }
        let key_lanes = self.key(builder, *block, item, key, metadata)?;
        let owner = match owner {
            Some(owner) => owner,
            None => {
                let copy = self.steps[index].join.expect("a table update may copy");
                let copied = copy.emit(builder, block, table, Type::ROWS, metadata)?;
                self.collection_owners.push((Type::ROWS, copied));
                self.collection_owners.len() - 1
            }
        };
        let taken = self.collection_owners[owner].1;
        let remove = |builder: &mut Builder<'_>, block: &mut BlockId, nested: Nested| {
            let mut args = vec![taken];
            args.extend(key_lanes);
            let call = Op::Call(nested.remove, args);
            let result = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, result[1], refused, metadata)?;
            Ok::<_, Error>(result[0])
        };
        let nested = self.nested();
        let Some(value) = value else {
            let result = remove(builder, block, nested)?;
            self.collection_owners[owner].1 = result;
            return Ok(vec![result]);
        };
        let place = |this: &Self, builder: &mut Builder<'_>, block: &mut BlockId| {
            let mut args = vec![taken];
            args.extend(this.schema(builder, *block, item, metadata)?);
            args.extend(key_lanes);
            let call = Op::Call(nested.place, args);
            let result = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, result[2], refused, metadata)?;
            let sites = [refused, refused];
            let [table, row] = [result[0], result[1]];
            this.write_lanes(
                builder, block, table, shape, 1, row, &value, sites, metadata,
            )?;
            Ok::<_, Error>(table)
        };
        let Some(tag) = tag else {
            let result = place(self, builder, block)?;
            self.collection_owners[owner].1 = result;
            return Ok(vec![result]);
        };
        let zero = int(builder, *block, 0, metadata)?;
        let present = one(
            builder,
            *block,
            Op::Compare(Compare::Ne, tag, zero),
            metadata,
        )?;
        let mut yes = builder.block(&[], metadata.clone())?;
        let mut no = builder.block(&[], metadata.clone())?;
        let join = builder.block(&[Type::ROWS], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(present, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        let inserted = place(self, builder, &mut yes)?;
        let removed = remove(builder, &mut no, nested)?;
        for (end, result) in [(yes, inserted), (no, removed)] {
            let jump = Terminator::Jump(Edge::new(join, [result]));
            builder.terminate(end, jump, metadata.clone())?;
        }
        *block = join;
        let result = builder.params(join)?[0];
        self.collection_owners[owner].1 = result;
        Ok(vec![result])
    }

    /// Concatenate a static list of parts: into the first one when nothing
    /// reads that again, and otherwise into a copy.
    pub(super) fn concat(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: &Concat<'_>,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let parts: Vec<_> = spec.parts.iter().map(|&slot| self.value(slot)).collect();
        let (first, rest) = parts.split_first().expect("a list of parts");
        let owner = self.takes(builder, *first, rest, self.after(index));
        if owner.is_none()
            && let Some(flatten) = spec.flatten
        {
            return Ok(vec![self.flatten(builder, block, index, flatten)?]);
        }
        let ty = builder.ty(*first);
        let owner = match owner {
            Some(owner) => owner,
            None => {
                let copy = self.steps[index].join.expect("a concatenation may copy");
                let copied = copy.emit(builder, block, *first, ty, metadata)?;
                self.collection_owners.push((ty, copied));
                self.collection_owners.len() - 1
            }
        };
        let callee = if ty == BUFFER {
            self.nested().extend_span
        } else {
            self.nested().extend
        };
        for &part in rest {
            let call = Op::Call(callee, vec![self.collection_owners[owner].1, part]);
            let result = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, result[1], spec.refused, metadata)?;
            self.collection_owners[owner].1 = result[0];
        }
        Ok(vec![self.collection_owners[owner].1])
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

/// The `(text, word)` argument lanes of one cell; unused lanes are empty.
fn cell(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: Option<(bool, ValueId)>,
    metadata: &Metadata,
) -> Result<[ValueId; 2], Error> {
    Ok(match value {
        Some((true, value)) => [value, int(builder, block, 0, metadata)?],
        Some((false, value)) => [one(builder, block, Op::EmptyText, metadata)?, value],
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
