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

/// Typed Int literals of a static extent share the owned Seq Int storage.
/// They never cross the packaged boundary; only internal steps admit them.
pub(super) fn is_flat(kind: &Kind) -> bool {
    is_sequence(kind)
        || matches!(kind, Kind::Dense(cell, shape) if matches!(**cell, Kind::Int(_)) && matches!(**shape, [Some(_)]))
}

/// A `Seq (Seq Int)` value admitted only as the operand of one `concatSeq`.
pub(super) fn is_nested(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(item) => is_sequence(item),
        Kind::Dense(cell, shape) => is_sequence(cell) && matches!(**shape, [Some(_)]),
        _ => false,
    }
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
    Literal {
        items: &'a [usize],
        allocation: (FunctionId, SiteId),
        invalid_cursor: SiteId,
    },
    /// The nested producer of a fused `concatSeq`; it has no value of its own.
    Deferred,
    Concat(Concat<'a>),
}

#[derive(Clone, Copy)]
pub(super) enum Producer<'a> {
    Items(&'a [usize]),
    Map {
        source: usize,
        item: usize,
        body: &'a Block,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Concat<'a> {
    pub(super) producer: Producer<'a>,
    pub(super) allocation: (FunctionId, SiteId),
    pub(super) invalid_cursor: SiteId,
}

/// One ordered pass over a flat source. `allocation` is present when the
/// loop emits one Int per item: the map result or each scanned state.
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

fn refuse(step: &Step, origin: &Origin, reason: &str) -> ExecutionFailure {
    let mut failure = unsupported(step.op.name(), reason);
    failure.declaration = origin.operation.clone().map(Box::new);
    failure.call = origin.inlined_at.first().cloned().map(Box::new);
    failure
}

fn allocation(
    step: &Step,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    Ok((
        declare(Helper::Allocate, module, contracts)?,
        site(
            module,
            origin,
            FailureClass::HostAbort,
            step.op.name(),
            Some("host allocator refused native Seq Int storage"),
        )?,
    ))
}

fn invalid_cursor(
    step: &Step,
    origin: &Origin,
    module: &mut Module,
) -> Result<SiteId, ExecutionFailure> {
    site(
        module,
        origin,
        FailureClass::Diagnostic,
        step.op.name(),
        Some("invalid native Seq Int cursor"),
    )
}

/// Slots read by a callback body but defined before it, including the body
/// result itself when the callback returns an outer value unchanged.
fn captured<'a>(plan: &'a Plan, body: &'a Block) -> impl Iterator<Item = usize> + 'a {
    let outer = move |slot: &usize| *slot <= body.steps.start;
    std::iter::once(body.result)
        .chain(plan.steps[body.steps.clone()].iter().flat_map(
            move |nested| -> Box<dyn Iterator<Item = usize> + 'a> {
                match nested.op {
                    ScalarOp::MapItem | ScalarOp::LoopInput { .. } => Box::new(std::iter::empty()),
                    ScalarOp::Boundary(_) => {
                        Box::new(nested.op.nested().iter().map(|arm| arm.result))
                    }
                    _ => Box::new(flow::operands(nested)),
                }
            },
        ))
        .filter(outer)
}

/// Callbacks may read outer primitive scalars and flat Int sequences. The
/// loop keeps such loans and owners live; nothing else crosses the boundary.
fn admitted_capture(plan: &Plan, slot: usize) -> bool {
    let kind = &plan.slots[slot];
    super::plain_type(kind).is_some() || is_flat(kind)
}

fn arguments_inside(plan: &Plan, body: &Block) -> bool {
    plan.steps[body.steps.clone()]
        .iter()
        .any(|nested| matches!(nested.op, ScalarOp::Argument(_)))
}

/// Count every reader of `slot`, including the entry result.
fn readers(plan: &Plan, slot: usize) -> usize {
    plan.steps
        .iter()
        .map(|step| flow::operands(step).filter(|&used| used == slot).count())
        .sum::<usize>()
        + usize::from(plan.result_layout.leaf() == Some(&slot))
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
    let result = &plan.slots[index + 1];
    match &step.op {
        ScalarOp::Collection(items) if is_flat(result) => {
            if items.iter().any(|&item| !plan.slots[item].integer()) {
                return Err(refuse(
                    step,
                    origin,
                    "native Seq Int literals require Int items",
                ));
            }
            return Ok(Some(Operation::Literal {
                items,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            }));
        }
        ScalarOp::Collection(items) if is_nested(result) => {
            return nested_producer(plan, step, index, origin, || {
                items.iter().all(|&item| is_sequence(&plan.slots[item]))
            });
        }
        ScalarOp::Ascribe(..) if is_nested(result) && is_nested(&plan.slots[step.src]) => {
            return nested_producer(plan, step, index, origin, || {
                producer(plan, step.src, index).is_some()
            });
        }
        ScalarOp::Map {
            body,
            parallel: false,
            ..
        } if is_nested(result) && is_flat(&plan.slots[step.src]) => {
            return nested_producer(plan, step, index, origin, || concat_body(plan, body));
        }
        ScalarOp::Text(TextOp::ConcatSeq, _)
            if is_sequence(result) && is_nested(&plan.slots[step.src]) =>
        {
            let producer = producer(plan, step.src, index).ok_or_else(|| {
                    refuse(
                        step,
                        origin,
                        "native concatSeq requires an immediately preceding literal or ordered map of borrowed Seq Int values; shared element owners are not modeled",
                    )
                })?;
            return Ok(Some(Operation::Concat(Concat {
                producer,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            })));
        }
        _ => {}
    }
    if !is_flat(&plan.slots[step.src]) {
        return Ok(None);
    }
    let (item, state, body, emits) = match &step.op {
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
        } if is_sequence(result) => (*item, None, body, true),
        ScalarOp::Repeat(repeat)
            if matches!(repeat.kind, Repetition::Fold | Repetition::Scan)
                && repeat.offsets.is_none() =>
        {
            let seed = repeat.seed.expect("typed fold seed");
            let state = repeat.state.expect("typed fold state");
            let item = repeat.item.expect("typed fold item");
            let emits = repeat.kind == Repetition::Scan;
            if emits && !is_sequence(result) {
                return Ok(None);
            }
            (item, Some((state, seed)), &repeat.body, emits)
        }
        _ => return Ok(None),
    };
    let captures_outer = arguments_inside(plan, body)
        || captured(plan, body).any(|slot| !admitted_capture(plan, slot));
    let scalar_body = plan.slots[body.result].integer()
        && state.is_none_or(|(state, seed)| {
            plan.slots[seed].integer() && plan.slots[state] == Kind::INT
        })
        && plan.slots[body.steps.start + 1..=body.steps.end]
            .iter()
            .all(|kind| !is_flat(kind) && !is_nested(kind));
    if captures_outer || !scalar_body {
        let reason = if captures_outer {
            "native Seq Int callbacks may capture only primitive scalars and Seq Int values"
        } else {
            "native Seq Int callbacks must return Int and fold state must be unrefined Int"
        };
        return Err(refuse(step, origin, reason));
    }
    let allocation = if emits {
        Some(allocation(step, origin, module, contracts)?)
    } else {
        None
    };
    Ok(Some(Operation::Loop(Loop {
        item,
        state,
        body,
        allocation,
        invalid_cursor: invalid_cursor(step, origin, module)?,
    })))
}

/// The body of a fused `concatSeq` map selects borrowed sequences only: it
/// allocates nothing, so the length pass and the copy pass see equal values.
fn concat_body(plan: &Plan, body: &Block) -> bool {
    is_sequence(&plan.slots[body.result])
        && !arguments_inside(plan, body)
        && captured(plan, body).all(|slot| admitted_capture(plan, slot))
        && plan.steps[body.steps.clone()]
            .iter()
            .enumerate()
            .all(|(offset, nested)| {
                let kind = &plan.slots[body.steps.start + offset + 1];
                if is_nested(kind) {
                    return false;
                }
                // Flat values in the body are lazy selections consumed in
                // tail position; no buffer value joins inside the loop.
                !is_flat(kind) || matches!(nested.op, ScalarOp::Select { lazy: true, .. })
            })
}

/// Deferring a producer to its reader preserves first-failure order only when
/// nothing evaluates between them and both belong to the same region.
fn immediately_follows(plan: &Plan, slot: usize, reader: usize) -> bool {
    reader == slot
        && !plan
            .steps
            .iter()
            .flat_map(|step| step.op.nested())
            .any(|block| block.steps.contains(&reader) && !block.steps.contains(&(slot - 1)))
}

/// Resolve the single-reader producer of a nested operand through typed
/// ascriptions. Every link is deferred and lowered by the fused reader.
fn producer(plan: &Plan, slot: usize, reader: usize) -> Option<Producer<'_>> {
    let source = &plan.steps[slot.checked_sub(1)?];
    if readers(plan, slot) != 1 || !immediately_follows(plan, slot, reader) {
        return None;
    }
    match &source.op {
        ScalarOp::Collection(items) if items.iter().all(|&item| is_sequence(&plan.slots[item])) => {
            Some(Producer::Items(items))
        }
        ScalarOp::Map {
            item,
            body,
            parallel: false,
        } if is_flat(&plan.slots[source.src]) && concat_body(plan, body) => Some(Producer::Map {
            source: source.src,
            item: *item,
            body,
        }),
        ScalarOp::Ascribe(..)
            if is_nested(&plan.slots[source.src])
                && plan.slots[slot].accepts(&plan.slots[source.src]) =>
        {
            producer(plan, source.src, slot - 1)
        }
        _ => None,
    }
}

fn nested_producer<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    admitted: impl FnOnce() -> bool,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    let fused = plan.steps.iter().enumerate().any(|(at, reader)| {
        reader.src == index + 1
            && match reader.op {
                ScalarOp::Text(TextOp::ConcatSeq, _) => is_sequence(&plan.slots[at + 1]),
                ScalarOp::Ascribe(..) => is_nested(&plan.slots[at + 1]),
                _ => false,
            }
    }) && readers(plan, index + 1) == 1;
    if fused && admitted() {
        Ok(Some(Operation::Deferred))
    } else {
        Err(refuse(
            step,
            origin,
            "nested Seq Int values are admitted only as the single operand of concatSeq; shared element owners are not modeled",
        ))
    }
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
