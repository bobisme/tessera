//! Emit the call of a function that calls itself or is compiled once.
use super::{Builder, Lowering, guard, joins, one};
use crate::composite::scalars::native_ssa::recursive_calls::{Call, From, Passed};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId, groups::LAST,
};
use std::collections::{BTreeMap, BTreeSet};

impl Lowering<'_> {
    /// Own the arguments that the caller handed over.
    pub(in crate::composite::scalars::native_ssa) fn take_arguments(
        &mut self,
        builder: &Builder<'_>,
        taken: &BTreeSet<ValueId>,
    ) {
        let taken = taken.iter().map(|&value| (builder.ty(value), value));
        self.collection_owners.extend(taken);
        // Slot 0 holds the first argument from the start. Name it as a holder,
        // so that a later read of the slot keeps the owner.
        if let Some(first) = self.slots[0].take() {
            self.define(builder, 0, first);
        }
    }

    pub(in crate::composite::scalars::native_ssa) fn passed(&mut self) -> BTreeMap<usize, Passed> {
        std::mem::take(&mut self.passed)
    }

    /// Pass the arguments and the depth, and own what comes back.
    pub(super) fn recursive_call(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        call: &Call<'_>,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = self.steps[index].metadata.clone();
        let inside = matches!(call.from, From::Inside { .. });
        let (depth, sites) = match call.from {
            From::Once { sites } => (None, sites),
            From::Outside {
                ready,
                refused,
                sites,
            } => {
                let no_stack = one(builder, *block, Op::Call(ready, vec![]), &metadata)?;
                guard(builder, block, no_stack, refused, &metadata)?;
                let zero = one(builder, *block, Op::Const(Constant::I64(0)), &metadata)?;
                (Some(zero), sites)
            }
            From::Inside { .. } => (Some(self.deeper(builder, block, call, &metadata)?), None),
        };
        let mut args = Vec::new();
        for &slot in call.args {
            args.extend(self.values(slot));
        }
        let gone = self.hand_over(builder, block, index, call, &mut args, &metadata)?;
        args.extend(depth);
        let gone = if inside {
            self.release_early(builder, *block, index, &args, gone)
        } else {
            gone
        };
        let success = builder.block(&call.results, metadata.clone())?;
        let term = Terminator::TryCall {
            callee: call.callee,
            args,
            success,
            cleanup: None,
            sites,
        };
        builder.terminate(*block, term, metadata.clone())?;
        *block = success;
        let values = builder.params(success)?.to_vec();
        for at in gone {
            let empty = Op::EmptyOwner(self.collection_owners[at].0);
            self.collection_owners[at].1 = one(builder, success, empty, &metadata)?;
        }
        for (&ty, &value) in call.results.iter().zip(&values) {
            if matches!(ty, Type::Buffer(_)) {
                self.collection_owners.push((ty, value));
            }
        }
        if let Some(check) = &call.lengths {
            let lanes = values.iter().copied().enumerate().collect();
            self.compare(builder, block, check, &check.parts, &lanes, &metadata)?;
        }
        Ok(values)
    }

    /// Check the depth and the room on the stack, and return the next depth.
    fn deeper(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        call: &Call<'_>,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let From::Inside { room, deep, full } = call.from else {
            unreachable!("a call from inside");
        };
        let own = self
            .params
            .last()
            .expect("a recursive function has a depth")[0];
        let last = one(builder, *block, Op::Const(Constant::I64(LAST)), metadata)?;
        let less = one(
            builder,
            *block,
            Op::Compare(Compare::Lt, own, last),
            metadata,
        )?;
        let next = builder.block(&[], metadata.clone())?;
        let stop = builder.block(&[], metadata.clone())?;
        // The verifier looks for this branch.
        let branch = Terminator::Branch(less, Edge::new(next, []), Edge::new(stop, []));
        builder.terminate(*block, branch, metadata.clone())?;
        let fail = |site, lane| Terminator::Fail { site, lane };
        builder.terminate(stop, fail(deep, None), metadata.clone())?;
        let step = one(builder, next, Op::Const(Constant::I64(1)), metadata)?;
        let deeper = one(builder, next, Op::WrapAdd(own, step), metadata)?;
        let no_room = one(builder, next, Op::Call(room, vec![]), metadata)?;
        let enter = builder.block(&[], metadata.clone())?;
        let stop = builder.block(&[], metadata.clone())?;
        let branch = Terminator::Branch(no_room, Edge::new(stop, []), Edge::new(enter, []));
        builder.terminate(next, branch, metadata.clone())?;
        // The first call is number 1, so this many are open.
        builder.terminate(stop, fail(full, Some(deeper)), metadata.clone())?;
        *block = enter;
        Ok(deeper)
    }

    /// Make an owner of each argument that the function takes over. Returns the
    /// positions of the owners that the caller gives away.
    fn hand_over(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        call: &Call<'_>,
        args: &mut [ValueId],
        metadata: &Metadata,
    ) -> Result<BTreeSet<usize>, Error> {
        let at = self.after(index);
        let given = args.to_vec();
        let mut gone = BTreeSet::new();
        for (lane, _) in call.takes.iter().enumerate().filter(|(_, takes)| **takes) {
            let value = given[lane];
            if matches!(call.from, From::Inside { .. }) {
                let given = self.identity(value);
                if !self.params.iter().flatten().any(|&own| own == given) {
                    self.passed
                        .entry(call.function)
                        .or_default()
                        .new
                        .insert(lane);
                }
            }
            let mut others = given.clone();
            others.remove(lane);
            if let Some(owner) = self.takes(builder, value, &others, at) {
                gone.insert(owner);
                continue;
            }
            if matches!(call.from, From::Inside { .. }) && !joins::constant(builder, value) {
                self.passed
                    .entry(call.function)
                    .or_default()
                    .kept
                    .insert(lane);
            }
            let copy = call.copy.expect("a copy for what is taken");
            args[lane] = copy.emit(builder, block, value, builder.ty(value), metadata)?;
        }
        Ok(gone)
    }

    /// End the owners that nothing reads again here, and not when the call is
    /// back. Returns them with those that are `gone` already.
    fn release_early(
        &mut self,
        builder: &Builder<'_>,
        block: BlockId,
        index: usize,
        args: &[ValueId],
        mut gone: BTreeSet<usize>,
    ) -> BTreeSet<usize> {
        let at = self.after(index);
        let mut ended = Vec::new();
        for (position, &(_, owner)) in self.collection_owners.iter().enumerate() {
            // Without a holder, no step tells whether something reads it later:
            // an argument that no slot holds yet, for example.
            let held = self.holders(self.identity(owner)).next().is_some();
            if held
                && !gone.contains(&position)
                && self.takes(builder, owner, args, at) == Some(position)
                && !super::is_empty(builder, owner)
            {
                ended.push(owner);
                gone.insert(position);
            }
        }
        if !ended.is_empty() {
            self.scope_ends.entry(block).or_default().extend(ended);
        }
        gone
    }
}
