use super::{
    CaseResult, CoverageEvent, Outcome, Program, RunFailure, Status, relative_path, report_failure,
};
use crate::{
    ExecutionFailure, FailureClass, Value,
    cases::Site,
    modules::{Linked, TestDeclaration},
    random::{Distribution, Key, Label},
    source,
};
use crate::{type_syntax, types};
use serde::{Deserialize, Serialize};
use std::path::Path;

const VERSION: &str = "dependent-int-vector/1";
const EDGES: &[i64] = &[0, 1, -1, i64::MIN, i64::MAX];

pub(crate) struct Generators<'a> {
    pub vector: &'a str,
    pub length: &'a str,
    pub index: &'a str,
    /// Whether the numbers are I64 instead of Int.
    pub sized: bool,
    dependent_index: bool,
}

impl<'a> Generators<'a> {
    pub(crate) fn from_test(test: &'a TestDeclaration) -> Option<Self> {
        let [vector, index] = test.generators.as_slice() else {
            return None;
        };
        let ty = type_syntax::read(&vector.ty.text);
        let (element, [type_syntax::Length::Named(length)]) = types::vector(&ty)? else {
            return None;
        };
        let element = element.written;
        if !matches!(element, "Int" | "I64") {
            return None;
        }
        let vector = vector.name.text.as_str();
        let name = index.name.text.as_str();
        if index.ty.text != element || *length == vector || *length == name {
            return None;
        }
        let dependent_index = test.body[1..]
            .iter()
            .take_while(|part| part.text.split_whitespace().next() == Some("requires"))
            .any(|part| {
                let words: Vec<_> = source::scan(&part.text)
                    .tokens
                    .iter()
                    .map(|token| &part.text[token.span.clone()])
                    .collect();
                let ["requires", "0", "≤", index, "≤", upper @ ..] = words.as_slice() else {
                    return false;
                };
                *index == name
                    && (upper == [*length]
                        || upper == ["length", vector]
                        || upper == ["length", "(", vector, ")"])
            });
        Some(Self {
            vector,
            length,
            index: name,
            sized: element == "I64",
            dependent_index,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bounds {
    max_length: u32,
    pub(super) valid_trials: u32,
    rejection_limit: u32,
    shrink_attempts: u32,
}

impl Bounds {
    pub(crate) fn contains_draw(self, draw: u32) -> bool {
        draw < self.valid_trials + self.rejection_limit - 1
    }
}

pub(crate) const BOUNDS: Bounds = Bounds {
    max_length: 16,
    valid_trials: 100,
    rejection_limit: 256,
    shrink_attempts: 512,
};

pub(super) fn report_bounds(seed: u64) -> super::PropertyBounds {
    super::PropertyBounds {
        generator: VERSION,
        value_generator: crate::composite::scalars::generate::VERSION,
        value_rejection_limit: super::value_property::REJECTION_LIMIT,
        seed,
        max_length: BOUNDS.max_length,
        valid_trials: BOUNDS.valid_trials,
        rejection_limit: BOUNDS.rejection_limit,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Version {
    #[serde(rename = "dependent-int-vector/1")]
    V1,
}

#[derive(Serialize, Default)]
pub struct TrialCounts {
    pub draws: u32,
    pub valid: u32,
    pub rejected: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    n: u32,
    xs: Vec<i64>,
    k: i64,
}

impl Input {
    pub(crate) fn bounded(&self, bounds: Bounds) -> bool {
        self.xs.len() == self.n as usize && self.n <= bounds.max_length
    }

    fn values(&self) -> Vec<Value> {
        vec![
            Value::Vector(self.xs.clone()),
            Value::Int(self.n.into()),
            Value::Int(self.k),
        ]
    }

    pub(crate) fn simpler_than(&self, other: &Self) -> bool {
        let complexity = |input: &Self| {
            let weight = input
                .xs
                .iter()
                .map(|n| u128::from(n.unsigned_abs()))
                .sum::<u128>();
            (input.n, input.k.unsigned_abs(), weight)
        };
        complexity(self) < complexity(other)
    }
}

pub(crate) struct Sampler {
    key: Key,
    dependent_index: bool,
}

impl Sampler {
    pub(crate) fn new(seed: u64, generators: &Generators<'_>) -> Self {
        Self {
            key: Key::new(seed).derive(Label::Text(VERSION.into())),
            dependent_index: generators.dependent_index,
        }
    }

    pub(crate) fn draw(&self, draw: u32) -> Result<Input, String> {
        let key = self.key.derive(Label::Int(draw.into()));
        let sample = |field: &str, lower, upper, at| {
            key.derive(Label::Text(field.into()))
                .prepare(Distribution::UniformI64 { lower, upper })
                .and_then(|draw| draw.at(at))
                .map_err(|_| "property sampler could not draw an integer".to_owned())
        };
        // A fixed prefix covers boundary shapes, values and dependent indices
        // regardless of seed. Subsequent draws use independently keyed fields.
        let n = match draw {
            0 => 0,
            1..=5 => 1,
            6..=7 => 2,
            8 => i64::from(BOUNDS.max_length),
            _ => sample("n", 0, i64::from(BOUNDS.max_length) + 1, 0)?,
        };
        let mut xs = Vec::with_capacity(n as usize);
        for i in 0..n as u64 {
            let element = match draw {
                1..=5 => EDGES[draw as usize - 1],
                6 => 2,
                7 => EDGES[3 + i as usize],
                8 => 0,
                _ => match sample("element kind", 0, 4, i)? {
                    0 => EDGES[sample("edge", 0, EDGES.len() as i64, i)? as usize],
                    1 => sample("small", -4, 5, i)?,
                    _ => sample("wide", i64::MIN, i64::MAX, i)?,
                },
            };
            xs.push(element);
        }
        let k = match draw {
            0 | 1 => 0,
            2..=8 => n,
            _ if self.dependent_index => sample("k", 0, n + 1, 0)?,
            _ => match sample("index kind", 0, 4, 0)? {
                0 => EDGES[sample("index edge", 0, EDGES.len() as i64, 0)? as usize],
                1 => sample("index small", -4, n + 5, 0)?,
                2 => sample("k", 0, n + 1, 0)?,
                _ => sample("index wide", i64::MIN, i64::MAX, 0)?,
            },
        };
        Ok(Input { n: n as u32, xs, k })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Identity {
    Assertion {
        step: usize,
        line: usize,
    },
    Checked {
        step: usize,
        line: usize,
        class: FailureClass,
        node: usize,
        declaration: Option<Site>,
        call: Option<Site>,
    },
}

impl Identity {
    fn from_failure(failure: &RunFailure, program: &Program) -> Option<Self> {
        if failure.exhausted || program.steps[failure.step].requirement {
            return None;
        }
        let RunFailure { step, line, .. } = *failure;
        let Some(execution) = &failure.execution else {
            return Some(Self::Assertion { step, line });
        };
        if !matches!(
            execution.class,
            FailureClass::Arithmetic
                | FailureClass::Bounds
                | FailureClass::Precondition
                | FailureClass::Postcondition
                | FailureClass::PredicateEvaluation
        ) {
            return None;
        }
        let site = |span| Site::from_span(span).ok();
        Some(Self::Checked {
            step,
            line,
            class: execution.class,
            node: failure.node?,
            declaration: execution.declaration.as_deref().and_then(site),
            call: execution.call.as_deref().and_then(site),
        })
    }

    pub(crate) fn reproduces(&self, program: &Program, input: &Input) -> bool {
        program
            .run(input.values())
            .err()
            .and_then(|failure| Self::from_failure(&failure, program))
            .as_ref()
            == Some(self)
    }
}

pub(crate) struct Counterexample {
    pub draw: u32,
    pub input: Input,
    pub failure: Identity,
    execution: Option<Box<ExecutionFailure>>,
}

pub(crate) enum Search {
    Passed,
    Inconclusive(&'static str),
    Failed(Counterexample),
}

pub(crate) fn search(program: &Program, sampler: &Sampler) -> (TrialCounts, Search) {
    search_observed(program, sampler, |_| {})
}

fn search_observed(
    program: &Program,
    sampler: &Sampler,
    mut observe: impl FnMut(CoverageEvent),
) -> (TrialCounts, Search) {
    let mut counts = TrialCounts::default();
    loop {
        let draw = counts.draws;
        let Ok(input) = sampler.draw(draw) else {
            break (
                counts,
                Search::Inconclusive("property sampler exhausted its retry budget"),
            );
        };
        counts.draws += 1;
        match program.run_observed(input.values(), &mut observe) {
            Ok(Outcome::Passed) => counts.valid += 1,
            Ok(Outcome::Rejected) => counts.rejected += 1,
            Err(observed) => {
                if let Some(failure) = Identity::from_failure(&observed, program) {
                    counts.valid += 1;
                    break (
                        counts,
                        Search::Failed(Counterexample {
                            draw,
                            input,
                            failure,
                            execution: observed.execution,
                        }),
                    );
                }
                let reason = if observed.exhausted {
                    "property trial exhausted its work budget"
                } else if program.steps[observed.step].requirement {
                    "property requirement could not be evaluated"
                } else {
                    "property trial could not be evaluated"
                };
                break (counts, Search::Inconclusive(reason));
            }
        }
        if counts.valid == BOUNDS.valid_trials {
            break (counts, Search::Passed);
        }
        if counts.rejected == BOUNDS.rejection_limit {
            let reason = if counts.valid == 0 {
                "no valid property trials before the rejection limit"
            } else {
                "property rejection limit exhausted"
            };
            break (counts, Search::Inconclusive(reason));
        }
    }
}

pub(super) fn run_case(
    result: &mut CaseResult,
    linked: &Linked,
    program: &Program,
    generators: &Generators<'_>,
    seed: u64,
    root: &Path,
    observe: &mut impl FnMut(CoverageEvent),
) {
    let (counts, outcome) = search_observed(program, &Sampler::new(seed, generators), observe);
    result.trials = Some(counts);
    match outcome {
        Search::Passed => {}
        Search::Inconclusive(detail) => {
            result.status = Status::Inconclusive;
            result.detail = Some(detail.into());
        }
        Search::Failed(example) => {
            result.status = Status::Failed;
            let (line, description) = match example.failure {
                Identity::Assertion { line, .. } => (line, "property assertion failed".into()),
                Identity::Checked { line, class, .. } => {
                    (line, format!("unexpected {class:?} failure in property"))
                }
            };
            result.failure = example.execution.map(|failure| {
                report_failure(
                    linked,
                    ExecutionFailure {
                        message: "checked operation failed in property trial".into(),
                        operation: None,
                        target: None,
                        counts: None,
                        ..*failure
                    },
                    root,
                )
            });
            result.detail = Some(match linked.origin(line) {
                Some((file, line)) => format!(
                    "{}:{line}: {description}",
                    relative_path(file, root).display()
                ),
                None => description,
            });
        }
    }
}

pub(crate) fn shrink(program: &Program, original: &Input, failure: &Identity) -> Input {
    let mut current = original.clone();
    let mut remaining = BOUNDS.shrink_attempts;
    loop {
        let mut accept = |candidate: &Input| {
            if remaining == 0 || !candidate.simpler_than(&current) {
                return false;
            }
            remaining -= 1;
            failure.reproduces(program, candidate)
        };
        let next = shorter(&current, &mut accept).or_else(|| smaller(&current, &mut accept));
        let Some(next) = next else {
            return current;
        };
        current = next;
    }
}

fn shorter(input: &Input, accept: &mut impl FnMut(&Input) -> bool) -> Option<Input> {
    let length = input.xs.len();
    let mut width = length;
    while width > 0 {
        for index in (0..=length - width).step_by(width) {
            let mut candidate = input.clone();
            candidate.xs.drain(index..index + width);
            candidate.n -= width as u32;
            let n = i64::from(candidate.n);
            let choices = [input.k.clamp(0, n), 0, n, input.k];
            for (choice, &k) in choices.iter().enumerate() {
                if choices[..choice].contains(&k) {
                    continue;
                }
                candidate.k = k;
                if accept(&candidate) {
                    return Some(candidate);
                }
            }
        }
        width /= 2;
    }
    None
}

fn smaller(input: &Input, accept: &mut impl FnMut(&Input) -> bool) -> Option<Input> {
    for k in toward_zero(input.k) {
        let mut candidate = input.clone();
        candidate.k = k;
        if accept(&candidate) {
            return Some(candidate);
        }
    }
    for (index, &value) in input.xs.iter().enumerate() {
        for smaller in toward_zero(value) {
            let mut candidate = input.clone();
            candidate.xs[index] = smaller;
            if accept(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn toward_zero(value: i64) -> impl Iterator<Item = i64> {
    [0, value.signum(), value / 2]
        .into_iter()
        .enumerate()
        .filter_map(move |(index, x)| {
            (x.unsigned_abs() < value.unsigned_abs()
                && (index != 2 || x != 0 && x != value.signum()))
            .then_some(x)
        })
}

/// The graph of a test has no signature, so the generators give the type.
#[test]
fn an_i64_property_marks_what_it_computes() {
    let source = "tesTest ←\n  assert sum(xs) + k = length(xs)\n  assert xs → sort = [k]\n";
    for sized in [false, true] {
        let generators = Generators {
            vector: "xs",
            length: "n",
            index: "k",
            sized,
            dependent_index: false,
        };
        let program =
            crate::parser::lower_test(source, &Default::default(), Some(&generators), false)
                .unwrap();
        // The vector, its length, k, the sum, its sum with k, the length, the
        // sorted vector and the list of k.
        let found: Vec<_> = (0..=program.graph.nodes.len())
            .map(|slot| program.graph.is_i64(slot))
            .collect();
        let expected = [true, false, true, true, true, false, true, true];
        assert_eq!(found, expected.map(|i64| i64 && sized));
    }
}
