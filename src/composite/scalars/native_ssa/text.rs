//! Opaque UTF-8 loans in the scalar plan; no source matching or C strings.
use super::{
    super::{
        TextOp,
        patterns::{Match, Pattern, Projection, SumCase},
    },
    *,
};
use crate::FailureClass;
use crate::native_ssa::{
    BlockId, ValueId,
    builder::Builder,
    storage::{StorageError, cleanup::LowerError},
    text::Helper,
};

mod emit;
#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_pointer_width = "64"
))]
pub(in crate::composite) mod tests;
mod wrappers;
pub(super) use emit::{Location, Publication, emit_op};

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    Call(Call),
    Elided,
    CountedSplit,
    Project,
    TaggedAlias,
    Match {
        yes: &'a [Block; 2],
        no: &'a [Block; 2],
        ty: Type,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Call {
    pub(super) callee: FunctionId,
    pub(super) source: Option<usize>,
    pub(super) args: [Option<usize>; 2],
    pub(super) slice: Option<bool>,
    pub(super) tagged: bool,
    pub(super) invalid: SiteId,
    pub(super) range: Option<SiteId>,
    pub(super) allocation: Option<SiteId>,
}

pub(super) struct Plan<'a> {
    source: &'a super::Plan,
    wrappers: wrappers::Wrappers,
}

impl<'a> Plan<'a> {
    pub(super) fn new(source: &'a super::Plan) -> Self {
        Self {
            source,
            wrappers: wrappers::Wrappers::build(source),
        }
    }

    /// Materialize every operation. The value profile stores each wrapper's
    /// Result, so none is recognized or elided.
    pub(super) fn direct(source: &'a super::Plan) -> Self {
        Self {
            source,
            wrappers: wrappers::Wrappers::none(source),
        }
    }

    pub(super) fn operation(
        &self,
        index: usize,
        step: &'a Step,
        origin: &Origin,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Option<Operation<'a>>, ExecutionFailure> {
        let kind = &self.source.slots[index + 1];
        let input = &self.source.slots[step.src];
        let refuse = |message| {
            let mut failure = unsupported(step.op.name(), message);
            failure.declaration = origin.operation.clone().map(Box::new);
            failure.call = origin.inlined_at.first().cloned().map(Box::new);
            failure
        };
        use wrappers::Slot;
        let slot = self.wrappers.slots[index + 1];
        let split = self.wrappers.split[index + 1];
        if matches!(slot, Slot::Elided) {
            return Ok(Some(Operation::Elided));
        }
        if let Some(cases) = self.wrappers.slots[step.src].cases() {
            return match &step.op {
                ScalarOp::Ascribe(_, None) if slot.cases().is_some() => {
                    Ok(Some(Operation::TaggedAlias))
                }
                ScalarOp::Match(_) if matches!(slot, Slot::ViewResult) => {
                    Ok(Some(Operation::TaggedAlias))
                }
                ScalarOp::Match(branch) => {
                    let Some((yes, no)) = tagged_arms(branch, cases) else {
                        return Err(refuse(
                            "native UTF-8 needs an exhaustive, unguarded match on the result tag",
                        ));
                    };
                    let ty = if *kind == Kind::String {
                        Type::TEXT
                    } else {
                        plain_type(kind).ok_or_else(|| {
                            refuse("native UTF-8 match needs a scalar or String result")
                        })?
                    };
                    Ok(Some(Operation::Match { yes, no, ty }))
                }
                ScalarOp::MatchProject(Projection::SumPayload(case)) if *case == cases[0] => {
                    Ok(Some(Operation::Project))
                }
                ScalarOp::MatchProject(Projection::SumPayload(SumCase::Err))
                    if self.wrappers.uses[index + 1] == 0 =>
                {
                    Ok(Some(Operation::Elided))
                }
                _ => Err(refuse(
                    "native UTF-8 only exposes the success value and result tag",
                )),
            };
        }
        let (op, args, source) = match (&step.op, split) {
            (_, Some((source, separator))) => {
                (TextOp::SplitLiteral, [Some(separator), None], Some(source))
            }
            (ScalarOp::Text(op, args), _) => (*op, *args, None),
            _ => return Ok(None),
        };
        let (helper, slice, range) = match op {
            TextOp::Length if matches!(self.wrappers.slots[step.src], Slot::Count) => {
                return Ok(Some(Operation::CountedSplit));
            }
            TextOp::Length if *input == Kind::String => (Helper::Length, None, None),
            TextOp::Lower if *input == Kind::String => (Helper::Lower, None, None),
            TextOp::Upper if *input == Kind::String => (Helper::Upper, None, None),
            // The form is a constant wherever std.text names it.
            TextOp::Normalize
                if args[0]
                    .and_then(|form| self.constant_int(form))
                    .is_some_and(|form| (0..4).contains(&form)) =>
            {
                (Helper::Normalize, None, None)
            }
            TextOp::SplitLiteral if split.is_some() => (Helper::SplitCount, None, None),
            TextOp::SplitLiteral => {
                return Err(refuse(
                    "native UTF-8 only materializes the count of a literal split",
                ));
            }
            TextOp::SliceBytes => (Helper::Slice, Some(true), None),
            TextOp::Slice if *input == Kind::String => {
                let [Some(start), Some(end)] = args else {
                    unreachable!("typed slice arity")
                };
                let Some((start, end)) = self.constant_int(start).zip(self.constant_int(end))
                else {
                    return Err(refuse(
                        "native scalar slicing needs static offsets for exact bounds diagnostics; byte slicing accepts dynamic offsets",
                    ));
                };
                let message = if start < 0 {
                    format!("offset {start} is out of bounds")
                } else if end < 0 {
                    format!("offset {end} is out of bounds")
                } else {
                    format!("slice {start}..{end} is out of bounds")
                };
                (Helper::Slice, Some(false), Some(message))
            }
            _ => return Ok(None),
        };
        let callee = helper.declare(module, contracts).map_err(invalid_ssa)?;
        let origin = Some(module.add_origin(origin.clone()));
        let invalid = site(
            module,
            origin,
            FailureClass::Precondition,
            step.op.name(),
            "invalid UTF-8 runtime input",
        )?;
        let range = range
            .map(|message| {
                site(
                    module,
                    origin,
                    FailureClass::Bounds,
                    step.op.name(),
                    message,
                )
            })
            .transpose()?;
        let allocation = if matches!(op, TextOp::Lower | TextOp::Upper | TextOp::Normalize) {
            Some(site(
                module,
                origin,
                FailureClass::HostAbort,
                step.op.name(),
                "host allocator refused native text result",
            )?)
        } else {
            None
        };
        Ok(Some(Operation::Call(Call {
            callee,
            source,
            args,
            slice,
            tagged: slice == Some(true) || split.is_some(),
            invalid,
            range,
            allocation,
        })))
    }

    fn constant_int(&self, slot: usize) -> Option<i64> {
        match &self.source.steps.get(slot.checked_sub(1)?)?.op {
            ScalarOp::Constant(Scalar::Int(value), _) => value.word_or_error().ok(),
            ScalarOp::Unary(Unary::Neg) => self
                .constant_int(self.source.steps[slot - 1].src)?
                .checked_neg(),
            _ => None,
        }
    }
}

fn tagged_arms(branch: &Match, [yes, no]: [SumCase; 2]) -> Option<(&[Block; 2], &[Block; 2])> {
    let [first, second] = branch.arms.as_slice() else {
        return None;
    };
    if first.guarded || second.guarded {
        return None;
    }
    let [a, b] = branch.blocks.as_chunks::<2>().0 else {
        return None;
    };
    match (&first.pattern, &second.pattern) {
        (Pattern::Sum(y, payload), Pattern::Sum(n, rejected))
            if *y == yes
                && *n == no
                && matches!(payload.as_slice(), [Pattern::Any])
                && rejected.iter().all(|p| matches!(p, Pattern::Any)) =>
        {
            Some((a, b))
        }
        (Pattern::Sum(n, rejected), Pattern::Sum(y, payload))
            if *y == yes
                && *n == no
                && matches!(payload.as_slice(), [Pattern::Any])
                && rejected.iter().all(|p| matches!(p, Pattern::Any)) =>
        {
            Some((b, a))
        }
        _ => None,
    }
}

fn site(
    module: &mut Module,
    origin: Option<crate::native_ssa::OriginId>,
    class: FailureClass,
    operation: &str,
    message: impl Into<String>,
) -> Result<SiteId, ExecutionFailure> {
    module
        .add_failure_site(FailureSite {
            class,
            operation: operation.into(),
            message: Some(message.into()),
            origin,
        })
        .map_err(invalid_ssa)
}

pub(super) fn storage_failure(error: LowerError) -> ExecutionFailure {
    match error {
        LowerError::Structure(error) => invalid_ssa(error),
        LowerError::Storage(error) => invalid_storage(error),
    }
}

pub(super) fn invalid_storage(error: StorageError) -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::Diagnostic,
        "native SSA storage",
        error.to_string(),
    )
}
