//! One typed row-major loop with allocation-free ordered failure replay.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::composite::arrays::native_ssa) enum Operand {
    Input(usize),
    Local(usize),
}

pub(in crate::composite::arrays::native_ssa) struct Expr {
    pub math: Math,
    pub args: [Operand; 2],
    /// The operation and place of the stage.
    pub stage: (&'static str, Origin),
}

/// An expression with the failure site it has in this kernel.
struct Sited {
    math: Math,
    args: [Operand; 2],
    site: SiteId,
}

/// Returns the function and the site of each stage. A stage's own kernel may
/// also serve another stage of the region, so its site would not say which of
/// them failed.
pub(in crate::composite::arrays::native_ssa) fn compile(
    module: &mut Module,
    start: usize,
    element: Scalar,
    dense: &[bool],
    expressions: Vec<Expr>,
    sum: Option<(&'static str, Origin)>,
) -> Result<(FunctionId, Vec<SiteId>), Error> {
    let mut site = |(operation, origin): (&str, Origin)| {
        let origin = module.add_origin(origin);
        module.add_failure_site(FailureSite {
            class: FailureClass::Arithmetic,
            operation: operation.into(),
            message: None,
            origin: Some(origin),
        })
    };
    let expressions = expressions
        .into_iter()
        .map(|Expr { math, args, stage }| {
            Ok(Sited {
                math,
                args,
                site: site(stage)?,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let sum = sum.map(site).transpose()?;
    let stages = expressions
        .iter()
        .map(|expr| expr.site)
        .chain(sum)
        .collect();
    let scalar = Type::Scalar(element);
    let buffer = Type::Buffer(element);
    let mut params: Vec<_> = dense
        .iter()
        .map(|&has_buffer| if has_buffer { buffer } else { scalar })
        .collect();
    let mut effects = std::collections::BTreeSet::from([Effect::ReadMemory]);
    if sum.is_none() {
        params.push(buffer);
        effects.insert(Effect::WriteMemory);
    }
    let function = module.declare(
        format!("fused_slot{}", start + 1),
        Signature {
            params,
            results: sum.map(|_| scalar).into_iter().collect(),
            effects,
            can_fail: true,
        },
    )?;
    let bounds = module.add_failure_site(FailureSite {
        class: FailureClass::Diagnostic,
        operation: "native fusion".into(),
        message: Some("invalid private fusion buffer extent".into()),
        origin: None,
    })?;
    let sites = Sites {
        bounds: Some(bounds),
        arithmetic: None,
        accumulation: None,
    };
    let metadata = Metadata {
        origin: None,
        reason: Some("equal-shape pointwise fusion; replay checked failures in plan order".into()),
    };
    module.define(function, metadata.clone(), |builder| {
        let current = builder.entry();
        let args = builder.params(current)?.to_vec();
        let mut b = LoopBuilder {
            b: builder,
            current,
            metadata,
            sites,
        };
        let first = dense
            .iter()
            .position(|&buffer| buffer)
            .expect("pointwise has a buffer");
        let len = b.one(Op::Len(args[first]))?;
        for (index, &buffer) in dense.iter().enumerate() {
            if buffer && index != first {
                b.exact_len(args[index], len)?;
            }
        }
        let output = args.get(dense.len()).copied();
        if let Some(output) = output {
            b.exact_len(output, len)?;
        }
        let replay = b.block(&[Type::I64])?;
        let zero = b.zero(element)?;
        let result = b.fold(len, sum.map(|_| (scalar, zero)), |b, lane, acc| {
            let value = evaluate_lane(b, lane, &args, dense, &expressions, Some(replay))?;
            if sum.is_some() {
                return speculate(b, Math::Add, acc.unwrap(), value, lane, replay).map(Some);
            }
            b.store(output.unwrap(), lane, value, lane)?;
            Ok(None)
        })?;
        b.end(Terminator::Return(result.into_iter().collect()))?;

        // The speculative loop can see a later stage's failure on an earlier
        // lane. Replay one prefix at a time over all lanes. Each completed
        // prefix proves its stages succeeded everywhere, so the next prefix
        // can only fail at its final stage, with the original site and lane.
        // If all pointwise prefixes succeed, only a step of the sum did not
        // fit. A sum of whole numbers then stops only if its result does not
        // fit. For F32 the saved lane is the first overflow.
        b.current = replay;
        let failed_lane = b.b.params(replay)?[0];
        for end in 1..=expressions.len() {
            b.fold(len, None, |b, lane, _| {
                evaluate_lane(b, lane, &args, dense, &expressions[..end], None)?;
                Ok(None)
            })?;
        }
        if let Some(site) = sum
            && element == Scalar::I64
        {
            let total = b.exact_total(len, Math::Add, (site, Some(failed_lane)), |b, lane| {
                evaluate_lane(b, lane, &args, dense, &expressions, None)
            })?;
            return b.end(Terminator::Return(vec![total]));
        }
        b.end(Terminator::Fail {
            site: sum.unwrap_or(bounds),
            lane: Some(failed_lane),
        })
    })?;
    Ok((function, stages))
}

fn evaluate_lane(
    b: &mut LoopBuilder<'_, '_>,
    lane: ValueId,
    args: &[ValueId],
    dense: &[bool],
    expressions: &[Sited],
    replay: Option<BlockId>,
) -> Result<ValueId, Error> {
    let mut values = args[..dense.len()].to_vec();
    for (value, &buffer) in values.iter_mut().zip(dense) {
        if buffer {
            *value = b.load(*value, lane, lane)?;
        }
    }
    let mut locals = Vec::with_capacity(expressions.len());
    for expr in expressions {
        let operand = |arg| match arg {
            Operand::Input(index) => values[index],
            Operand::Local(index) => locals[index],
        };
        let [left, right] = expr.args.map(operand);
        let value = if let Some(replay) = replay {
            speculate(b, expr.math, left, right, lane, replay)?
        } else {
            b.checked(expr.math, left, right, expr.site, lane)?
        };
        locals.push(value);
    }
    Ok(*locals.last().expect("pointwise region is nonempty"))
}

fn speculate(
    b: &mut LoopBuilder<'_, '_>,
    math: Math,
    left: ValueId,
    right: ValueId,
    lane: ValueId,
    replay: BlockId,
) -> Result<ValueId, Error> {
    let values = b.b.emit(
        b.current,
        Op::Checked(math, left, right),
        b.metadata.clone(),
    )?;
    let next = b.block(&[])?;
    b.end(Terminator::Branch(
        values[1],
        Edge::new(replay, [lane]),
        Edge::new(next, []),
    ))?;
    b.current = next;
    Ok(values[0])
}
