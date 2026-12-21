//! Ordered Seq Int loops with static callback bodies and explicit owner moves.
use super::{Builder, Lowering, guard, guard_with_lane, one};
use crate::composite::scalars::native_ssa::sequence::{BUFFER, Loop, Operation};
use crate::native_ssa::{BlockId, Compare, Constant, Edge, Error, Op, Terminator, Type, ValueId};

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
        let source = self.value(source_slot);
        let metadata = &self.steps[index].metadata;
        match op {
            Operation::Length => one(builder, *block, Op::Len(source), metadata),
            Operation::Index {
                get,
                offset,
                failure,
            } => {
                let offset = self.value(offset);
                let result = builder.emit(
                    *block,
                    Op::Call(get, vec![source, offset]),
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
            Operation::CallbackInput => unreachable!("bound by the sequence loop"),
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
            let output = carried[owner];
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
        let mut back = carried.to_vec();
        back.push(advance);
        if spec.state.is_some() {
            back.push(next);
        }
        builder.terminate(
            work,
            Terminator::Jump(Edge::new(header, back)),
            metadata.clone(),
        )?;
        *block = done;
        Ok(result_owner.map_or_else(|| scalars[1], |owner| carried[owner]))
    }
}
