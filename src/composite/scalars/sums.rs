use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, collections};
use crate::observe::coverage::ScalarEvent;
use crate::{ExecutionFailure, FailureClass};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Sum {
    None,
    Some,
    Ok,
    Err,
    GetOr(usize),
    Discard,
    Propagate,
}

impl Sum {
    pub(crate) fn unary(name: &str) -> Option<Self> {
        Some(match name {
            "Some" | "some" => Self::Some,
            "Ok" => Self::Ok,
            "Err" => Self::Err,
            "discard" => Self::Discard,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Some => "Some",
            Self::Ok => "Ok",
            Self::Err => "Err",
            Self::GetOr(_) => "getOr",
            Self::Discard => "discard",
            Self::Propagate => "?",
        }
    }

    pub(super) fn kind(self, src: &Kind, slots: &[Kind]) -> Result<Kind, String> {
        if matches!(self, Self::GetOr(_) | Self::Propagate) {
            src.require_public(self.name())?;
        }
        Ok(match (self, src) {
            (Self::None, _) => Kind::Option(Kind::Bottom.into()),
            (Self::Some, _) => Kind::Option(src.clone().into()),
            (Self::Ok, _) => Kind::result(src.clone(), Kind::Bottom),
            (Self::Err, _) => Kind::result(Kind::Bottom, src.clone()),
            (Self::GetOr(id), Kind::Option(el)) => el.common(&slots[id]).ok_or_else(|| {
                format!(
                    "getOr expects a fallback compatible with {el}, got {}",
                    slots[id]
                )
            })?,
            (Self::Discard, Kind::Result(..)) => Kind::Unit,
            (Self::Propagate, Kind::Result(ok, _)) => ok.as_ref().clone(),
            (Self::Propagate, Kind::Option(_)) => {
                return Err("postfix ? requires Result; handle Option explicitly".into());
            }
            _ => return Err(format!("{} does not accept {src}", self.name())),
        })
    }

    pub(super) fn eval(self, src: &Scalar, slots: &[Scalar]) -> Result<Scalar, Exit> {
        Ok(match (self, src) {
            (Self::None, _) => Scalar::Option(None),
            (Self::Some, _) => Scalar::Option(Some(src.clone().into())),
            (Self::Ok, _) => Scalar::ok(src.clone()),
            (Self::Err, _) => Scalar::Result(Err(src.clone().into())),
            (Self::GetOr(id), Scalar::Option(value)) => {
                value.as_deref().unwrap_or(&slots[id]).clone()
            }
            (Self::Discard, _) => Scalar::Unit,
            (Self::Propagate, Scalar::Result(Ok(value))) => value.as_ref().clone(),
            (Self::Propagate, Scalar::Result(Err(_))) => return Err(Exit::Return(src.clone())),
            _ => unreachable!("checked sum operation"),
        })
    }
}

impl Kind {
    pub(super) fn result(ok: Self, err: Self) -> Self {
        Self::Result(ok.into(), err.into())
    }
}

pub(super) fn boundary_kind(
    result: &Kind,
    errors: &[(usize, Kind)],
    line_of: impl Fn(usize) -> usize,
) -> Result<Kind, String> {
    let line = line_of(errors[0].0);
    let Kind::Result(ok, err) = result else {
        return Err(format!(
            "line {line}: postfix ? needs an enclosing Result return, got {result}"
        ));
    };
    let mut error = err.as_ref().clone();
    for (step, actual) in errors {
        if *actual == Kind::Bottom || *actual == error {
            continue;
        }
        if error != Kind::Bottom {
            return Err(format!(
                "line {}: postfix ? cannot propagate {actual} as {error}; convert it with mapErr",
                line_of(*step)
            ));
        }
        error = actual.clone();
    }
    Ok(Kind::result(ok.as_ref().clone(), error))
}

impl Plan {
    pub(super) fn eval_boundary<const RECORD: bool>(
        &self,
        block: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        match self.evaluate_steps::<RECORD>(block.steps.clone(), run, record) {
            Ok(()) => Ok(run.values[block.result].clone()),
            Err(Exit::Return(value)) => Ok(value),
            Err(failure) => Err(failure),
        }
    }

    pub(super) fn eval_map_err<const RECORD: bool>(
        &self,
        src: usize,
        input: usize,
        mapper: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let Scalar::Result(result) = &run.values[src] else {
            unreachable!("checked mapErr operand")
        };
        let Err(error) = result else {
            return Ok(run.values[src].clone());
        };
        run.values[input] = error.as_ref().clone();
        let mapped = self.eval_boundary::<RECORD>(mapper, run, record)?;
        Ok(Scalar::Result(Err(mapped.into())))
    }

    pub(super) fn eval_map<const RECORD: bool>(
        &self,
        src: usize,
        item: usize,
        body: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let items = match &run.values[src] {
            Scalar::Seq(items) | Scalar::Dense { cells: items, .. } => items.clone(),
            _ => unreachable!("checked map input"),
        };
        let mut output = Vec::with_capacity(items.len());
        for value in items.iter() {
            run.values[item] = value.clone();
            output.push(self.eval_boundary::<RECORD>(body, run, record)?);
        }
        Ok(Scalar::Seq(output.into()))
    }

    pub(super) fn eval_try_fold<const RECORD: bool>(
        &self,
        index: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[index];
        let ScalarOp::TryFold {
            seed,
            arguments: [state_slot, item_slot],
            body,
        } = &step.op
        else {
            unreachable!("tryFold operation");
        };
        let items = match &run.values[step.src] {
            Scalar::Seq(items) | Scalar::Dense { cells: items, .. } => items.clone(),
            _ => unreachable!("checked tryFold input"),
        };
        let mut state: Arc<Scalar> = run.values[*seed].clone().into();
        for item in items.iter() {
            run.values[*state_slot] = state.as_ref().clone();
            run.values[*item_slot] = item.clone();
            let result = self.eval_boundary::<RECORD>(body, run, record)?;
            match result {
                Scalar::Result(Ok(next)) => {
                    collections::check_value(&next, &self.slots[*seed]).map_err(|error| {
                        let mut failure =
                            ExecutionFailure::new(FailureClass::Postcondition, "tryFold", error);
                        failure.declaration = step.origin.clone().map(Box::new);
                        failure.call = step.call.clone().map(Box::new);
                        failure
                    })?;
                    state = next;
                }
                Scalar::Result(Err(_)) => return Ok(result),
                _ => unreachable!("checked tryFold step"),
            }
        }
        Ok(Scalar::Result(Ok(state)))
    }
}
