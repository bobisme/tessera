//! Emit structured tasks, task groups and channels. A call that waits may run
//! other tasks before it returns, on their own stacks. It reports a cancelled
//! task as a failure of the step, so the task leaves through its ordinary
//! failure path.
use super::effects::{aborted, call, integer};
use super::sequences::{in_bounds, scaled};
use super::{Builder, Lowering, one};
use crate::composite::scalars::{
    ScalarOp, Sum,
    native_ssa::{
        aggregate::{Case, Emit},
        concurrency::{Body, CLOSE, Collect, Group, Message, OPEN, Operation, Output},
        sequence::{Cell, Map},
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Metadata, Op, SiteId, Terminator, Type,
    ValueId, launcher::provider_wire::Op as Wire,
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
                unread,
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
                let ticket = self.start(builder, block, index, *give, *number, body, *failure)?;
                if *unread {
                    self.control(
                        builder,
                        block,
                        index,
                        *control,
                        Wire::DETACH,
                        ticket,
                        *failure,
                    )?;
                }
                Ok(vec![ticket])
            }
            Operation::Group(group) => self.group(builder, block, index, group),
            Operation::Bracket {
                give,
                number,
                parts,
                failure,
            } => {
                // The release takes its values first. If the row for the body is
                // then refused, the runtime releases as after a failed body.
                let [body, release] = parts.as_ref();
                self.start(builder, block, index, *give, number + 1, release, *failure)?;
                let row = self.capture_row(builder, block, index, body)?;
                let number = integer(builder, *block, *number, metadata)?;
                self.give(builder, block, index, *give, number, row, *failure)?;
                let value = self.collection_owners[row].1;
                let width = shape.width();
                self.row(builder, block, value, body.result, width, metadata)
            }
            Operation::Serve {
                serve,
                number,
                parts,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut args = vec![self.context(), site];
                for (at, body) in parts.iter().enumerate() {
                    let row = self.capture_row(builder, block, index, body)?;
                    args.push(integer(builder, *block, number + at, metadata)?);
                    args.push(self.collection_owners[row].1);
                }
                let served = builder.emit(*block, Op::Call(*serve, args), metadata.clone())?;
                aborted(builder, block, served[0], *failure, metadata)?;
                Ok(vec![served[1]])
            }
            Operation::RequestStop { request, failure } => {
                let site = integer(builder, *block, index, metadata)?;
                let args = vec![self.context(), site];
                call(builder, block, Op::Call(*request, args), *failure, metadata)?;
                Ok(vec![])
            }
            Operation::Outcome {
                outcome,
                message,
                failure,
            } => {
                let captured = self.task.expect("a release is a function of its own");
                let site = integer(builder, *block, index, metadata)?;
                let mut args = vec![self.context(), site, captured];
                args.extend(self.schema(builder, *block, message.item, metadata)?);
                let ended = builder.emit(*block, Op::Call(*outcome, args), metadata.clone())?;
                aborted(builder, block, ended[0], *failure, metadata)?;
                if matches!(self.plan.steps[index].op, ScalarOp::PairInput(op) if op.serves()) {
                    let width = shape.width();
                    return self.row(builder, block, ended[2], *message, width, metadata);
                }
                // The tag, the lanes of the value and whether it was cancelled.
                // Without a value the row is zero, and its lanes are inert.
                let width = shape.width() - 2;
                let value = self.row(builder, block, ended[2], *message, width, metadata)?;
                let [no, yes, stopped] = [0, 1, Wire::STOPPED as usize]
                    .map(|word| integer(builder, *block, word, metadata));
                let (no, yes, stopped) = (no?, yes?, stopped?);
                let mut emit = |op| one(builder, *block, op, metadata);
                let returned = emit(Op::Compare(Compare::Eq, ended[1], no))?;
                let tag = emit(Op::Select(returned, no, yes))?;
                let stopped = emit(Op::Compare(Compare::Eq, ended[1], stopped))?;
                Ok([vec![tag], value, vec![stopped]].concat())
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
                let (word, width) = (self.value(source), shape.width() - 1);
                // Without a value the row is zero, and its lanes are inert.
                let (present, value) = self.take(
                    builder, block, index, *take, word, *message, width, *failure,
                )?;
                Ok([vec![present], value].concat())
            }
            Operation::TakeUntil {
                control,
                take,
                deadline,
                message,
                failure,
            } => {
                let words = [self.value(source), self.value(*deadline)];
                let ended = self.phase(builder, block, index, *control, 0, words, *failure)?;
                // The value, and then two lanes for how the wait ended.
                let width = shape.width() - 3;
                let (present, value) = self.take(
                    builder, block, index, *take, words[0], *message, width, *failure,
                )?;
                let ended = how(builder, *block, ended, metadata)?;
                Ok([vec![present], value, ended].concat())
            }
            Operation::Drain {
                control,
                deadline,
                message,
                width,
                collect,
            } => {
                let words = [self.value(source), self.value(*deadline)];
                let (control, failure, row) = (*control, collect.failure, (*message, *width));
                let count = Wire::DRAIN;
                let count = self.phase(builder, block, index, control, count, words, failure)?;
                let results = self.drained(builder, block, index, control, *collect, row, count)?;
                let ended = Wire::ENDED;
                let ended = self.control(builder, block, index, control, ended, count, failure)?;
                Ok([vec![results], how(builder, *block, ended, metadata)?].concat())
            }
            Operation::Request {
                receive,
                limit,
                message,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let words = [self.value(source), self.value(*limit)];
                let mut args = vec![self.context(), site, words[0], words[1]];
                args.extend(self.schema(builder, *block, message.item, metadata)?);
                let taken = builder.emit(*block, Op::Call(*receive, args), metadata.clone())?;
                aborted(builder, block, taken[0], *failure, metadata)?;
                self.collection_owners.push((Type::ROWS, taken[2]));
                // The tag, the lanes of the request and the error. An Err comes
                // with a zero row, and an Ok with a zero error.
                let width = shape.width() - 2;
                let value = self.row(builder, block, taken[2], *message, width, metadata)?;
                Ok([vec![taken[0]], value, vec![taken[1]]].concat())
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

    /// Store the `count` messages that the runtime took, in their order.
    #[allow(clippy::too_many_arguments)]
    fn drained(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        control: FunctionId,
        collect: Collect,
        message: (Message, usize),
        count: ValueId,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let results = self.places(builder, block, collect.output, count, metadata)?;
        let owners = self.collection_owners.clone();
        let results = (results, owners[results].1);
        let floor = self.hold(owners.len());
        let header = builder.block(&[], metadata.clone())?;
        let again = || Terminator::Jump(Edge::new(header, []));
        builder.terminate(*block, again(), metadata.clone())?;
        *block = header;
        let zero = integer(builder, *block, 0, metadata)?;
        let (left, failure) = (Wire::LEFT, collect.failure);
        let left = self.control(builder, block, index, control, left, zero, failure)?;
        let mut more = fork(builder, block, Compare::Gt, left, zero, metadata)?;
        let place = one(builder, more, Op::WrapSub(count, left), metadata)?;
        self.store_result(
            builder,
            &mut more,
            index,
            collect,
            results,
            (message, 0),
            place,
        )?;
        builder.terminate(more, again(), metadata.clone())?;
        self.unhold(floor);
        Ok(results.1)
    }

    /// Start tasks and store their results until the runtime says that none is
    /// left. Results come in any order, so each has its place from the start.
    /// Nothing reads the places before all of them are written: a failure
    /// leaves the loop, which releases what is there.
    fn group(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        group: &Group<'a>,
    ) -> Result<Vec<ValueId>, Error> {
        let metadata = &self.steps[index].metadata;
        let source = self.plan.steps[index].src;
        let (control, failure) = (group.control, group.failure);
        let limit = match group.limit {
            Some(limit) => {
                let limit = self.value(limit);
                let check = Wire::CHECK;
                self.control(builder, block, index, control, check, limit, failure)?;
                limit
            }
            None => integer(builder, *block, group.bodies.len(), metadata)?,
        };
        let count = match group.item {
            Some((_, cell)) => self.item_count(builder, *block, source, cell, metadata)?,
            None => limit,
        };
        let site = integer(builder, *block, index, metadata)?;
        let args = vec![self.context(), site, self.value(group.named)];
        call(
            builder,
            block,
            Op::Call(group.rights, args),
            failure,
            metadata,
        )?;
        if let Some(deadline) = group.deadline {
            let (check, deadline) = (Wire::DEADLINE, self.value(deadline));
            self.control(builder, block, index, control, check, deadline, failure)?;
        }
        let results = self.places(builder, block, group.output, count, metadata)?;
        if group.brackets {
            let holds = Wire::HOLDS;
            self.control(builder, block, index, control, holds, limit, failure)?;
        }
        let open = [limit, count];
        self.phase(builder, block, index, control, Wire::OPEN, open, failure)?;

        // Every owner so far dominates the loop, which leaves it in place.
        let owners = self.collection_owners.clone();
        let results = (results, owners[results].1);
        let floor = self.hold(owners.len());
        let header = builder.block(&[], metadata.clone())?;
        let done = builder.block(&[], metadata.clone())?;
        let again = || Terminator::Jump(Edge::new(header, []));
        builder.terminate(*block, again(), metadata.clone())?;
        *block = header;
        let zero = integer(builder, *block, 0, metadata)?;
        let next = Wire::NEXT;
        let next = self.control(builder, block, index, control, next, zero, failure)?;
        let late = match group.deadline {
            Some(_) => {
                let late = one(
                    builder,
                    *block,
                    Op::Const(Constant::I64(Wire::LATE)),
                    metadata,
                )?;
                Some(fork(builder, block, Compare::Eq, next, late, metadata)?)
            }
            None => None,
        };
        // `n` starts item `n - 1`, and `-n` collects its result.
        let mut start = fork(builder, block, Compare::Gt, next, zero, metadata)?;
        let mut collect = fork(builder, block, Compare::Lt, next, zero, metadata)?;
        builder.terminate(
            *block,
            Terminator::Jump(Edge::new(done, [])),
            metadata.clone(),
        )?;
        let minus = Op::Const(Constant::I64(-1));
        let back = one(builder, start, minus.clone(), metadata)?;
        let item = one(builder, start, Op::WrapAdd(next, back), metadata)?;
        let back = one(builder, collect, minus, metadata)?;
        let place = one(builder, collect, Op::WrapMul(next, back), metadata)?;
        let place = one(builder, collect, Op::WrapAdd(place, back), metadata)?;

        let mut lane = 0;
        for (at, body) in group.bodies.iter().enumerate() {
            // The last body needs no test.
            let mut paths = [start, collect];
            if at + 1 < group.bodies.len() {
                for (path, (from, item)) in paths
                    .iter_mut()
                    .zip([(&mut start, item), (&mut collect, place)])
                {
                    let number = integer(builder, *from, at, metadata)?;
                    *path = fork(builder, from, Compare::Eq, item, number, metadata)?;
                }
            }
            let [mut start, mut collect] = paths;
            self.start_item(builder, &mut start, index, group, at, item)?;
            let result = ((body.result, body.shape.width()), lane);
            let to = group.collect();
            self.store_result(builder, &mut collect, index, to, results, result, place)?;
            for path in [start, collect] {
                builder.terminate(path, again(), metadata.clone())?;
            }
            lane += body.shape.width();
        }
        self.unhold(floor);
        *block = done;
        let prepared = &self.steps[index];
        let join = match late {
            Some(late) => {
                let types = prepared.shape.types();
                let join = self.begin_join(builder, types, prepared.join, metadata)?;
                Some((late, join, self.collection_owners.clone()))
            }
            None => None,
        };
        let values = match group.output {
            Output::Items(..) => vec![results.1],
            Output::Row(row) => self.row(builder, block, results.1, row, lane, metadata)?,
        };
        let Some((late, join, owners)) = join else {
            return Ok(values);
        };
        // Late, the places are released with what is in them.
        let cases = [
            (*block, SumCase::Some, values),
            (late, SumCase::None, vec![]),
        ];
        for (block, case, payload) in cases {
            let mut emit = Emit {
                builder,
                block,
                metadata,
            };
            let result = emit.tagged(&prepared.shape, &Case::Sum(case), payload)?;
            self.collection_owners = owners.clone();
            let at = self.after(index);
            self.enter_join(builder, block, &join, result, at, metadata)?;
        }
        *block = join.block;
        self.finish_join(builder, join)
    }

    /// Allocate a place for each result and return the position of the owner.
    fn places(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        output: Output,
        count: ValueId,
        metadata: &Metadata,
    ) -> Result<usize, Error> {
        match output {
            Output::Items(Cell::Row(row), _, refused) => {
                self.allocate_rows(builder, block, row, count, refused, metadata)
            }
            Output::Items(cell, allocate, refused) => {
                let words = if cell == Cell::Pair {
                    scaled(builder, block, count, 2, refused, metadata)?
                } else {
                    count
                };
                self.allocate(builder, block, allocate, refused, words, metadata)
            }
            Output::Row(row) => {
                let one = integer(builder, *block, 1, metadata)?;
                self.allocate_rows(builder, block, row.item, one, row.refused, metadata)
            }
        }
    }

    /// Start the task of one item. What this path acquires ends with it.
    fn start_item(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        group: &Group<'a>,
        at: usize,
        item: ValueId,
    ) -> Result<(), Error> {
        let metadata = &self.steps[index].metadata;
        let (body, owners) = (&group.bodies[at], self.collection_owners.clone());
        if let Some((slot, cell)) = group.item {
            let source = self.plan.steps[index].src;
            if matches!(cell, Cell::Int | Cell::Bool) {
                let items = self.value(source);
                in_bounds(builder, block, items, item, group.invalid, metadata)?;
            }
            let map = Map {
                source,
                cell,
                item: slot,
                body: body.block,
            };
            self.bind_item(builder, block, &map, item, group.invalid, metadata)?;
        }
        let (give, number) = (group.give, group.number + at);
        self.start(builder, block, index, give, number, body, group.failure)?;
        self.end_scope(*block, owners.len(), &[]);
        self.restore_collection_owners(&owners);
        Ok(())
    }

    /// Copy one value of the runtime to its place: an item of the result, or the
    /// lanes of its row from `first` on.
    #[allow(clippy::too_many_arguments)]
    fn store_result(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        collect: Collect,
        (owner, results): (usize, ValueId),
        ((message, width), first): ((Message, usize), usize),
        place: ValueId,
    ) -> Result<(), Error> {
        let metadata = &self.steps[index].metadata;
        let owners = self.collection_owners.clone();
        let (take, failure, invalid) = (collect.take, collect.failure, collect.invalid);
        let (_, value) = self.take(builder, block, index, take, place, message, width, failure)?;
        match collect.output {
            Output::Items(Cell::Row(row), _, refused) => {
                let (shape, sites) = (self.layouts().shape(row), [refused, invalid]);
                self.write_lanes(
                    builder, block, results, shape, first, place, &value, sites, metadata,
                )?;
            }
            Output::Items(cell, ..) => {
                if cell != Cell::Pair {
                    in_bounds(builder, block, results, place, invalid, metadata)?;
                }
                let to = (owner, cell);
                self.store_values(builder, block, to, place, &value, invalid, metadata)?;
            }
            Output::Row(row) => {
                let shape = self.layouts().shape(row.item);
                let sites = [row.refused, row.invalid];
                let only = integer(builder, *block, 0, metadata)?;
                self.write_lanes(
                    builder, block, results, shape, first, only, &value, sites, metadata,
                )?;
            }
        }
        self.end_scope(*block, owners.len(), &[]);
        self.restore_collection_owners(&owners);
        Ok(())
    }

    /// Hand a task its captured values and return what the runtime calls it.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        give: FunctionId,
        number: usize,
        body: &Body<'_>,
        failure: SiteId,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let row = self.capture_row(builder, block, index, body)?;
        let number = integer(builder, *block, number, metadata)?;
        self.give(builder, block, index, give, number, row, failure)
    }

    /// Copy what a body captures into one row and return the position of its
    /// owner.
    fn capture_row(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        body: &Body<'_>,
    ) -> Result<usize, Error> {
        let metadata = &self.steps[index].metadata;
        let slots = body.captures.iter();
        let captured: Vec<_> = slots.flat_map(|&slot| self.values(slot)).copied().collect();
        self.message(builder, block, body.captured, &captured, metadata)
    }

    /// Take a message: whether there is one, and the lanes of its value.
    #[allow(clippy::too_many_arguments)]
    fn take(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        take: FunctionId,
        word: ValueId,
        message: Message,
        width: usize,
        failure: SiteId,
    ) -> Result<(ValueId, Vec<ValueId>), Error> {
        let metadata = &self.steps[index].metadata;
        let site = integer(builder, *block, index, metadata)?;
        let mut args = vec![self.context(), site, word];
        args.extend(self.schema(builder, *block, message.item, metadata)?);
        let taken = builder.emit(*block, Op::Call(take, args), metadata.clone())?;
        aborted(builder, block, taken[0], failure, metadata)?;
        self.collection_owners.push((Type::ROWS, taken[2]));
        let value = self.row(builder, block, taken[2], message, width, metadata)?;
        Ok((taken[1], value))
    }

    /// An operation on one word.
    #[allow(clippy::too_many_arguments)]
    fn control(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        control: FunctionId,
        phase: u64,
        word: ValueId,
        failure: SiteId,
    ) -> Result<ValueId, Error> {
        let zero = integer(builder, *block, 0, &self.steps[index].metadata)?;
        let words = [word, zero];
        self.phase(builder, block, index, control, phase, words, failure)
    }

    /// An operation on two words.
    #[allow(clippy::too_many_arguments)]
    fn phase(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        control: FunctionId,
        phase: u64,
        [left, right]: [ValueId; 2],
        failure: SiteId,
    ) -> Result<ValueId, Error> {
        let metadata = &self.steps[index].metadata;
        let site = integer(builder, *block, index, metadata)?;
        let phase = integer(builder, *block, phase as usize, metadata)?;
        let args = vec![self.context(), site, phase, left, right];
        let [_, payload] = call(builder, block, Op::Call(control, args), failure, metadata)?;
        Ok(payload)
    }

    /// Copy lanes into one row and return the position of its owner.
    pub(super) fn message(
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
    pub(super) fn row(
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

    /// Define the function of a task. The runtime keeps the captured values
    /// until the function returns.
    pub(in crate::composite::scalars::native_ssa) fn task_body(
        &mut self,
        builder: &mut Builder<'_>,
        body: &'a Body<'a>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let mut block = builder.entry();
        let captured = builder.params(block)?[1];
        self.task = Some(captured);
        // So a `match` lends what it reads from this row. A release must not need
        // memory for the outcome before it does anything.
        self.ownership.borrowed.push(captured);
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

/// The lanes `timedOut` and `tied` of an operation with a deadline.
fn how(
    builder: &mut Builder<'_>,
    block: BlockId,
    ended: ValueId,
    metadata: &Metadata,
) -> Result<Vec<ValueId>, Error> {
    let mut is = |compare, with: u64| {
        let with = integer(builder, block, with as usize, metadata)?;
        one(builder, block, Op::Compare(compare, ended, with), metadata)
    };
    let timed_out = is(Compare::Ge, Wire::TIMED_OUT)?;
    let tied = is(Compare::Eq, Wire::TIED)?;
    let both = is(Compare::Eq, Wire::TIED + Wire::TIMED_OUT)?;
    let tied = one(builder, block, Op::Select(tied, tied, both), metadata)?;
    Ok(vec![timed_out, tied])
}

/// Leave `block` for the returned block where the comparison holds, and go on
/// in `block` where it does not.
fn fork(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    compare: Compare,
    left: ValueId,
    right: ValueId,
    metadata: &Metadata,
) -> Result<BlockId, Error> {
    let holds = one(builder, *block, Op::Compare(compare, left, right), metadata)?;
    let [yes, no] = [
        builder.block(&[], metadata.clone())?,
        builder.block(&[], metadata.clone())?,
    ];
    let branch = Terminator::Branch(holds, Edge::new(yes, []), Edge::new(no, []));
    builder.terminate(*block, branch, metadata.clone())?;
    *block = no;
    Ok(yes)
}
