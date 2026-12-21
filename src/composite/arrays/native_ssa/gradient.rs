//! A deliberately narrow typed reverse rule with a shared gradient target.
//! All forward stages execute first. The caller retains the input and loss.
use super::*;

/// Verify the exact generated leaf function, independently of unrelated
/// forward kernels. Preserve function IDs embedded in its local value IDs.
pub(super) fn verify_kernel(
    module: &ssa::Module,
    function: ssa::FunctionId,
) -> Result<(), ExecutionFailure> {
    use ssa::storage::{Contract, Contracts, Param, ResultMode};
    let mut isolated = module.clone();
    let body = isolated
        .functions
        .get(function.0)
        .cloned()
        .ok_or_else(|| unsupported("grad", "missing generated reverse kernel"))?;
    if body.body.as_ref().is_none_or(|body| {
        body.blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction.op, ssa::Op::Call(..)))
                || block
                    .exit
                    .as_ref()
                    .is_some_and(|exit| matches!(exit.term, ssa::Terminator::TryCall { .. }))
        })
    }) {
        return Err(unsupported(
            "grad",
            "reverse storage check requires a leaf kernel",
        ));
    }
    let mut contracts = Contracts::new();
    for (index, other) in isolated.functions.iter_mut().enumerate() {
        let contract = if index == function.0 {
            Contract {
                params: vec![Param::Read, Param::Scalar, Param::Write],
                results: vec![],
            }
        } else {
            other.body = None;
            // This leaf cannot call these placeholders; an external
            // declaration cannot carry the private checked-call ABI.
            other.signature.can_fail = false;
            let params = other
                .signature
                .params
                .iter()
                .map(|ty| match ty {
                    ssa::Type::Scalar(_) => Param::Scalar,
                    ssa::Type::Buffer(_) => Param::Read,
                })
                .collect();
            let results = other
                .signature
                .results
                .iter()
                .map(|ty| match ty {
                    ssa::Type::Scalar(_) => Ok(ResultMode::Scalar),
                    ssa::Type::Buffer(_) => Err(unsupported(
                        "grad",
                        "reverse storage check cannot isolate owned results",
                    )),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Contract { params, results }
        };
        contracts.insert(ssa::FunctionId(index), contract);
    }
    isolated
        .verify()
        .map_err(invalid_ssa)?
        .verify_storage(&contracts)
        .map_err(|error| unsupported("grad", format!("native reverse storage check: {error}")))?;
    Ok(())
}

pub(super) fn square_sum(plan: &Plan, index: usize, loss: usize, element: ssa::Scalar) -> bool {
    if !matches!(element, ssa::Scalar::F32 | ssa::Scalar::F64)
        || plan.inputs.len() != 1
        || plan.slots[0].is_empty()
        || index + 1 != plan.steps.len()
        || !matches!(plan.result_layout, crate::products::Layout::Leaf(slot) if slot == index + 1)
        || plan.steps.iter().any(|step| step.shared_forward.is_some())
    {
        return false;
    }
    let grad = &plan.steps[index];
    if grad.src != 0 || !matches!(grad.op, Grad(id) if id == loss) {
        return false;
    }
    let square_slot = match plan.steps.as_slice() {
        [square, sum, _]
            if matches!(square.op, Binary("*", 0))
                && square.src == 0
                && matches!(sum.op, Sum)
                && sum.src == 1
                && loss == 2 =>
        {
            1
        }
        [flat, square, sum, _]
            if matches!(flat.op, Flatten)
                && flat.src == 0
                && matches!(square.op, Binary("*", 1))
                && square.src == 1
                && matches!(sum.op, Sum)
                && sum.src == 2
                && loss == 3 =>
        {
            2
        }
        _ => return false,
    };
    // The sum is scalar and the multiplication has the same logical extent
    // as the target; no broadcasting or additional reverse rules are admitted.
    plan.slots[loss].is_empty()
        && plan.slots[square_slot].len() == plan.slots[if square_slot == 1 { 0 } else { 1 }].len()
}
