//! Properties over text, records, variants and other typed values.
use super::{
    CaseResult, Status, make_failure_relative,
    property::{BOUNDS, TrialCounts},
    relative_message,
};
use crate::{
    ExecutionFailure, ExecutionLimits, FailureClass, SourceSpan,
    composite::scalars::{Plan, REQUIRE, Scalar, generate::Domain, shown},
    modules::{Linked, NativeSuite, PropertyGenerator, TestCase, TestDeclaration},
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

pub(super) fn is_rejected(failure: &ExecutionFailure) -> bool {
    failure.class == FailureClass::Diagnostic && failure.operation.as_deref() == Some(REQUIRE)
}

/// A generator that only the integer-vector evaluator could draw.
pub(super) fn undrawable(property: &TestDeclaration) -> Option<&PropertyGenerator> {
    let mut generators = property.generators.iter();
    generators.find(|g| g.ty.text.split_whitespace().next() == Some("Vec"))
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
            && let Some(vector) = undrawable(self.project.native_declaration(case))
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
        let trial = Trial {
            suite: self,
            case,
            linked: &linked,
            plan: &plan,
            domain: &domain,
            limits: ExecutionLimits::default(),
        };
        let bounds = (BOUNDS.valid_trials, REJECTION_LIMIT);
        let (counts, outcome) = trial.run(bounds, |draw| domain.draw(seed, draw));
        match outcome {
            Outcome::Passed => {}
            Outcome::Inconclusive(reason) => {
                result.status = Status::Inconclusive;
                result.detail = Some(reason.into());
            }
            Outcome::Failed(inputs, failure) => {
                let drawn: Vec<_> = generators
                    .iter()
                    .zip(&inputs)
                    .map(|(generator, value)| format!("{} = {}", generator.name.text, shown(value)))
                    .collect();
                result.status = Status::Failed;
                result.detail = Some(format!("fails for {}", drawn.join(", ")));
                result.failure = Some(failure);
            }
        }
        result.trials = Some(counts);
    }
}

/// A compiled property.
pub(super) struct Trial<'a> {
    pub suite: &'a NativeSuite,
    pub case: &'a TestCase,
    pub linked: &'a Linked,
    pub plan: &'a Plan,
    pub domain: &'a Domain<'a>,
    /// An input that needs more than this is not counted.
    pub limits: ExecutionLimits,
}

/// What a property has done so far.
#[derive(Default)]
pub(super) struct Progress {
    pub counts: TrialCounts,
    /// The requirements alone, compiled at the first failure.
    requirements: Option<Result<Plan, String>>,
}

pub(super) enum Outcome {
    Passed,
    Inconclusive(&'static str),
    /// The reduced inputs and how they fail.
    Failed(Vec<Scalar>, ExecutionFailure),
}

impl Trial<'_> {
    fn check(&self, plan: &Plan, inputs: &[Scalar]) -> Result<(), ExecutionFailure> {
        if self.limits.enabled() {
            plan.run_within(inputs, self.limits)
        } else {
            plan.run_machine::<false>(inputs, |_| {}).map(drop)
        }
    }

    /// Run on the inputs that `next` gives until `valid` of them are accepted
    /// or `rejected` are refused.
    fn run(
        &self,
        (valid, rejected): (u32, u32),
        mut next: impl FnMut(u32) -> Vec<Scalar>,
    ) -> (TrialCounts, Outcome) {
        let mut state = Progress::default();
        let outcome = loop {
            if state.counts.valid == valid {
                break Outcome::Passed;
            }
            if state.counts.rejected == rejected {
                break Outcome::Inconclusive(if state.counts.valid == 0 {
                    "no valid property trials before the rejection limit"
                } else {
                    "property rejection limit exhausted"
                });
            }
            let inputs = next(state.counts.draws);
            if let Some(outcome) = self.step(&mut state, inputs, &|| false) {
                break outcome;
            }
        };
        (state.counts, outcome)
    }

    /// Run on one input. An outcome ends the property. `late` ends the
    /// reduction of a failure early.
    pub(super) fn step(
        &self,
        state: &mut Progress,
        inputs: Vec<Scalar>,
        late: &dyn Fn() -> bool,
    ) -> Option<Outcome> {
        let counts = &mut state.counts;
        counts.draws += 1;
        let Err(failure) = self.check(self.plan, &inputs) else {
            counts.valid += 1;
            return None;
        };
        if is_rejected(&failure) {
            counts.rejected += 1;
            return None;
        }
        if self.limits.enabled() && failure.class == FailureClass::ResourceLimit {
            return None;
        }
        // Run the requirements alone to see whether they caused the failure.
        let requirements = state.requirements.get_or_insert_with(|| {
            self.suite
                .project
                .compile_values(self.case, true)
                .map(|(_, plan)| plan)
        });
        let valid = |inputs: &[Scalar]| {
            requirements
                .as_ref()
                .is_ok_and(|plan| self.check(plan, inputs).is_ok())
        };
        if !valid(&inputs) {
            return Some(Outcome::Inconclusive(
                "property requirement could not be evaluated",
            ));
        }
        counts.valid += 1;
        let original = identity(&failure);
        let inputs = self.domain.shrink(inputs, SHRINK_CHECKS, |inputs| {
            !late()
                && self
                    .check(self.plan, inputs)
                    .is_err_and(|failure| identity(&failure) == original)
                && valid(inputs)
        });
        let failure = self
            .check(self.plan, &inputs)
            .expect_err("reduction keeps the failure");
        let mut failure = self.linked.execution_failure(failure);
        make_failure_relative(&mut failure, &self.suite.project.workspace.root);
        Some(Outcome::Failed(inputs, failure))
    }
}
