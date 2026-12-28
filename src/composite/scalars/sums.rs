pub(super) use super::value_ops::linear_items;
use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, items::Items, ranges::Parts};
use crate::observe::coverage::ScalarEvent;
use crate::{ExecutionFailure, FailureClass};
use std::sync::Arc;

#[cfg(test)]
thread_local! {
    static REUSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn mapped_accumulators_reuse_only_unretained_states() {
    for (op, ty, expected, reused) in [
        ("fold", "Seq I64", "[11, 12]", 2),
        (
            "scan",
            "Seq (Seq I64)",
            "[[2, 3], [4, 5], [7, 8], [11, 12]]",
            0,
        ),
    ] {
        let source = format!(
            "main : Seq I64 × Seq I64 → {ty}\nadvance(state, amount) ← state → map(x ↦ x + amount)\nmain(seed, xs) ← {op}(advance, seed, xs)"
        );
        let mut program = crate::composite::Program::parse(&source).unwrap();
        let plan = program.scalars.as_mut().unwrap();
        let raw = "[[1,2],[1,2,3,4]]";
        REUSED.set(0);
        let reference = plan.run_ordered(raw, false, None, true, false).unwrap();
        assert_eq!(reference.0, format!("⟨result: {expected}⟩"));
        plan.run_ordered(raw, true, None, false, false).unwrap();
        assert_eq!(REUSED.get(), 0);
        assert_eq!(
            plan.run_ordered(raw, false, None, false, false).unwrap(),
            reference
        );
        assert_eq!(REUSED.get(), reused, "{op}");
        let bad = "[[1,2],[1,2,9223372036854775803]]";
        let failure = plan.run_ordered(bad, false, None, true, false).unwrap_err();
        assert_eq!(
            plan.run_ordered(bad, false, None, false, false)
                .unwrap_err(),
            failure
        );
        plan.require_verified_optimizations();
        REUSED.set(0);
        assert_eq!(
            plan.run_ordered(raw, false, None, false, false).unwrap(),
            reference
        );
        assert_eq!(
            plan.run_ordered(bad, false, None, false, false)
                .unwrap_err(),
            failure
        );
        assert_eq!(REUSED.get(), 0);
    }
}

/// The items of a sequence or vector, kept whatever happens to its slot.
pub(super) fn snapshot(value: &Scalar) -> Items<Scalar> {
    match value {
        Scalar::Seq(items) => items.clone(),
        Scalar::Dense { cells, .. } => cells.clone().into(),
        _ => unreachable!("checked sequence or vector"),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Sum {
    None,
    Some,
    Ok,
    Err,
    GetOr(usize),
    Discard,
    Propagate,
    /// The value, or a stop with the error.
    Must,
}

impl Sum {
    pub(crate) fn unary(name: &str) -> Option<Self> {
        Some(match name {
            "Some" | "some" => Self::Some,
            "Ok" => Self::Ok,
            "Err" => Self::Err,
            "discard" => Self::Discard,
            "must" => Self::Must,
            _ => return None,
        })
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Some => "Some",
            Self::Ok => "Ok",
            Self::Err => "Err",
            Self::GetOr(_) => "getOr",
            Self::Discard => "discard",
            Self::Propagate => "?",
            Self::Must => "must",
        }
    }

    pub(super) fn kind(self, src: &Kind, slots: &[Kind]) -> Result<Kind, String> {
        if matches!(self, Self::GetOr(_) | Self::Propagate | Self::Must) {
            src.require_public(self.name())?;
        }
        Ok(match (self, src) {
            (Self::None, _) => Kind::Option(Kind::Bottom.into()),
            (Self::Some, _) => Kind::Option(src.clone().into()),
            (Self::Ok, _) => Kind::result(src.clone(), Kind::Bottom),
            (Self::Err, _) => Kind::result(Kind::Bottom, src.clone()),
            (Self::GetOr(id), Kind::Option(el) | Kind::Result(el, _)) => {
                el.common(&slots[id]).ok_or_else(|| {
                    format!(
                        "getOr expects a fallback compatible with {el}, got {}",
                        slots[id]
                    )
                })?
            }
            (Self::Discard, Kind::Result(..)) => Kind::Unit,
            (Self::Must, Kind::Result(_, error)) if !error.formats() => {
                return Err(format!("must cannot show an error of type {error}"));
            }
            (Self::Must, Kind::Option(value) | Kind::Result(value, _)) => value.as_ref().clone(),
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
            (Self::GetOr(id), Scalar::Result(value)) => {
                value.as_deref().unwrap_or(&slots[id]).clone()
            }
            (Self::Discard, _) => Scalar::Unit,
            (Self::Must, Scalar::Option(Some(value)) | Scalar::Result(Ok(value))) => {
                value.as_ref().clone()
            }
            (Self::Must, Scalar::Option(None)) => {
                return Err(stop(FailureClass::Precondition, NO_VALUE));
            }
            (Self::Must, Scalar::Result(Err(error))) => {
                return Err(stopped(error).into());
            }
            (Self::Propagate, Scalar::Result(Ok(value))) => value.as_ref().clone(),
            (Self::Propagate, Scalar::Result(Err(_))) => return Err(Exit::Return(src.clone())),
            _ => unreachable!("checked sum operation"),
        })
    }
}

/// What `must` ends with for this error. The step adds the places.
pub(super) fn stopped(error: &Scalar) -> ExecutionFailure {
    let mut text = MUST.to_owned();
    super::value_ops::interpolate(&mut text, error);
    let class = if matches!(error, Scalar::IoError(_)) {
        FailureClass::HostOperation
    } else {
        FailureClass::Precondition
    };
    ExecutionFailure::new(class, "must", text)
}

fn stop(class: FailureClass, why: &str) -> Exit {
    ExecutionFailure::new(class, "must", format!("{MUST}{why}")).into()
}

/// What stands in front of the error.
pub(super) const MUST: &str = "must: ";
/// Instead of an error, for a `None`.
pub(super) const NO_VALUE: &str = "there is no value";

impl Kind {
    pub(super) fn result(ok: Self, err: Self) -> Self {
        Self::Result(ok.into(), err.into())
    }
}

pub(super) fn boundary_kind(
    result: &Kind,
    errors: &[(usize, Kind)],
    expected: Option<&Kind>,
    line_of: impl Fn(usize) -> usize,
) -> Result<Kind, String> {
    let line = line_of(errors[0].0);
    let Kind::Result(ok, err) = result else {
        return Err(format!(
            "line {line}: postfix ? needs an enclosing Result return, got {result}"
        ));
    };
    let declared_error = match expected {
        Some(Kind::Result(_, err)) => Some(err.as_ref()),
        _ => None,
    };
    let mut error = err.as_ref().clone();
    for (step, actual) in errors {
        let cannot_propagate = |target: &Kind| {
            format!(
                "line {}: postfix ? cannot propagate {actual} as {error}; convert it with mapErr",
                line_of(*step),
                error = target,
            )
        };
        if let Some(declared) = declared_error
            && !declared.accepts(actual)
        {
            return Err(cannot_propagate(declared));
        }
        error = super::error_sets::join(&error, actual).ok_or_else(|| cannot_propagate(&error))?;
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
        index: usize,
        item: usize,
        body: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let items = snapshot(&run.values[self.steps[index].src]);
        let parts = Parts::new(self, index);
        // A repeated block may leave its previous output in this SSA
        // destination. Its operands (including the mapper) precede this
        // definition. Snapshotting the input above also pins any alias.
        if run.optimize
            && let Scalar::Seq(mut previous) =
                std::mem::replace(&mut run.values[index + 1], Scalar::Unit)
            && previous.len() == items.len()
            && let Some(buffer) = previous.get_mut()
        {
            for (slot, value) in buffer.iter_mut().zip(items.values()) {
                run.values[item] = value;
                *slot = self.eval_boundary::<RECORD>(body, run, record)?;
                parts.add(slot)?;
            }
            #[cfg(test)]
            REUSED.set(REUSED.get() + 1);
            return Ok(Scalar::Seq(previous));
        }
        let mut output = Vec::with_capacity(items.len());
        for value in items.values() {
            run.enter_iteration(&self.steps[index])?;
            run.values[item] = value;
            let value = self.eval_boundary::<RECORD>(body, run, record)?;
            parts.add(&value)?;
            output.push(value);
        }
        Ok(Scalar::Seq(output.into()))
    }

    pub(super) fn eval_par_map(
        &self,
        index: usize,
        items: &[Scalar],
        item: usize,
        body: &Block,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<Scalar, Exit> {
        let inputs = &run.inputs[..];
        let parts = Parts::new(self, index);
        // Copy only admitted captures; unrelated sockets and stream
        // continuations stay in the parent evaluator.
        let captures: std::collections::BTreeSet<_> =
            super::streams::captures(body, &self.steps[body.steps.clone()]).collect();
        let values = &run.values;
        let depth = run.depth;
        let chunks = crate::parallel::Workers::available().map_chunks(items, |_, chunk| {
            let mut worker = Evaluation {
                inputs: inputs.into(),
                values: vec![Scalar::Unit; values.len()],
                warnings: Vec::new(),
                output: None,
                provider: None,
                reference: false,
                optimize: true,
                worker: true,
                meter: Default::default(),
                fold_indexes: Default::default(),
                depth,
                tasks: Default::default(),
                task_checkpoint: None,
            };
            for &slot in &captures {
                worker.values[slot] = values[slot].clone();
            }
            let mut output = Vec::with_capacity(chunk.len());
            for value in chunk {
                worker.values[item] = value.clone();
                let value = self.eval_boundary::<false>(
                    body,
                    &mut worker,
                    &mut super::observer(&mut |_| {}),
                )?;
                parts.add(&value)?;
                output.push(value);
            }
            Ok::<_, Exit>((output, worker.warnings))
        });
        let mut output = Vec::with_capacity(items.len());
        for chunk in chunks {
            let (items, warnings) = chunk?;
            output.extend(items);
            run.warnings.extend(warnings);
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
        let items = snapshot(&run.values[step.src]);
        let mut state: Arc<Scalar> = run.values[*seed].clone().into();
        self.release(index, run);
        for item in items.values() {
            run.enter_iteration(step)?;
            run.values[*state_slot] = Arc::unwrap_or_clone(state);
            run.values[*item_slot] = item;
            let result = self.eval_boundary::<RECORD>(body, run, record)?;
            match result {
                Scalar::Result(Ok(next)) => {
                    let actual = self.slots[body.result].ok_or_self();
                    super::check_from(actual, &next, &self.slots[*seed]).map_err(|error| {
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

super::stored::stored! { enum Sum { None, Some, Ok, Err, GetOr(slot), Discard, Propagate, Must } }
