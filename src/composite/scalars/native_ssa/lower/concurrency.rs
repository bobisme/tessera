//! Emit structured tasks and channels. A call that waits may run other tasks
//! before it returns, on their own stacks. It reports a cancelled task as a
//! failure of the step, so the task leaves through its ordinary failure path.
use super::effects::{aborted, call, integer};
use super::{Builder, Lowering};
use crate::composite::scalars::{
    ScalarOp, Sum,
    native_ssa::{
        aggregate::{Case, Emit},
        concurrency::{Body, CLOSE, Message, OPEN, Operation},
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Edge, Error, FunctionId, Metadata, Op, SiteId, Terminator, Type, ValueId,
};

impl<'a> Lowering<'a> {
    pub(super) fn concurrency(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: &'a Operation<'a>,
    ) -> Result<Vec<ValueId>, Error> {
        let source = self.plan.steps[index].src;
        let prepared = &self.steps[index];
        let metadata = &prepared.metadata;
        let shape = &prepared.shape;
        match op {
            Operation::Scope {
                control,
                body,
                failure,
            } => {
                let word = integer(builder, *block, 0, metadata)?;
                self.control(builder, block, index, *control, OPEN, word, *failure)?;
                // An early return ends the scope's body, not the scope.
                let steps = &self.plan.steps[body.steps.clone()];
                let leaves = steps
                    .iter()
                    .any(|step| matches!(step.op, ScalarOp::Sum(Sum::Propagate)));
                let value = if leaves {
                    self.result_boundary(builder, block, body, shape, prepared.join, metadata)?
                } else {
                    *block = self.region_steps(builder, *block, body.steps.clone())?;
                    self.widen(builder, *block, body.result, shape, metadata)?
                };
                // Closing runs every child to its end and reports a failure.
                self.control(builder, block, index, *control, CLOSE, word, *failure)?;
                Ok(value)
            }
            Operation::Spawn {
                control,
                rights,
                give,
                number,
                receivers,
                body,
                failure,
            } => {
                let context = self.context();
                let site = integer(builder, *block, index, metadata)?;
                let args = vec![context, site, self.value(source)];
                call(builder, block, Op::Call(*rights, args), *failure, metadata)?;
                for &slot in receivers {
                    let receiver = self.value(slot);
                    self.control(builder, block, index, *control, 0, receiver, *failure)?;
                }
                let captured = body
                    .captures
                    .iter()
                    .flat_map(|&slot| self.values(slot))
                    .copied()
                    .collect::<Vec<_>>();
                let row = self.message(builder, block, body.captured, &captured, metadata)?;
                let number = integer(builder, *block, *number, metadata)?;
                let ticket = self.give(builder, block, index, *give, number, row, *failure)?;
                Ok(vec![ticket])
            }
            Operation::Send {
                give,
                value,
                message,
                failure,
            } => {
                let endpoint = self.value(source);
                let err = Case::Sum(SumCase::Err);
                let payload = shape.alternative(&err).1;
                let value = self.widen(builder, *block, *value, payload, metadata)?;
                let row = self.message(builder, block, *message, &value, metadata)?;
                let closed = self.give(builder, block, index, *give, endpoint, row, *failure)?;
                let join = self.begin_join(builder, shape.types(), prepared.join, metadata)?;
                let sent = builder.block(&[], metadata.clone())?;
                let refused = builder.block(&[], metadata.clone())?;
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let committed = emit.tag_test(closed, 0)?;
                builder.terminate(
                    *block,
                    Terminator::Branch(committed, Edge::new(sent, []), Edge::new(refused, [])),
                    metadata.clone(),
                )?;
                let owners = self.collection_owners.clone();
                // The sender still holds the value that the row copied.
                let cases = [
                    (sent, Case::Sum(SumCase::Ok), vec![]),
                    (refused, err, value),
                ];
                for (block, case, payload) in cases {
                    let mut emit = Emit {
                        builder,
                        block,
                        metadata,
                    };
                    let result = emit.tagged(shape, &case, payload)?;
                    self.collection_owners = owners.clone();
                    let at = self.after(index);
                    self.enter_join(builder, block, &join, result, at, metadata)?;
                }
                *block = join.block;
                self.finish_join(builder, join)
            }
            Operation::Take {
                take,
                message,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut args = vec![self.context(), site, self.value(source)];
                args.extend(self.schema(builder, *block, message.item, metadata)?);
                let taken = builder.emit(*block, Op::Call(*take, args), metadata.clone())?;
                aborted(builder, block, taken[0], *failure, metadata)?;
                self.collection_owners.push((Type::ROWS, taken[2]));
                // Without a value the row is zero, and its lanes are inert.
                let mut lanes = vec![taken[1]];
                let width = shape.width() - 1;
                lanes.extend(self.row(builder, block, taken[2], *message, width, metadata)?);
                Ok(lanes)
            }
            Operation::Word {
                control,
                operand,
                failure,
            } => {
                let word = if *operand {
                    self.value(source)
                } else {
                    integer(builder, *block, 0, metadata)?
                };
                let result = self.control(builder, block, index, *control, 0, word, *failure)?;
                // Both ends of a channel have its number.
                Ok(vec![result; shape.width()])
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn control(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        control: FunctionId,
        phase: usize,
        word: ValueId,
        failure: SiteId,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let site = integer(builder, *block, index, metadata)?;
        let phase = integer(builder, *block, phase, metadata)?;
        let zero = integer(builder, *block, 0, metadata)?;
        let args = vec![self.context(), site, phase, word, zero];
        let [_, payload] = call(builder, block, Op::Call(control, args), failure, metadata)?;
        Ok(payload)
    }

    /// Copy lanes into one row and return the position of its owner.
    fn message(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        message: Message,
        values: &[ValueId],
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        let one = integer(builder, *block, 1, metadata)?;
        let refused = message.refused;
        let owner = self.allocate_rows(builder, block, message.item, one, refused, metadata)?;
        let shape = self.layouts().shape(message.item);
        let row = self.collection_owners[owner].1;
        let at = integer(builder, *block, 0, metadata)?;
        let sites = [refused, message.invalid];
        self.write_lanes(builder, block, row, shape, 0, at, values, sites, metadata)?;
        Ok(owner)
    }

    /// Hand a message to the runtime. What it returns takes the message's
    /// place: nothing, or the message that a closed channel refused.
    #[allow(clippy::too_many_arguments)]
    fn give(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        give: FunctionId,
        word: ValueId,
        owner: usize,
        failure: SiteId,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let site = integer(builder, *block, index, metadata)?;
        let row = self.collection_owners[owner].1;
        let args = vec![self.context(), site, word, row];
        let given = builder.emit(*block, Op::Call(give, args), metadata.clone())?;
        self.collection_owners[owner].1 = given[2];
        aborted(builder, block, given[0], failure, metadata)?;
        Ok(given[1])
    }

    /// The first `width` lanes of a row, which borrow from it.
    fn row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        row: ValueId,
        message: Message,
        width: usize,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        if width == 0 {
            return Ok(vec![]);
        }
        let at = integer(builder, *block, 0, metadata)?;
        self.read_row(
            builder,
            block,
            row,
            message.item,
            at,
            message.invalid,
            metadata,
        )
    }

    /// Define the function of a spawned task. The runtime keeps the captured
    /// values until the function returns.
    pub(in crate::composite::scalars::native_ssa) fn task_body(
        &mut self,
        builder: &mut Builder<'_>,
        body: &'a Body<'a>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let mut block = builder.entry();
        let captured = builder.params(block)?[1];
        let widths: Vec<_> = (body.captures.iter())
            .map(|&slot| self.shape(slot).width())
            .collect();
        let width = widths.iter().sum();
        let lanes = self.row(
            builder,
            &mut block,
            captured,
            body.captured,
            width,
            metadata,
        )?;
        let mut lanes = lanes.into_iter();
        for (&slot, width) in body.captures.iter().zip(widths) {
            let values = lanes.by_ref().take(width).collect();
            self.define(builder, slot, values);
        }
        let copy = Some(body.copy);
        let value =
            self.result_boundary(builder, &mut block, body.block, &body.shape, copy, metadata)?;
        let owner = self.message(builder, &mut block, body.result, &value, metadata)?;
        let row = self.collection_owners[owner].1;
        builder.terminate(block, Terminator::Return(vec![row]), metadata.clone())
    }
}
