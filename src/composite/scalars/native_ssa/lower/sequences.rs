//! Ordered Seq Int loops with static callback bodies and explicit owner moves.
use super::{Builder, Lowering, guard, guard_with_lane, one};
use crate::composite::scalars::ScalarOp;
use crate::composite::scalars::native_ssa::sequence::{BUFFER, Concat, Loop, Operation, Producer};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Math, Metadata, Op, SiteId, Terminator, Type, ValueId,
};

impl Lowering<'_> {
    pub(super) fn restore_collection_owners(&mut self, owners: &[(Type, ValueId)]) {
        self.collection_owners.truncate(owners.len());
        self.rebind_collection_owners(owners.iter().map(|&(_, value)| value));
    }

    fn rebind_collection_owners(&mut self, owners: impl IntoIterator<Item = ValueId>) {
        if self.collection_owners.is_empty() {
            return;
        }
        let owners: Vec<_> = owners.into_iter().collect();
        for slots in self.slots.iter_mut().flatten() {
            for value in slots {
                if let Some(index) = self
                    .collection_owners
                    .iter()
                    .position(|(_, owner)| owner == value)
                {
                    *value = owners[index];
                }
            }
        }
        for ((_, old), new) in self.collection_owners.iter_mut().zip(owners) {
            *old = new;
        }
    }

    pub(super) fn sequence(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Operation<'_>,
    ) -> Result<ValueId, Error> {
        let source_slot = self.plan.steps[index].src;
        let metadata = &self.steps[index].metadata;
        match op {
            Operation::Length => one(builder, *block, Op::Len(self.value(source_slot)), metadata),
            Operation::Index {
                get,
                offset,
                failure,
            } => {
                let offset = self.value(offset);
                let result = builder.emit(
                    *block,
                    Op::Call(get, vec![self.value(source_slot), offset]),
                    metadata.clone(),
                )?;
                let absent = one(builder, *block, Op::Const(Constant::Bool(false)), metadata)?;
                let bad = one(
                    builder,
                    *block,
                    Op::Compare(Compare::Eq, result[1], absent),
                    metadata,
                )?;
                guard_with_lane(builder, block, bad, failure, Some(offset), metadata)?;
                Ok(result[0])
            }
            Operation::Loop(spec) => self.sequence_loop(builder, block, index, source_slot, spec),
            Operation::Literal {
                items,
                allocation: (allocate, site),
                invalid_cursor,
            } => {
                let metadata = metadata.clone();
                let count = constant(builder, *block, items.len() as i64, &metadata)?;
                let output = self.allocate(builder, block, allocate, site, count, &metadata)?;
                for (offset, &item) in items.iter().enumerate() {
                    let at = constant(builder, *block, offset as i64, &metadata)?;
                    let value = self.value(item);
                    self.store(builder, block, output, at, value, invalid_cursor, &metadata)?;
                }
                Ok(self.collection_owners[output].1)
            }
            Operation::Concat(spec) => self.concat(builder, block, index, spec),
            Operation::CallbackInput | Operation::Deferred => {
                unreachable!("bound by the sequence loop or its fused reader")
            }
        }
    }

    fn sequence_loop(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        source_slot: usize,
        spec: Loop<'_>,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let input = self.value(source_slot);
        let zero = one(builder, *block, Op::Const(Constant::I64(0)), metadata)?;
        let unit = one(builder, *block, Op::Const(Constant::I64(1)), metadata)?;
        let result_owner = if let Some((allocate, site)) = spec.allocation {
            let len = one(builder, *block, Op::Len(input), metadata)?;
            let allocated =
                builder.emit(*block, Op::Call(allocate, vec![len]), metadata.clone())?;
            guard(builder, block, allocated[1], site, metadata)?;
            self.collection_owners.push((BUFFER, allocated[0]));
            Some(self.collection_owners.len() - 1)
        } else {
            None
        };
        let owner_count = self.collection_owners.len();
        let mut loop_types: Vec<_> = self.collection_owners.iter().map(|&(ty, _)| ty).collect();
        loop_types.push(Type::I64);
        let mut enter: Vec<_> = self
            .collection_owners
            .iter()
            .map(|&(_, value)| value)
            .collect();
        enter.push(zero);
        if let Some((_, seed)) = spec.state {
            loop_types.push(Type::I64);
            enter.push(self.value(seed));
        }
        let header = builder.block(&loop_types, metadata.clone())?;
        let mut work = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(header, enter)),
            metadata.clone(),
        )?;

        let params = builder.params(header)?.to_vec();
        let (carried, scalars) = params.split_at(owner_count);
        // Owner transfer to the loop header invalidates the original words.
        // These header parameters dominate the body and the single exit.
        self.rebind_collection_owners(carried.iter().copied());
        let input = self.value(source_slot);
        let lane = scalars[0];
        let len = one(builder, header, Op::Len(input), metadata)?;
        let more = one(
            builder,
            header,
            Op::Compare(Compare::Lt, lane, len),
            metadata,
        )?;
        builder.terminate(
            header,
            Terminator::Branch(more, Edge::new(work, []), Edge::new(done, [])),
            metadata.clone(),
        )?;
        // The header provides the exclusive upper bound; make the cursor's
        // nonnegative invariant explicit for the storage checker.
        let negative = one(
            builder,
            work,
            Op::Compare(Compare::Lt, lane, zero),
            metadata,
        )?;
        guard(builder, &mut work, negative, spec.invalid_cursor, metadata)?;
        let item = one(builder, work, Op::Load(input, lane), metadata)?;
        self.slots[spec.item] = Some(vec![item]);
        if let Some((state, _)) = spec.state {
            self.slots[state] = Some(vec![scalars[1]]);
        }
        work = self.region_steps(builder, work, spec.body.steps.clone())?;
        let next = self.value(spec.body.result);
        if let Some(owner) = result_owner {
            // A nested loop in the body moves owners to its own header.
            let output = self.collection_owners[owner].1;
            // The allocation succeeded with the input extent. Record its
            // exclusive upper bound separately for the storage checker.
            let output_len = one(builder, work, Op::Len(output), metadata)?;
            let outside = one(
                builder,
                work,
                Op::Compare(Compare::Ge, lane, output_len),
                metadata,
            )?;
            guard(builder, &mut work, outside, spec.invalid_cursor, metadata)?;
            one(builder, work, Op::Store(output, lane, next), metadata)?;
        }
        // A valid i64 span has a length below i64::MAX, so lane + 1 fits.
        let advance = one(builder, work, Op::WrapAdd(lane, unit), metadata)?;
        let mut back: Vec<_> = self.collection_owners.iter().map(|&(_, v)| v).collect();
        back.push(advance);
        if spec.state.is_some() {
            back.push(next);
        }
        builder.terminate(
            work,
            Terminator::Jump(Edge::new(header, back)),
            metadata.clone(),
        )?;
        self.rebind_collection_owners(carried.iter().copied());
        *block = done;
        Ok(result_owner.map_or_else(|| scalars[1], |owner| carried[owner]))
    }

    /// Allocate a fresh owner of `count` items and return its owner index.
    fn allocate(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        allocate: crate::native_ssa::FunctionId,
        site: SiteId,
        count: ValueId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let allocated = builder.emit(*block, Op::Call(allocate, vec![count]), metadata.clone())?;
        guard(builder, block, allocated[1], site, metadata)?;
        self.collection_owners.push((BUFFER, allocated[0]));
        Ok(self.collection_owners.len() - 1)
    }

    /// Store into the current binding of an owner after proving the offset
    /// lies inside its extent; the storage checker sees both bounds.
    #[allow(clippy::too_many_arguments)]
    fn store(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        owner: usize,
        at: ValueId,
        value: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let output = self.collection_owners[owner].1;
        let zero = constant(builder, *block, 0, metadata)?;
        let negative = one(
            builder,
            *block,
            Op::Compare(Compare::Lt, at, zero),
            metadata,
        )?;
        guard(builder, block, negative, invalid, metadata)?;
        let len = one(builder, *block, Op::Len(output), metadata)?;
        let outside = one(builder, *block, Op::Compare(Compare::Ge, at, len), metadata)?;
        guard(builder, block, outside, invalid, metadata)?;
        one(builder, *block, Op::Store(output, at, value), metadata)?;
        Ok(())
    }

    /// Run `body` once per item of the flat sequence in `source`, in order,
    /// carrying every live collection owner and the scalar `state` words.
    /// Bodies must not allocate; owners are rebound to the loop header.
    #[allow(clippy::too_many_arguments)]
    fn counted_loop(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        state: Vec<ValueId>,
        invalid: SiteId,
        metadata: &Metadata,
        mut body: impl FnMut(
            &mut Self,
            &mut Builder<'_>,
            &mut BlockId,
            ValueId,
            &[ValueId],
        ) -> Result<Vec<ValueId>, Error>,
    ) -> Result<Vec<ValueId>, Error> {
        let zero = constant(builder, *block, 0, metadata)?;
        let unit = constant(builder, *block, 1, metadata)?;
        let owner_count = self.collection_owners.len();
        let mut types: Vec<_> = self.collection_owners.iter().map(|&(ty, _)| ty).collect();
        types.extend(std::iter::repeat_n(Type::I64, 1 + state.len()));
        let mut enter: Vec<_> = self.collection_owners.iter().map(|&(_, v)| v).collect();
        enter.push(zero);
        enter.extend(&state);
        let header = builder.block(&types, metadata.clone())?;
        let mut work = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(header, enter)),
            metadata.clone(),
        )?;
        let params = builder.params(header)?.to_vec();
        let (carried, scalars) = params.split_at(owner_count);
        self.rebind_collection_owners(carried.iter().copied());
        let lane = scalars[0];
        let len = one(builder, header, Op::Len(self.value(source)), metadata)?;
        let more = one(
            builder,
            header,
            Op::Compare(Compare::Lt, lane, len),
            metadata,
        )?;
        builder.terminate(
            header,
            Terminator::Branch(more, Edge::new(work, []), Edge::new(done, [])),
            metadata.clone(),
        )?;
        let negative = one(
            builder,
            work,
            Op::Compare(Compare::Lt, lane, zero),
            metadata,
        )?;
        guard(builder, &mut work, negative, invalid, metadata)?;
        let next = body(self, builder, &mut work, lane, &scalars[1..])?;
        debug_assert_eq!(self.collection_owners.len(), owner_count);
        // A valid i64 span has a length below i64::MAX, so lane + 1 fits.
        let advance = one(builder, work, Op::WrapAdd(lane, unit), metadata)?;
        let mut back: Vec<_> = self.collection_owners.iter().map(|&(_, v)| v).collect();
        back.push(advance);
        back.extend(next);
        builder.terminate(
            work,
            Terminator::Jump(Edge::new(header, back)),
            metadata.clone(),
        )?;
        // Header parameters dominate the single exit.
        self.rebind_collection_owners(carried.iter().copied());
        *block = done;
        Ok(scalars[1..].to_vec())
    }

    /// Lower `range` and pass the sequence in `slot` to `consume` on every
    /// path. A lazy selection is consumed in each arm instead of joining
    /// buffer values; the join carries live owners and one Int word.
    fn tail_sequence(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        range: std::ops::Range<usize>,
        slot: usize,
        metadata: &Metadata,
        consume: &mut dyn FnMut(
            &mut Self,
            &mut Builder<'_>,
            &mut BlockId,
            usize,
        ) -> Result<Vec<ValueId>, Error>,
    ) -> Result<Vec<ValueId>, Error> {
        let select = (slot > range.start && slot == range.end)
            .then(|| &self.plan.steps[slot - 1])
            .and_then(|step| match &step.op {
                ScalarOp::Select { arms, lazy: true } => Some((step.src, arms)),
                _ => None,
            });
        let Some((condition, arms)) = select else {
            *block = self.region_steps(builder, *block, range)?;
            return consume(self, builder, block, slot);
        };
        *block = self.region_steps(builder, *block, range.start..arms[0].steps.start)?;
        let condition = self.value(condition);
        let owners = self.collection_owners.clone();
        let mut types: Vec<_> = owners.iter().map(|&(ty, _)| ty).collect();
        types.push(Type::I64);
        let join = builder.block(&types, metadata.clone())?;
        let yes = builder.block(&[], metadata.clone())?;
        let no = builder.block(&[], metadata.clone())?;
        builder.terminate(
            *block,
            Terminator::Branch(condition, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        for (arm, mut entry) in arms.iter().zip([yes, no]) {
            self.restore_collection_owners(&owners);
            let words = self.tail_sequence(
                builder,
                &mut entry,
                arm.steps.clone(),
                arm.result,
                metadata,
                consume,
            )?;
            let mut values: Vec<_> = self.collection_owners.iter().map(|&(_, v)| v).collect();
            values.extend(words);
            builder.terminate(
                entry,
                Terminator::Jump(Edge::new(join, values)),
                metadata.clone(),
            )?;
        }
        let params = builder.params(join)?.to_vec();
        let (carried, words) = params.split_at(owners.len());
        self.rebind_collection_owners(carried.iter().copied());
        *block = join;
        Ok(words.to_vec())
    }

    /// Copy the flat sequence in `source` into `output` starting at `at`.
    #[allow(clippy::too_many_arguments)]
    fn copy_into(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        source: usize,
        output: usize,
        at: ValueId,
        invalid: SiteId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let end = self.counted_loop(
            builder,
            block,
            source,
            vec![at],
            invalid,
            metadata,
            |this, builder, work, lane, state| {
                let value = one(builder, *work, Op::Load(this.value(source), lane), metadata)?;
                this.store(builder, work, output, state[0], value, invalid, metadata)?;
                let unit = constant(builder, *work, 1, metadata)?;
                // The store proved state[0] < len(output) <= i64::MAX.
                Ok(vec![one(
                    builder,
                    *work,
                    Op::WrapAdd(state[0], unit),
                    metadata,
                )?])
            },
        )?;
        Ok(end[0])
    }

    /// Fused `concatSeq`: measure every part in order, allocate once, then
    /// copy. A mapped producer runs its non-allocating body in both passes;
    /// any callback failure surfaces in the first pass at the same item.
    fn concat(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: Concat<'_>,
    ) -> Result<ValueId, Error> {
        let metadata = self.steps[index].metadata.clone();
        let (allocate, site) = spec.allocation;
        let invalid = spec.invalid_cursor;
        let measure = |builder: &mut Builder<'_>, block: &mut BlockId, total, part| {
            let len = one(builder, *block, Op::Len(part), &metadata)?;
            let sum = builder.emit(*block, Op::Checked(Math::Add, total, len), metadata.clone())?;
            guard(builder, block, sum[1], site, &metadata)?;
            Ok::<_, Error>(sum[0])
        };
        let zero = constant(builder, *block, 0, &metadata)?;
        let total = match spec.producer {
            Producer::Items(items) => {
                let mut total = zero;
                for &item in items {
                    total = measure(builder, block, total, self.value(item))?;
                }
                total
            }
            Producer::Map { source, item, body } => self.counted_loop(
                builder,
                block,
                source,
                vec![zero],
                invalid,
                &metadata,
                |this, builder, work, lane, state| {
                    let value = one(
                        builder,
                        *work,
                        Op::Load(this.value(source), lane),
                        &metadata,
                    )?;
                    this.slots[item] = Some(vec![value]);
                    let total = state[0];
                    this.tail_sequence(
                        builder,
                        work,
                        body.steps.clone(),
                        body.result,
                        &metadata,
                        &mut |this, builder, block, part| {
                            Ok(vec![measure(builder, block, total, this.value(part))?])
                        },
                    )
                },
            )?[0],
        };
        let output = self.allocate(builder, block, allocate, site, total, &metadata)?;
        match spec.producer {
            Producer::Items(items) => {
                let mut at = zero;
                for &item in items {
                    at = self.copy_into(builder, block, item, output, at, invalid, &metadata)?;
                }
            }
            Producer::Map { source, item, body } => {
                self.counted_loop(
                    builder,
                    block,
                    source,
                    vec![zero],
                    invalid,
                    &metadata,
                    |this, builder, work, lane, state| {
                        let value = one(
                            builder,
                            *work,
                            Op::Load(this.value(source), lane),
                            &metadata,
                        )?;
                        this.slots[item] = Some(vec![value]);
                        let at = state[0];
                        this.tail_sequence(
                            builder,
                            work,
                            body.steps.clone(),
                            body.result,
                            &metadata,
                            &mut |this, builder, block, part| {
                                let end = this.copy_into(
                                    builder, block, part, output, at, invalid, &metadata,
                                )?;
                                Ok(vec![end])
                            },
                        )
                    },
                )?;
            }
        }
        Ok(self.collection_owners[output].1)
    }
}

fn constant(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(builder, block, Op::Const(Constant::I64(value)), metadata)
}
