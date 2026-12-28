use super::{Lowering, guard, joins::Join, one};
use crate::composite::scalars::{
    ScalarOp,
    native_ssa::{
        aggregate::{Case, Emit, Shape},
        effects::{Action, COUNTED, METER_STEP, WORD_TOO_LONG},
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Metadata, Op, SiteId, Terminator, Type,
    ValueId, builder::Builder,
};

impl Lowering<'_> {
    pub(super) fn meter_step(
        &self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        control: FunctionId,
        failure: SiteId,
    ) -> Result<(), Error> {
        let metadata = &self.steps[index].metadata;
        let context = self.context();
        let site = integer(builder, *block, index, metadata)?;
        let meter = integer(builder, *block, METER_STEP as usize, metadata)?;
        let zero = integer(builder, *block, 0, metadata)?;
        call(
            builder,
            block,
            Op::Call(control, vec![context, site, meter, zero, zero]),
            failure,
            metadata,
        )?;
        Ok(())
    }

    pub(super) fn effect(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        op: Action,
    ) -> Result<Vec<ValueId>, Error> {
        let step = &self.plan.steps[index];
        let source = step.src;
        let prepared = &self.steps[index];
        let metadata = &prepared.metadata;
        let shape = &prepared.shape;
        let context = self.context();
        let word = |payload| {
            if shape.width() == 0 {
                vec![]
            } else {
                vec![payload]
            }
        };
        match op {
            Action::Host {
                function,
                args,
                modeled,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut words = vec![context, site];
                words.extend(args.into_iter().flatten().map(|slot| self.value(slot)));
                let [status, payload] =
                    call(builder, block, Op::Call(function, words), failure, metadata)?;
                if modeled {
                    let ok = shape.alternative(&Case::Sum(SumCase::Ok)).1;
                    let ok = if ok.width() == 0 {
                        vec![]
                    } else {
                        vec![payload]
                    };
                    result(builder, *block, shape, status, ok, payload, metadata)
                } else if matches!(shape, Shape::Tagged(_)) {
                    // It has stopped the program if there was an error.
                    let ok = Case::Sum(SumCase::Ok);
                    Emit {
                        builder,
                        block: *block,
                        metadata,
                    }
                    .tagged(shape, &ok, vec![])
                } else {
                    Ok(word(payload))
                }
            }
            Action::Acquire {
                function,
                args,
                owner,
                scoped,
                implied,
                modeled,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut words = vec![context, site];
                if scoped {
                    words.push(one(builder, *block, Op::EmptyText, metadata)?);
                }
                // A stream has several lanes.
                words.extend(
                    args.into_iter()
                        .flatten()
                        .flat_map(|slot| self.values(slot)),
                );
                if let Some(word) = implied {
                    words.push(integer(builder, *block, word, metadata)?);
                }
                let call = Op::Call(function, words);
                let [status, payload, value] = builder
                    .emit(*block, call, metadata.clone())?
                    .try_into()
                    .expect("owned effect transport signature");
                aborted(builder, block, status, failure, metadata)?;
                self.collection_owners.push((owner, value));
                // Ok is 0 with no error; Err is 1 with an empty owner. These
                // are already the lanes of the Result.
                Ok(if modeled {
                    vec![status, value, payload]
                } else if matches!(shape, Shape::Tagged(_)) {
                    let zero = integer(builder, *block, 0, metadata)?;
                    vec![zero, value, zero]
                } else {
                    vec![value]
                })
            }
            Action::Stream {
                function,
                count,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let [path, count] = [source, count].map(|slot| self.value(slot));
                let check = Op::Call(function, vec![context, site, path, count]);
                call(builder, block, check, failure, metadata)?;
                Ok(vec![path, count, site])
            }
            Action::CancelStream => Ok(vec![]),
            Action::Count {
                function,
                limits,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut words = vec![context, site];
                words.extend(self.values(source));
                words.extend(self.values(limits));
                let call = Op::Call(function, words);
                let [status, payload, counts] = builder
                    .emit(*block, call, metadata.clone())?
                    .try_into()
                    .expect("word count transport signature");
                aborted(builder, block, status, failure, metadata)?;
                self.collection_owners.push((Type::ROWS, counts));
                // Lanes of Result (Result (Map String Int) Bool) IOError. The
                // tag of the inner Result stays zero in an outer Err.
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let zero = emit.one(Op::Const(Constant::I64(0)))?;
                let one = emit.one(Op::Const(Constant::I64(1)))?;
                let no = emit.one(Op::Const(Constant::Bool(false)))?;
                let ok = emit.tag_test(status, 0)?;
                let counted = emit.tag_test(payload, COUNTED as usize)?;
                let limited = emit.one(Op::Select(counted, zero, one))?;
                let limited = emit.one(Op::Select(ok, limited, zero))?;
                let long = emit.tag_test(payload, WORD_TOO_LONG as usize)?;
                let long = emit.one(Op::Select(ok, long, no))?;
                let error = emit.one(Op::Select(ok, zero, payload))?;
                Ok(vec![status, limited, counts, long, error])
            }
            Action::Find { function, failure } => {
                let site = integer(builder, *block, index, metadata)?;
                let call = Op::Call(function, vec![context, site, self.value(source)]);
                let [status, payload, text] = builder
                    .emit(*block, call, metadata.clone())?
                    .try_into()
                    .expect("owned effect transport signature");
                aborted(builder, block, status, failure, metadata)?;
                self.collection_owners.push((Type::TEXT, text));
                // Lanes of Result (Option NativeString) IOError. The tag of the
                // Option stays zero in an Err, and the error in an Ok.
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let zero = emit.one(Op::Const(Constant::I64(0)))?;
                let ok = emit.tag_test(status, 0)?;
                let some = emit.one(Op::Select(ok, payload, zero))?;
                let error = emit.one(Op::Select(ok, zero, payload))?;
                Ok(vec![status, some, text, error])
            }
            Action::Ask {
                control,
                word: argument,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let zero = integer(builder, *block, 0, metadata)?;
                let argument = argument.map_or(zero, |slot| self.value(slot));
                // The first word is a phase, never an operand.
                let ask = Op::Call(control, vec![context, site, zero, argument, zero]);
                let [_, payload] = call(builder, block, ask, failure, metadata)?;
                Ok(word(payload))
            }
            Action::Name { function, failure } => {
                let site = integer(builder, *block, index, metadata)?;
                let zero = integer(builder, *block, 0, metadata)?;
                let call = Op::Call(function, vec![context, site, self.value(source), zero]);
                let [status, _, name] = builder
                    .emit(*block, call, metadata.clone())?
                    .try_into()
                    .expect("owned effect transport signature");
                aborted(builder, block, status, failure, metadata)?;
                self.collection_owners.push((Type::TEXT, name));
                Ok(vec![name])
            }
            Action::Paths {
                function,
                child,
                modeled,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut args = vec![context, site, self.value(source)];
                args.extend(child.map(|child| self.value(child)));
                let [status, error, text] = builder
                    .emit(*block, Op::Call(function, args), metadata.clone())?
                    .try_into()
                    .expect("owned effect transport signature");
                aborted(builder, block, status, failure, metadata)?;
                self.collection_owners.push((Type::TEXT, text));
                Ok(if modeled {
                    vec![status, text, error]
                } else {
                    vec![text]
                })
            }
            Action::Decode { function, failure } => {
                let site = integer(builder, *block, index, metadata)?;
                let text = self.value(source);
                let call = Op::Call(function, vec![context, site, text]);
                let [status, error, text] = builder
                    .emit(*block, call, metadata.clone())?
                    .try_into()
                    .expect("decode transport signature");
                aborted(builder, block, status, failure, metadata)?;
                Ok(vec![status, text, error])
            }
            Action::Control { control, failure } => {
                let site = integer(builder, *block, index, metadata)?;
                let zero = integer(builder, *block, 0, metadata)?;
                let args = vec![context, site, zero, self.value(source), zero];
                let [status, payload] =
                    call(builder, block, Op::Call(control, args), failure, metadata)?;
                if matches!(shape, Shape::Tagged(_)) {
                    let ok = shape.alternative(&Case::Sum(SumCase::Ok)).1;
                    let ok = if ok.width() == 0 {
                        vec![]
                    } else {
                        vec![payload]
                    };
                    result(builder, *block, shape, status, ok, payload, metadata)
                } else {
                    Ok(word(payload))
                }
            }
            Action::Open {
                function,
                control,
                failure,
            } => {
                let ScalarOp::WithFile { body, .. } = &step.op else {
                    unreachable!("typed file scope")
                };
                let copy = prepared.join;
                let site = integer(builder, *block, index, metadata)?;
                let args = vec![context, site, self.value(source)];
                let [status, error] =
                    call(builder, block, Op::Call(function, args), failure, metadata)?;
                let join = self.begin_join(builder, shape.types(), copy, metadata)?;
                let owners = self.collection_owners.clone();
                let [mut end, rejected] = self.on_success(builder, *block, status, metadata)?;
                self.reject(builder, rejected, shape, error, &join, metadata)?;
                self.restore_collection_owners(&owners);

                // The lexical Result boundary catches callback `?` before
                // finalizing the scope. Checked failures unwind at invocation.
                let value = self.result_boundary(builder, &mut end, body, shape, copy, metadata)?;
                let error_lane = shape.alternative(&Case::Sum(SumCase::Err)).2.start;
                let close = integer(builder, end, 1, metadata)?;
                let args = vec![context, site, close, value[0], value[error_lane]];
                let [status, error] = call(
                    builder,
                    &mut end,
                    Op::Call(control, args),
                    failure,
                    metadata,
                )?;
                // The callback failed, or closing did. Neither publishes the
                // callback's value, whose owners end here.
                let [closed, failed] = self.on_success(builder, end, status, metadata)?;
                let owners = self.collection_owners.clone();
                self.enter_join(builder, closed, &join, value, None, metadata)?;
                self.collection_owners = owners;
                self.reject(builder, failed, shape, error, &join, metadata)?;
                *block = join.block;
                self.finish_join(builder, join)
            }
        }
    }

    /// The invocation, passed after the arguments of the entry.
    pub(super) fn context(&self) -> ValueId {
        self.params[self.plan.inputs.len()][0]
    }

    /// Branch to a block for success and a block for a modeled failure.
    fn on_success(
        &self,
        builder: &mut Builder<'_>,
        block: BlockId,
        status: ValueId,
        metadata: &Metadata,
    ) -> Result<[BlockId; 2], Error> {
        let ok = Emit {
            builder,
            block,
            metadata,
        }
        .tag_test(status, 0)?;
        let yes = builder.block(&[], metadata.clone())?;
        let no = builder.block(&[], metadata.clone())?;
        builder.terminate(
            block,
            Terminator::Branch(ok, Edge::new(yes, []), Edge::new(no, [])),
            metadata.clone(),
        )?;
        Ok([yes, no])
    }

    fn reject(
        &mut self,
        builder: &mut Builder<'_>,
        block: BlockId,
        shape: &Shape,
        error: ValueId,
        join: &Join,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let value = Emit {
            builder,
            block,
            metadata,
        }
        .tagged(shape, &Case::Sum(SumCase::Err), vec![error])?;
        self.enter_join(builder, block, join, value, None, metadata)
    }

    /// An owner of the text of an interned I/O failure.
    pub(super) fn error_text(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        callee: FunctionId,
        failure: SiteId,
        error: ValueId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let zero = integer(builder, *block, 0, metadata)?;
        let text = Op::Call(callee, vec![self.context(), zero, error]);
        let text = builder.emit(*block, text, metadata.clone())?;
        aborted(builder, block, text[0], failure, metadata)?;
        self.own_text(text[2]);
        Ok(text[2])
    }
}

pub(super) fn integer(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: usize,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    one(
        builder,
        block,
        Op::Const(Constant::I64(value as i64)),
        metadata,
    )
}

pub(super) fn call(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    op: Op,
    site: SiteId,
    metadata: &Metadata,
) -> Result<[ValueId; 2], Error> {
    let [status, payload] = builder
        .emit(*block, op, metadata.clone())?
        .try_into()
        .expect("effect transport signature");
    aborted(builder, block, status, site, metadata)?;
    Ok([status, payload])
}

/// Fail at `site` if the provider ended the invocation.
pub(super) fn aborted(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    status: ValueId,
    site: SiteId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let abort = integer(builder, *block, 2, metadata)?;
    let failed = one(
        builder,
        *block,
        Op::Compare(Compare::Eq, status, abort),
        metadata,
    )?;
    guard(builder, block, failed, site, metadata)
}

fn result(
    builder: &mut Builder<'_>,
    block: BlockId,
    shape: &Shape,
    status: ValueId,
    ok: Vec<ValueId>,
    error: ValueId,
    metadata: &Metadata,
) -> Result<Vec<ValueId>, Error> {
    let mut emit = Emit {
        builder,
        block,
        metadata,
    };
    let success = emit.tag_test(status, 0)?;
    let ok = emit.tagged(shape, &Case::Sum(SumCase::Ok), ok)?;
    let failed = emit.tagged(shape, &Case::Sum(SumCase::Err), vec![error])?;
    ok.into_iter()
        .zip(failed)
        .map(|(ok, failed)| emit.one(Op::Select(success, ok, failed)))
        .collect()
}
