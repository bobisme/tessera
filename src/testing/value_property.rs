//! Properties over text, records, variants and other typed values.
use super::{
    CaseResult, Status, make_failure_relative,
    property::{BOUNDS, TrialCounts},
    relative_message,
};
use crate::{
    ExecutionFailure, FailureClass, SourceSpan,
    composite::scalars::{Plan, REQUIRE, Scalar, shown},
    modules::{NativeSuite, TestCase},
};

/// Rejected draws are cheap here, and a requirement such as
/// `0 ≤ at ≤ length(text)` rejects many.
pub(super) const REJECTION_LIMIT: u32 = 2000;

const SHRINK_CHECKS: u32 = 5000;

/// Where and how a trial failed. Reduction keeps this, so that it cannot
/// wander from one mistake to another.
#[derive(PartialEq)]
struct Identity {
    class: FailureClass,
    operation: Option<String>,
    declaration: Option<Box<SourceSpan>>,
    call: Option<Box<SourceSpan>>,
}

fn identity(failure: &ExecutionFailure) -> Identity {
    Identity {
        class: failure.class,
        operation: failure.operation.clone(),
        declaration: failure.declaration.clone(),
        call: failure.call.clone(),
    }
}

fn run(plan: &Plan, inputs: &[Scalar]) -> Result<(), ExecutionFailure> {
    plan.run_machine::<false>(inputs, |_| {}).map(drop)
}

pub(super) fn rejected(failure: &ExecutionFailure) -> bool {
    failure.class == FailureClass::Diagnostic && failure.operation.as_deref() == Some(REQUIRE)
}

impl NativeSuite {
    /// `refusal` is why the integer-vector evaluator could not take a property
    /// whose generators it supports.
    pub(super) fn run_value_property(
        &self,
        case: &TestCase,
        refusal: Option<String>,
        seed: u64,
        result: &mut CaseResult,
    ) {
        let root = &self.project.workspace.root;
        let generators = &self.project.native_declaration(case).generators;
        if refusal.is_none()
            && let Some(vector) = generators
                .iter()
                .find(|g| g.ty.text.split_whitespace().next() == Some("Vec"))
        {
            result.status = Status::Unsupported;
            result.detail = Some(format!(
                "cannot draw '{} : {}'; use Seq, or exactly 'xs : Vec Int n, k : Int'",
                vector.name.text, vector.ty.text
            ));
            return;
        }
        let (linked, plan) = match self.project.compile_values(case, false) {
            Ok(compiled) => compiled,
            Err(error) => {
                let detail = refusal
                    .filter(|_| !self.project.needs_values(case))
                    .unwrap_or(error);
                result.status = Status::Failed;
                result.detail = Some(relative_message(&detail, root));
                return;
            }
        };
        let types = linked.linked_types.as_ref().expect("linked scalar types");
        let domain = match plan.domain(types) {
            Ok(domain) => domain,
            Err(error) => {
                (result.status, result.detail) = match refusal {
                    Some(refusal) if !self.project.needs_values(case) => {
                        (Status::Failed, Some(relative_message(&refusal, root)))
                    }
                    _ => (Status::Unsupported, Some(error)),
                };
                return;
            }
        };
        let mut counts = TrialCounts::default();
        let mut requirements = None;
        let inconclusive = loop {
            if counts.valid == BOUNDS.valid_trials {
                break None;
            }
            if counts.rejected == REJECTION_LIMIT {
                break Some(if counts.valid == 0 {
                    "no valid property trials before the rejection limit"
                } else {
                    "property rejection limit exhausted"
                });
            }
            let inputs = domain.draw(seed, counts.draws);
            counts.draws += 1;
            let Err(failure) = run(&plan, &inputs) else {
                counts.valid += 1;
                continue;
            };
            if rejected(&failure) {
                counts.rejected += 1;
                continue;
            }
            // Run the requirements alone to see whether they caused the failure.
            let requirements = requirements.get_or_insert_with(|| {
                self.project
                    .compile_values(case, true)
                    .map(|(_, plan)| plan)
            });
            let valid = |inputs: &[Scalar]| {
                requirements
                    .as_ref()
                    .is_ok_and(|plan| run(plan, inputs).is_ok())
            };
            if !valid(&inputs) {
                break Some("property requirement could not be evaluated");
            }
            counts.valid += 1;
            let original = identity(&failure);
            let inputs = domain.shrink(inputs, SHRINK_CHECKS, |inputs| {
                run(&plan, inputs).is_err_and(|failure| identity(&failure) == original)
                    && valid(inputs)
            });
            let failure = run(&plan, &inputs).expect_err("reduction keeps the failure");
            let mut failure = linked.execution_failure(failure);
            make_failure_relative(&mut failure, root);
            let drawn: Vec<_> = generators
                .iter()
                .zip(&inputs)
                .map(|(generator, value)| format!("{} = {}", generator.name.text, shown(value)))
                .collect();
            result.status = Status::Failed;
            result.detail = Some(format!("fails for {}", drawn.join(", ")));
            result.failure = Some(failure);
            break None;
        };
        if let Some(reason) = inconclusive {
            result.status = Status::Inconclusive;
            result.detail = Some(reason.into());
        }
        result.trials = Some(counts);
    }
}
