//! Emit collections with String or Rune fields. A cell write copies its bytes
//! in; a cell read borrows them from the collection.
use super::{Builder, Lowering, guard, guard_with_lane, is_empty, one, sequences::guard_pair};
use crate::composite::scalars::native_ssa::{
    aggregate::{Case, Emit, Shape},
    layouts::{Schema, Table},
    rows::{Access, Nested, Operation},
    sequence::BUFFER,
    tables::Update,
    uses::Uses,
    values::Concat,
};
use crate::composite::scalars::{Kind, patterns::SumCase};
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
        // Its items, if it is a literal, are never computed.
        if let Operation::Vacant = op {
            let types = self.steps[index].shape.types().into_iter();
            return types
                .map(|ty| one(builder, *block, super::joins::empty(ty), metadata))
                .collect();
        }
        // Its source is a split that was not built.
        if let Operation::Replace {
            callee,
            split,
            separator,
            refused,
        } = op
        {
            let [text, needle] = split;
            let args = [text, needle, separator].map(|slot| self.value(slot));
            let call = Op::Call(callee, args.to_vec());
            return self.build(builder, block, call, Type::TEXT, refused, metadata);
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
            Operation::Literal { .. } | Operation::Vacant | Operation::Replace { .. } => {
                unreachable!("handled above")
            }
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
            Operation::FromBytes {
                callee,
                item,
                refused,
                ..
            } => {
                let [descriptor, entry] = self.schema(builder, *block, item, metadata)?;
                let call = Op::Call(callee, vec![source, descriptor, entry]);
                self.build(builder, block, call, Type::ROWS, refused, metadata)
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
            Operation::Search {
                callee,
                limit,
                pattern,
                item,
                refused,
                failure,
            } => {
                let [descriptor, entry] = self.schema(builder, *block, item, metadata)?;
                let [pattern, limit] = [pattern, limit].map(|slot| self.value(slot));
                let call = Op::Call(callee, vec![pattern, source, limit, descriptor, entry]);
                let found = builder.emit(*block, call, metadata.clone())?;
                guard(builder, block, found[1], refused, metadata)?;
                // There are no rows if it failed, which their release allows.
                self.collection_owners.push((Type::ROWS, found[0]));
                let zero = int(builder, *block, 0, metadata)?;
                let failed = Op::Compare(Compare::Ne, found[3], zero);
                let failed = one(builder, *block, failed, metadata)?;
                let text = [found[2], found[3]];
                guard_pair(builder, block, failed, failure, text, metadata)?;
                Ok(vec![found[0]])
            }
            Operation::Children {
                callee,
                count,
                item,
                failures,
            } => {
                let [descriptor, entry] = self.schema(builder, *block, item, metadata)?;
                let call = Op::Call(callee, vec![source, self.value(count), descriptor, entry]);
                let made = builder.emit(*block, call, metadata.clone())?;
                for (code, site) in (1..).zip(failures) {
                    let code = int(builder, *block, code, metadata)?;
                    let failed = Op::Compare(Compare::Eq, made[1], code);
                    let failed = one(builder, *block, failed, metadata)?;
                    guard(builder, block, failed, site, metadata)?;
                }
                self.collection_owners.push((Type::ROWS, made[0]));
                Ok(vec![made[0]])
            }
            Operation::Join {
                callee,
                separator,
                refused,
            } => {
                let call = Op::Call(callee, vec![source, self.value(separator)]);
                self.build(builder, block, call, Type::TEXT, refused, metadata)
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
                keyed,
                item,
                key,
                update,
                refused,
            } => {
                let callees = (callee, keyed);
                self.change(
                    builder, block, index, callees, item, key, update, refused, metadata,
                )
            }
            Operation::Find {
                callee,
                refused,
                item,
                key,
                value,
            } => {
                let mut args = vec![source];
                if self.layouts().is_composite(item) {
                    args.extend(self.schema(builder, *block, item, metadata)?);
                }
                args.extend(self.key(builder, *block, index, item, key, metadata)?);
                let found = builder.emit(*block, Op::Call(callee, args), metadata.clone())?;
                if let Some(refused) = refused {
                    guard(builder, block, found[2], refused, metadata)?;
                }
                self.found_row(found[0], key);
                let Some(absent) = value else {
                    return Ok(vec![found[1]]);
                };
                let bad = not(builder, *block, found[1], metadata)?;
                guard(builder, block, bad, absent, metadata)?;
                let value = self.layouts().key(item)..self.layouts().shape(item).width();
                self.read_lanes(
                    builder, block, source, item, value, found[0], absent, metadata,
                )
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
                length,
                separator,
                invalid,
            } => {
                let separator = self.value(separator);
                let call = Op::Call(callee, vec![source, separator]);
                let result = builder.emit(*block, call, metadata.clone())?;
                let zero = int(builder, *block, 0, metadata)?;
                let bad = Op::Compare(Compare::Ne, result[1], zero);
                let bad = one(builder, *block, bad, metadata)?;
                if let Some((Op::Text(text), _)) = builder.definition(separator)
                    && !text.is_empty()
                {
                    guard(builder, block, bad, invalid, metadata)?;
                    return Ok(vec![result[0]]);
                }
                // The helper counts nothing for an empty separator, which
                // matches between characters and at both ends.
                let mut empty = builder.block(&[], metadata.clone())?;
                let join = builder.block(&[Type::I64], metadata.clone())?;
                let edges = [Edge::new(empty, []), Edge::new(join, [result[0]])];
                let [yes, no] = edges;
                builder.terminate(*block, Terminator::Branch(bad, yes, no), metadata.clone())?;
                let bytes = one(builder, empty, Op::Len(separator), metadata)?;
                let bad = one(
                    builder,
                    empty,
                    Op::Compare(Compare::Ne, bytes, zero),
                    metadata,
                )?;
                guard(builder, &mut empty, bad, invalid, metadata)?;
                let call = Op::Call(length, vec![source]);
                let count = builder.emit(empty, call, metadata.clone())?;
                let bad = one(
                    builder,
                    empty,
                    Op::Compare(Compare::Ne, count[1], zero),
                    metadata,
                )?;
                guard(builder, &mut empty, bad, invalid, metadata)?;
                let two = int(builder, empty, 2, metadata)?;
                let count = one(builder, empty, Op::WrapAdd(count[0], two), metadata)?;
                let jump = Terminator::Jump(Edge::new(join, [count]));
                builder.terminate(empty, jump, metadata.clone())?;
                *block = join;
                Ok(builder.params(join)?.to_vec())
            }
            Operation::Compare {
                callee,
                rhs,
                op,
                invalid,
            } => {
                let rhs = self.value(rhs);
                if matches!(op, Compare::Eq | Compare::Ne) {
                    let other = match [source, rhs].map(|text| is_empty(builder, text)) {
                        [_, true] => Some(source),
                        [true, _] => Some(rhs),
                        _ => None,
                    };
                    if let Some(other) = other {
                        let bytes = one(builder, *block, Op::Len(other), metadata)?;
                        let zero = int(builder, *block, 0, metadata)?;
                        let holds = Op::Compare(op, bytes, zero);
                        return Ok(vec![one(builder, *block, holds, metadata)?]);
                    }
                }
                if matches!(op, Compare::Eq | Compare::Ne) {
                    let texts = [source, rhs];
                    let same = self.same_text(builder, block, callee, texts, invalid, metadata)?;
                    if op == Compare::Eq {
                        return Ok(vec![same]);
                    }
                    return Ok(vec![not(builder, *block, same, metadata)?]);
                }
                let call = Op::Call(callee, vec![source, rhs]);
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
    pub(super) fn schema(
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
        let lanes = 0..self.layouts().shape(item).width();
        self.read_lanes(builder, block, rows, item, lanes, at, invalid, metadata)
    }

    /// Read some lanes of row `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read_lanes(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        rows: ValueId,
        item: usize,
        range: std::ops::Range<usize>,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let access = self.access();
        let types = self.layouts().shape(item).types();
        let mut lanes = Vec::with_capacity(range.len());
        let places = places(&types);
        for position in range {
            let ty = types[position];
            let callee = match ty {
                Type::TEXT => access.text,
                Type::ROWS => self.nested().child,
                Type::F32 => self.nested().f32,
                Type::F64 => self.nested().f64,
                BUFFER => self.nested().span,
                Type::BYTES => self.nested().bytes,
                _ => access.word,
            };
            let place = places[position];
            let position = int(builder, *block, position as i64, metadata)?;
            let mut args = vec![rows, at, position];
            for word in place {
                args.push(int(builder, *block, word, metadata)?);
            }
            let call = Op::Call(callee, args);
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
        let types = shape.types();
        let places = places(&types);
        let types = types.into_iter().enumerate().skip(first);
        for ((position, ty), &value) in types.zip(values) {
            let (callee, site) = match ty {
                Type::TEXT => (access.set_text, refused),
                Type::ROWS => (self.nested().set_child, refused),
                BUFFER => (self.nested().set_span, refused),
                Type::BYTES => (self.nested().set_bytes, refused),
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
            let place = places[position];
            let position = int(builder, *block, position as i64, metadata)?;
            let mut args = vec![output, at, position, value];
            // The helpers of collections look up the lane.
            if !matches!(ty, Type::ROWS | BUFFER) {
                for word in place {
                    args.push(int(builder, *block, word, metadata)?);
                }
            }
            let call = Op::Call(callee, args);
            let stored = one(builder, *block, call, metadata)?;
            let bad = not(builder, *block, stored, metadata)?;
            guard(builder, block, bad, site, metadata)?;
        }
        Ok(())
    }

    /// The key in `slot` as the argument lanes of a helper for the table that
    /// the step `index` reads: `(text, word)`, or its own lanes if it is
    /// composite.
    fn key(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        index: usize,
        item: usize,
        slot: usize,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let row = self.layouts().shape(item);
        let shape = match &self.plan.slots[self.plan.steps[index].src] {
            Kind::Map(..) => row.field(0).0,
            _ => row,
        };
        let mut lanes = self.widen(builder, block, slot, shape, metadata)?;
        for lane in &mut lanes {
            // Rows hold a Bool as a word.
            if builder.ty(*lane) == Type::BOOL {
                let unit = int(builder, block, 1, metadata)?;
                let zero = int(builder, block, 0, metadata)?;
                *lane = one(builder, block, Op::Select(*lane, unit, zero), metadata)?;
            }
        }
        if self.layouts().is_composite(item) {
            return Ok(lanes);
        }
        let text = builder.ty(lanes[0]) == Type::TEXT;
        Ok(cell(builder, block, Some((text, lanes[0])), metadata)?.to_vec())
    }

    /// Update one key of a table: in place when nothing reads the old table
    /// again, and otherwise in a copy.
    #[allow(clippy::too_many_arguments)]
    fn change(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        (callee, keyed): (FunctionId, Option<[FunctionId; 2]>),
        item: usize,
        key: usize,
        update: Update,
        refused: SiteId,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let mut table = self.value(self.plan.steps[index].src);
        let shape = self.layouts().shape(item);
        // The key comes first; a table's value is the rest of its row.
        let (_, value_shape) = match shape {
            Shape::Product(fields) => (&fields[0], &fields[1]),
            _ => (shape, &Shape::Empty),
        };
        let (mut value, tag) = match update {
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
        others.extend(self.values(key));
        let at = self.after(index);
        let opened = self.opened(table, index);
        let mut owner = opened.or_else(|| self.takes(builder, table, &others, at));
        if owner.is_none() && self.replaces(builder, table, &others, at) {
            let mut live = vec![table];
            live.append(&mut others);
            if self.move_out(builder, block, &mut live, 0, at, true, refused, metadata)? {
                table = live[0];
                others = live.split_off(1);
                if let Some(value) = &mut value {
                    let count = value.len();
                    value.copy_from_slice(&others[..count]);
                }
                owner = self.takes(builder, table, &others, at);
            }
        }
        if owner.is_none() && self.layouts().small(item) {
            let Schema::Small(schema) = self.layouts().schema(item) else {
                unreachable!("small layout")
            };
            let mut args = vec![table, int(builder, *block, schema, metadata)?];
            args.extend(self.key(builder, *block, index, item, key, metadata)?);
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
        let key_lanes = self.key(builder, *block, index, item, key, metadata)?;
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
        let remove = |this: &Self, builder: &mut Builder<'_>, block: &mut BlockId| {
            let mut args = vec![taken];
            let callee = match keyed {
                Some([_, remove]) => {
                    args.extend(this.schema(builder, *block, item, metadata)?);
                    remove
                }
                None => this.nested().remove,
            };
            args.extend(&key_lanes);
            let call = Op::Call(callee, args);
            let result = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, result[1], refused, metadata)?;
            Ok::<_, Error>(result[0])
        };
        let Some(value) = value else {
            let result = remove(self, builder, block)?;
            self.collection_owners[owner].1 = result;
            return Ok(vec![result]);
        };
        // The lane where the value begins.
        let first = self.layouts().key(item);
        // A new value for a lane that was moved out moves in.
        let moved: Vec<_> = if opened.is_some() {
            self.moves_in(builder, table, (first, &value), &others, at)
        } else {
            vec![None; value.len()]
        };
        let place = |this: &Self, builder: &mut Builder<'_>, block: &mut BlockId| {
            let mut args = vec![taken];
            args.extend(this.schema(builder, *block, item, metadata)?);
            args.extend(&key_lanes);
            let callee = keyed.map_or(this.nested().place, |[place, _]| place);
            let call = Op::Call(callee, args);
            let result = builder.emit(*block, call, metadata.clone())?;
            guard(builder, block, result[2], refused, metadata)?;
            let sites = [refused, refused];
            let [mut table, row] = [result[0], result[1]];
            // The table, and what is left in place of each value it took.
            let mut results = vec![];
            for (at, (cell, moved)) in value.chunks(1).zip(&moved).enumerate() {
                if moved.is_some() {
                    let lane = int(builder, *block, (first + at) as i64, metadata)?;
                    let place = [table, row, lane, cell[0]];
                    let swapped = this.swap(builder, block, place, refused, metadata)?;
                    table = swapped[0];
                    results.push(swapped[1]);
                } else {
                    this.write_lanes(
                        builder,
                        block,
                        table,
                        shape,
                        first + at,
                        row,
                        cell,
                        sites,
                        metadata,
                    )?;
                }
            }
            results.insert(0, table);
            Ok::<_, Error>(results)
        };
        let owners: Vec<_> = std::iter::once(owner)
            .chain(moved.iter().copied().flatten())
            .collect();
        let Some(tag) = tag else {
            let results = place(self, builder, block)?;
            for (&owner, &result) in owners.iter().zip(&results) {
                self.collection_owners[owner].1 = result;
            }
            return Ok(results[..1].to_vec());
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
        let types: Vec<_> = owners
            .iter()
            .map(|&at| self.collection_owners[at].0)
            .collect();
        let join = builder.block(&types, metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(present, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        let inserted = place(self, builder, &mut yes)?;
        let mut removed = vec![remove(self, builder, &mut no)?];
        removed.extend(owners[1..].iter().map(|&at| self.collection_owners[at].1));
        for (end, results) in [(yes, inserted), (no, removed)] {
            let jump = Terminator::Jump(Edge::new(join, results));
            builder.terminate(end, jump, metadata.clone())?;
        }
        *block = join;
        let results = builder.params(join)?.to_vec();
        for (&owner, &result) in owners.iter().zip(&results) {
            self.collection_owners[owner].1 = result;
        }
        Ok(results[..1].to_vec())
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
        // The parts, and the lanes of the items that are written in place.
        let mut parts = Vec::new();
        for (&slot, items) in spec.parts.iter().zip(&spec.items) {
            match items {
                Some(items) => items
                    .iter()
                    .for_each(|&item| parts.extend(self.values(item))),
                None => parts.push(self.value(slot)),
            }
        }
        let at = self.after(index);
        let takes = |this: &Self, builder: &Builder<'_>, parts: &[ValueId]| {
            this.takes(builder, parts[0], &parts[1..], at)
        };
        let mut owner = takes(self, builder, &parts);
        if owner.is_none()
            && self.replaces(builder, parts[0], &parts[1..], at)
            && self.move_out(
                builder,
                block,
                &mut parts,
                0,
                at,
                true,
                spec.refused,
                metadata,
            )?
        {
            owner = takes(self, builder, &parts);
        }
        let mut parts = parts.into_iter();
        let first = &parts.next().expect("a list of parts");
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
        for items in &spec.items[1..] {
            let Some(items) = items else {
                let part = parts.next().expect("a part");
                let call = Op::Call(callee, vec![self.collection_owners[owner].1, part]);
                let result = builder.emit(*block, call, metadata.clone())?;
                guard(builder, block, result[1], spec.refused, metadata)?;
                self.collection_owners[owner].1 = result[0];
                continue;
            };
            for &item in *items {
                parts.by_ref().take(self.values(item).len()).for_each(drop);
            }
            let (grow, item, invalid) = spec.rows.expect("rows written in place");
            let before = self.collection_owners[owner].1;
            let mut at = one(builder, *block, Op::Len(before), metadata)?;
            let mut args = vec![before];
            args.extend(self.schema(builder, *block, item, metadata)?);
            args.push(int(builder, *block, items.len() as i64, metadata)?);
            let result = builder.emit(*block, Op::Call(grow, args), metadata.clone())?;
            guard(builder, block, result[1], spec.refused, metadata)?;
            self.collection_owners[owner].1 = result[0];
            for (nth, &slot) in items.iter().enumerate() {
                if nth != 0 {
                    let unit = int(builder, *block, 1, metadata)?;
                    at = one(builder, *block, Op::WrapAdd(at, unit), metadata)?;
                }
                let sites = [spec.refused, invalid];
                self.write_row(builder, block, (owner, item), at, slot, sites, metadata)?;
            }
        }
        Ok(vec![self.collection_owners[owner].1])
    }

    /// Whether two texts are equal. Most that differ have different lengths,
    /// which needs no call.
    pub(super) fn same_text(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        callee: FunctionId,
        texts: [ValueId; 2],
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let [left, right] = texts;
        let lengths = [
            one(builder, *block, Op::Len(left), metadata)?,
            one(builder, *block, Op::Len(right), metadata)?,
        ];
        let equal = Op::Compare(Compare::Eq, lengths[0], lengths[1]);
        let equal = one(builder, *block, equal, metadata)?;
        let mut compare = builder.block(&[], metadata.clone())?;
        let join = builder.block(&[Type::BOOL], metadata.clone())?;
        let edges = [Edge::new(compare, []), Edge::new(join, [equal])];
        let [yes, no] = edges;
        builder.terminate(*block, Terminator::Branch(equal, yes, no), metadata.clone())?;
        let call = Op::Call(callee, texts.to_vec());
        let result = builder.emit(compare, call, metadata.clone())?;
        let zero = int(builder, compare, 0, metadata)?;
        let bad = Op::Compare(Compare::Ne, result[1], zero);
        let bad = one(builder, compare, bad, metadata)?;
        guard(builder, &mut compare, bad, invalid, metadata)?;
        let same = Op::Compare(Compare::Eq, result[0], zero);
        let same = one(builder, compare, same, metadata)?;
        let jump = Terminator::Jump(Edge::new(join, [same]));
        builder.terminate(compare, jump, metadata.clone())?;
        *block = join;
        Ok(builder.params(join)?[0])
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

/// The words of a row, and the first word of the lane, for each lane.
fn places(types: &[Type]) -> Vec<[i64; 2]> {
    let words = |ty: &Type| i64::from(matches!(ty, Type::Buffer(_))) + 1;
    let width = types.iter().map(words).sum();
    let mut next = 0;
    let place = |ty| {
        let at = next;
        next += words(ty);
        [width, at]
    };
    types.iter().map(place).collect()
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
