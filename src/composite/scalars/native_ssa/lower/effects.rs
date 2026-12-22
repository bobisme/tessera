use super::{Lowering, guard, one};
use crate::composite::scalars::{
    ScalarOp,
    native_ssa::{
        aggregate::{Case, Emit, Shape},
        effects::{Action, METER_STEP},
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, FunctionId, Metadata, Op, SiteId, Terminator, ValueId,
    builder::Builder,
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
        let context = self.params[self.plan.inputs.len()][0];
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
        let context = self.params[self.plan.inputs.len()][0];
        let op = match op {
            Action::Measure { control, failure } => Action::Control {
                control,
                failure,
                extra: None,
            },
            op => op,
        };
        match op {
            Action::Measure { .. } => unreachable!("rewritten above"),
            Action::Literal(arg) => Ok(self.params[arg].clone()),
            Action::Host {
                function,
                second,
                modeled,
                failure,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let mut args = vec![context, site, self.value(source)];
                args.extend(second.map(|slot| self.value(slot)));
                let [status, payload] =
                    call(builder, block, Op::Call(function, args), failure, metadata)?;
                if modeled {
                    let ok = shape.alternative(&Case::Sum(SumCase::Ok)).1;
                    let ok = if ok.width() == 0 {
                        vec![]
                    } else {
                        vec![payload]
                    };
                    result(builder, *block, shape, status, ok, payload, metadata)
                } else {
                    Ok(if shape.width() == 0 {
                        vec![]
                    } else {
                        vec![payload]
                    })
                }
            }
            Action::Control {
                control,
                failure,
                extra,
            } => {
                let site = integer(builder, *block, index, metadata)?;
                let zero = integer(builder, *block, 0, metadata)?;
                let args = vec![
                    context,
                    site,
                    zero,
                    self.value(source),
                    extra.map_or(zero, |slot| self.value(slot)),
                ];
                let [status, payload] =
                    call(builder, block, Op::Call(control, args), failure, metadata)?;
                if matches!(shape, Shape::Tagged(_)) {
                    result(
                        builder,
                        *block,
                        shape,
                        status,
                        vec![payload],
                        payload,
                        metadata,
                    )
                } else {
                    Ok(if shape.width() == 0 {
                        vec![]
                    } else {
                        vec![payload]
                    })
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
                let site = integer(builder, *block, index, metadata)?;
                let args = vec![context, site, self.value(source)];
                let [status, error] =
                    call(builder, block, Op::Call(function, args), failure, metadata)?;
                let mut emit = Emit {
                    builder,
                    block: *block,
                    metadata,
                };
                let opened = emit.tag_test(status, 0)?;
                let body_entry = builder.block(&[], metadata.clone())?;
                let rejected = builder.block(&[], metadata.clone())?;
                let join = builder.block(&shape.types(), metadata.clone())?;
                builder.terminate(
                    *block,
                    Terminator::Branch(opened, Edge::new(body_entry, []), Edge::new(rejected, [])),
                    metadata.clone(),
                )?;
                let rejected_value = Emit {
                    builder,
                    block: rejected,
                    metadata,
                }
                .tagged(shape, &Case::Sum(SumCase::Err), vec![error])?;
                builder.terminate(
                    rejected,
                    Terminator::Jump(Edge::new(join, rejected_value)),
                    metadata.clone(),
                )?;

                // The lexical Result boundary catches callback `?` before
                // finalizing the scope. Checked failures unwind at invocation.
                let mut end = body_entry;
                let value = self.result_boundary(builder, &mut end, body, shape, None, metadata)?;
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
                let success = shape.alternative(&Case::Sum(SumCase::Ok)).2;
                let value = result(
                    builder,
                    end,
                    shape,
                    status,
                    value[success].to_vec(),
                    error,
                    metadata,
                )?;
                builder.terminate(
                    end,
                    Terminator::Jump(Edge::new(join, value)),
                    metadata.clone(),
                )?;
                *block = join;
                Ok(builder.params(join)?.to_vec())
            }
        }
    }
}

fn integer(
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

fn call(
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
    let abort = integer(builder, *block, 2, metadata)?;
    let failed = one(
        builder,
        *block,
        Op::Compare(Compare::Eq, status, abort),
        metadata,
    )?;
    guard(builder, block, failed, site, metadata)?;
    Ok([status, payload])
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
