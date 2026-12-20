//! Generate a finite native suite from the same contracts used for execution.
use super::{MAX_NODES, Status, relative_path};
use crate::{
    ExecutionFailure, FailureClass, Graph,
    cases::{GENERATOR, Generator, V1_MAX_LENGTH, generated_vectors},
    modules::Project,
};
use serde::Serialize;

#[derive(Default, Serialize)]
pub struct CheckedFailures {
    pub arithmetic: usize,
    pub bounds: usize,
    pub precondition: usize,
    pub postcondition: usize,
    pub predicate_evaluation: usize,
}

impl CheckedFailures {
    pub fn total(&self) -> usize {
        self.arithmetic
            + self.bounds
            + self.precondition
            + self.postcondition
            + self.predicate_evaluation
    }

    fn count(&mut self, failure: &ExecutionFailure) -> Result<(), String> {
        let count = match failure.class {
            FailureClass::Arithmetic => &mut self.arithmetic,
            FailureClass::Bounds => &mut self.bounds,
            FailureClass::Precondition => &mut self.precondition,
            FailureClass::Postcondition => &mut self.postcondition,
            FailureClass::PredicateEvaluation => &mut self.predicate_evaluation,
            _ => return Err(format!("cannot finish spec tests: {:?}", failure.class)),
        };
        *count += 1;
        Ok(())
    }
}

#[derive(Serialize)]
pub struct GuaranteeTrials {
    pub line: usize,
    pub passed: usize,
    pub violated: usize,
    pub predicate_failures: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure_draw: Option<usize>,
}

#[derive(Serialize)]
pub struct SpecReport {
    pub suite: &'static str,
    pub definition: String,
    pub module: std::path::PathBuf,
    pub status: Status,
    generator: Generator,
    pub max_length: u32,
    pub draws: usize,
    pub invalid_inputs: usize,
    pub successful_returns: usize,
    /// The implementation failed before its entry guarantees could be evaluated.
    pub vacuous_inputs: usize,
    pub checked_failures: CheckedFailures,
    pub guarantees: Vec<GuaranteeTrials>,
}

impl Project {
    /// Test one local scoped spec of the selected module on the integer-vector graph.
    pub fn test_spec(&self, only: Option<&str>) -> Result<SpecReport, String> {
        let entry = &self.workspace.entry;
        let definition = self.files[entry].module.select_spec(only, false)?;
        let linked = self.link_definition(entry, definition)?;
        if !crate::report_header(&linked.source)
            && crate::composite::Program::uses_extensions(&linked.source)
        {
            return Err("spec tests require the checked integer-vector graph".into());
        }
        let graph = crate::parse(&linked.source).map_err(|error| linked.diagnostic(error))?;
        if graph.nodes.len() > MAX_NODES {
            return Err(format!("spec tests exceed the {MAX_NODES}-node limit"));
        }

        let mut report = SpecReport {
            suite: "spec",
            definition: definition.name.text.clone(),
            module: relative_path(entry, &self.workspace.root),
            status: Status::Inconclusive,
            generator: GENERATOR,
            max_length: V1_MAX_LENGTH,
            draws: 0,
            invalid_inputs: 0,
            successful_returns: 0,
            vacuous_inputs: 0,
            checked_failures: CheckedFailures::default(),
            guarantees: definition
                .clauses
                .iter()
                .filter(|clause| clause.text.starts_with("ensures"))
                .map(|clause| GuaranteeTrials {
                    line: clause.line + 1,
                    passed: 0,
                    violated: 0,
                    predicate_failures: 0,
                    first_failure_draw: None,
                })
                .collect(),
        };
        report.run(&graph)?;
        Ok(report)
    }
}

impl SpecReport {
    fn run(&mut self, graph: &Graph) -> Result<(), String> {
        let guarantees: Vec<_> = graph
            .contracts
            .iter()
            .filter(|c| c.output.is_some())
            .collect();
        if guarantees.len() != self.guarantees.len() {
            return Err("spec test lowering changed the number of guarantees".into());
        }
        for (draw, input) in generated_vectors().enumerate() {
            self.draws += 1;
            if let Err(failure) = graph.admit_checked(&input) {
                if failure.class == FailureClass::Precondition {
                    self.invalid_inputs += 1;
                } else {
                    self.checked_failures.count(&failure)?;
                }
                continue;
            }
            let values = match graph.body_checked(input, false) {
                Ok(values) => values,
                Err(failure) => {
                    self.vacuous_inputs += 1;
                    self.checked_failures.count(&failure)?;
                    continue;
                }
            };
            let mut first_failure = None;
            for (clause, trials) in guarantees.iter().zip(&mut self.guarantees) {
                match graph.check_postcondition(clause, &values) {
                    Ok(()) => trials.passed += 1,
                    Err(failure) => {
                        match failure.class {
                            FailureClass::Postcondition => trials.violated += 1,
                            FailureClass::PredicateEvaluation => trials.predicate_failures += 1,
                            _ => {
                                return Err(format!("cannot check guarantee: {:?}", failure.class));
                            }
                        }
                        trials.first_failure_draw.get_or_insert(draw);
                        first_failure.get_or_insert(failure);
                    }
                }
            }
            // Preserve runtime failure order in draw totals, while checking
            // later pure guarantees independently on the same returned values.
            if let Some(failure) = first_failure {
                self.checked_failures.count(&failure)?;
            } else {
                self.successful_returns += 1;
            }
        }
        self.status = if self.checked_failures.precondition != 0
            || self.checked_failures.postcondition != 0
            || self.guarantees.iter().any(|g| g.violated != 0)
        {
            Status::Failed
        } else if self.successful_returns == 0
            || self.guarantees.is_empty()
            || self.checked_failures.predicate_evaluation != 0
        {
            Status::Inconclusive
        } else {
            Status::Passed
        };
        Ok(())
    }
}
