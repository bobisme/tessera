//! Outline lexical Result boundaries in the typed plan. A modeled Err is
//! returned in ordinary result lanes; a checked trap uses TryCall's status.
use super::{Block, Plan, Prepared, ScalarOp, aggregate::Shape, lower::Lowering};
use crate::native_ssa::{
    Error, FunctionId, Module, Signature,
    storage::{Contract, Contracts, Param, ResultMode},
};
use crate::products::Layout;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Call {
    pub(super) callee: FunctionId,
    pub(super) captures: Vec<usize>,
}

pub(super) fn outline(
    plan: &Plan,
    steps: &[Prepared<'_>],
    inputs: &[Shape],
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<BTreeMap<usize, Call>, Error> {
    let mut calls = BTreeMap::new();
    for (index, step) in plan.steps.iter().enumerate() {
        let ScalarOp::Boundary(body) = &step.op else {
            continue;
        };
        let captures = captures(plan, body);
        let params: Vec<_> = captures
            .iter()
            .flat_map(|&slot| Lowering::slot_shape(inputs, steps, slot).types())
            .collect();
        let results = steps[index].shape.types();
        let contract = Contract {
            params: vec![Param::Scalar; params.len()],
            results: vec![ResultMode::Scalar; results.len()],
        };
        let callee = module.declare(
            format!("result boundary %{}", index + 1),
            Signature {
                params,
                results,
                can_fail: true,
                ..Signature::default()
            },
        )?;
        contracts.insert(callee, contract);
        calls.insert(index, Call { callee, captures });
    }

    for (&index, call) in &calls {
        let ScalarOp::Boundary(body) = &plan.steps[index].op else {
            unreachable!()
        };
        let metadata = &steps[index].metadata;
        let result = Layout::Leaf((body.result, steps[index].shape.clone()));
        module.define(call.callee, metadata.clone(), |builder| {
            let entry = builder.entry();
            let mut lowering = Lowering::captured(
                plan,
                steps,
                inputs,
                &calls,
                &call.captures,
                builder.params(entry)?,
            );
            lowering.function(
                builder,
                entry,
                body.steps.clone(),
                &result,
                metadata.clone(),
                true,
                None,
            )
        })?;
    }
    Ok(calls)
}

fn captures(plan: &Plan, body: &Block) -> Vec<usize> {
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
