//! Outline typed lambda applications and lexical Result boundaries.
use super::{Block, Plan, Prepared, ScalarOp, aggregate::Shape, lower::Lowering, unsupported};
use crate::ExecutionFailure;
use crate::native_ssa::{
    FunctionId, Module, Signature, Type,
    storage::{Contract, Contracts, Param, ResultMode},
};
use crate::products::Layout;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Call {
    pub(super) callee: FunctionId,
    pub(super) body: Block,
    pub(super) environment_words: Option<usize>,
    /// Immutable environment slots precede ordinary argument slots.
    pub(super) captures: Vec<usize>,
}

pub(super) fn check_environments(
    plan: &Plan,
    steps: &[Prepared<'_>],
    inputs: &[Shape],
) -> Result<(), ExecutionFailure> {
    for (&result, application) in &plan.closures {
        let live = captures(plan, &application.body);
        if live.iter().any(|slot| {
            application.environment.binary_search(slot).is_ok()
                && Lowering::slot_shape(inputs, steps, *slot)
                    .types()
                    .iter()
                    .any(|ty| matches!(ty, Type::Buffer(_)))
        }) {
            let step = &plan.steps[result - 1];
            let mut failure = unsupported(
                "closure",
                "native closure cannot capture a buffer or an owned value",
            );
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            return Err(failure);
        }
    }
    Ok(())
}

pub(super) fn outline(
    plan: &Plan,
    steps: &[Prepared<'_>],
    inputs: &[Shape],
    module: &mut Module,
    contracts: &mut Contracts,
    aggregates: bool,
) -> Result<BTreeMap<usize, Call>, ExecutionFailure> {
    use super::invalid_ssa;
    let mut calls = BTreeMap::new();
    for (index, step) in plan.steps.iter().enumerate() {
        let (body, environment, closure) = match plan.closures.get(&(index + 1)) {
            Some(application) => (&application.body, application.environment.as_slice(), true),
            None => match &step.op {
                ScalarOp::Boundary(body) if aggregates => (body, &[][..], false),
                _ => continue,
            },
        };
        let mut captures = captures(plan, body);
        // The front end records the lexical environment before formal
        // parameters are bound. A slot shared by the environment and the
        // actual arguments is passed once.
        captures.sort_by_key(|slot| (environment.binary_search(slot).is_err(), *slot));
        let environment_words = closure.then(|| {
            captures
                .iter()
                .take_while(|slot| environment.binary_search(slot).is_ok())
                .map(|&slot| Lowering::slot_shape(inputs, steps, slot).width())
                .sum()
        });
        let params: Vec<_> = captures
            .iter()
            .flat_map(|&slot| Lowering::slot_shape(inputs, steps, slot).types())
            .collect();
        let results = steps[index].shape.types();
        if closure
            && params
                .iter()
                .chain(&results)
                .any(|ty| matches!(ty, Type::Buffer(_)))
        {
            let mut failure = unsupported(
                "closure",
                "native closure environments and arguments must be by-value data",
            );
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            return Err(failure);
        }
        let contract = Contract {
            params: vec![Param::Scalar; params.len()],
            results: vec![ResultMode::Scalar; results.len()],
        };
        let callee = module
            .declare(
                format!(
                    "{} %{}",
                    if closure {
                        "closure"
                    } else {
                        "result boundary"
                    },
                    index + 1
                ),
                Signature {
                    params,
                    results,
                    can_fail: true,
                    ..Signature::default()
                },
            )
            .map_err(invalid_ssa)?;
        contracts.insert(callee, contract);
        calls.insert(
            index,
            Call {
                callee,
                captures,
                body: body.clone(),
                environment_words,
            },
        );
    }

    for (&index, call) in &calls {
        let body = &call.body;
        let mut metadata = steps[index].metadata.clone();
        if let Some(words) = call.environment_words {
            metadata.reason = Some(format!("immutable closure environment words: {words}"));
        }
        let result = Layout::Leaf((body.result, steps[index].shape.clone()));
        module
            .define(call.callee, metadata.clone(), |builder| {
                let entry = builder.entry();
                let mut lowering = Lowering::captured(
                    plan,
                    steps,
                    inputs,
                    &calls,
                    index,
                    &call.captures,
                    builder.params(entry)?,
                );
                lowering.function(
                    builder,
                    entry,
                    body.steps.clone(),
                    &result,
                    metadata.clone(),
                    aggregates,
                    None,
                )
            })
            .map_err(invalid_ssa)?;
    }
    Ok(calls)
}

pub(super) fn captures(plan: &Plan, body: &Block) -> Vec<usize> {
    let mut captures = BTreeSet::new();
    let mut record = |slot| {
        if slot <= body.steps.start && (slot != 0 || !plan.inputs.is_empty()) {
            captures.insert(slot);
        }
    };
    record(body.result);
    for step in &plan.steps[body.steps.clone()] {
        if !matches!(
            step.op,
            ScalarOp::Constant(..)
                | ScalarOp::Argument(_)
                | ScalarOp::Product(..)
                | ScalarOp::Construct(..)
                | ScalarOp::Boundary(_)
                | ScalarOp::Sum(super::super::Sum::None)
        ) {
            record(step.src);
        }
        step.op.operands().for_each(&mut record);
        step.op
            .nested()
            .iter()
            .for_each(|block| record(block.result));
    }
    captures.into_iter().collect()
}
