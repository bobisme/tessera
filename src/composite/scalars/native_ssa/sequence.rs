//! Admit only homogeneous Seq Int storage and lexical, capture-free callbacks.
use super::*;
use crate::FailureClass;
use crate::composite::scalars::{TextOp, flow, repetition::Repetition, value_ops};
use crate::native_ssa::{BlockId, Op, ValueId, Verified, builder::Builder};

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(super) use crate::native_ssa::sequence::{BUFFER, Helper, OWNED};

pub(super) fn is_sequence(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if **item == Kind::INT)
}

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    Length,
    Index {
        get: FunctionId,
        offset: usize,
        failure: SiteId,
    },
    Loop(Loop<'a>),
    CallbackInput,
}

#[derive(Clone, Copy)]
pub(super) struct Loop<'a> {
    pub(super) item: usize,
    pub(super) state: Option<(usize, usize)>,
    pub(super) body: &'a Block,
    pub(super) allocation: Option<(FunctionId, SiteId)>,
    pub(super) invalid_cursor: SiteId,
}

pub(super) fn declare(
    helper: Helper,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<FunctionId, ExecutionFailure> {
    helper
        .declare(module, contracts)
        .map_err(|why| ExecutionFailure::new(FailureClass::Diagnostic, "native SSA sequence", why))
}

pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    if matches!(step.op, ScalarOp::MapItem | ScalarOp::LoopInput { .. }) {
        return Ok(Some(Operation::CallbackInput));
    }
    if !is_sequence(&plan.slots[step.src]) {
        return Ok(None);
    }
    let (item, state, body) = match &step.op {
        ScalarOp::Text(TextOp::Length, _) => return Ok(Some(Operation::Length)),
        ScalarOp::Text(TextOp::Index, [Some(offset), None]) => {
            let get = declare(Helper::Get, module, contracts)?;
            let failure = site(module, origin, FailureClass::Bounds, step.op.name(), None)?;
            return Ok(Some(Operation::Index {
                get,
                offset: *offset,
                failure,
            }));
        }
        ScalarOp::Map {
            item,
            body,
            parallel: false,
        } if is_sequence(&plan.slots[index + 1]) => (*item, None, body),
        ScalarOp::Repeat(repeat) if repeat.kind == Repetition::Fold => {
            let seed = repeat.seed.expect("typed fold seed");
            let state = repeat.state.expect("typed fold state");
            let item = repeat.item.expect("typed fold item");
            (item, Some((state, seed)), &repeat.body)
        }
        _ => return Ok(None),
    };
    let captures = |slot: usize| slot <= body.steps.start;
    let captures_outer = captures(body.result)
        || plan.steps[body.steps.clone()]
            .iter()
            .any(|nested| match nested.op {
                ScalarOp::MapItem | ScalarOp::LoopInput { .. } => false,
                ScalarOp::Boundary(_) => nested.op.nested().iter().any(|arm| captures(arm.result)),
                ScalarOp::Argument(_) => true,
                _ => flow::operands(nested).any(captures),
            });
    let scalar_body = plan.slots[body.result].integer()
        && state.is_none_or(|(_, seed)| plan.slots[seed] == Kind::INT)
        && plan.slots[body.steps.start + 1..=body.steps.end]
            .iter()
            .all(|kind| !is_sequence(kind));
    if captures_outer || !scalar_body {
        let reason = if captures_outer {
            "native Seq Int callbacks must be capture-free"
        } else {
            "native Seq Int callbacks must return Int and fold state must be unrefined Int"
        };
        let mut failure = unsupported(step.op.name(), reason);
        failure.declaration = origin.operation.clone().map(Box::new);
        failure.call = origin.inlined_at.first().cloned().map(Box::new);
        return Err(failure);
    }
    let allocation = if state.is_none() {
        Some((
            declare(Helper::Allocate, module, contracts)?,
            site(
                module,
                origin,
                FailureClass::HostAbort,
                step.op.name(),
                Some("host allocator refused native Seq Int storage"),
            )?,
        ))
    } else {
        None
    };
    let invalid_cursor = site(
        module,
        origin,
        FailureClass::Diagnostic,
        step.op.name(),
        Some("invalid native Seq Int cursor"),
    )?;
    Ok(Some(Operation::Loop(Loop {
        item,
        state,
        body,
        allocation,
        invalid_cursor,
    })))
}

pub(super) fn site(
    module: &mut Module,
    origin: &Origin,
    class: FailureClass,
    operation: &str,
    message: Option<&str>,
) -> Result<SiteId, ExecutionFailure> {
    let origin = module.add_origin(origin.clone());
    module
        .add_failure_site(FailureSite {
            class,
            operation: operation.into(),
            message: message.map(str::to_owned),
            origin: Some(origin),
        })
        .map_err(invalid_ssa)
}

/// The ABI's lane word carries the signed source index for dynamic bounds
/// sites. Normal checked callback failures still use their ordinary site.
pub(in crate::composite) fn failure(
    module: Verified<'_>,
    site: SiteId,
    lane: Option<u64>,
) -> Option<ExecutionFailure> {
    if let Some(lane) = lane {
        let detail = module.failure_sites.get(site.0)?;
        if detail.class == FailureClass::Bounds
            && detail.operation == TextOp::Index.name()
            && detail.message.is_none()
        {
            return module
                .failure_with_message(site, &value_ops::index_bounds_message(lane as i64));
        }
        return None;
    }
    module.static_failure(site)
}

#[derive(Clone, Copy)]
pub(super) struct Publication {
    copy: FunctionId,
    allocation: SiteId,
}

impl Publication {
    pub(super) fn new(
        module: &mut Module,
        contracts: &mut Contracts,
        metadata: &Metadata,
    ) -> Result<Self, ExecutionFailure> {
        Ok(Self {
            copy: declare(Helper::Copy, module, contracts)?,
            allocation: module
                .add_failure_site(FailureSite {
                    class: FailureClass::HostAbort,
                    operation: "sequence result".into(),
                    message: Some("host allocator refused native Seq Int result".into()),
                    origin: metadata.origin,
                })
                .map_err(invalid_ssa)?,
        })
    }

    pub(super) fn emit(
        self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        input: ValueId,
        metadata: &Metadata,
    ) -> Result<ValueId, crate::native_ssa::Error> {
        let output = builder.emit(*block, Op::Call(self.copy, vec![input]), metadata.clone())?;
        lower::guard(builder, block, output[1], self.allocation, metadata)?;
        Ok(output[0])
    }
}
