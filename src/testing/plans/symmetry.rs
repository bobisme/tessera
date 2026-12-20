//! Check equality-pattern transport against both real interpreter variants.
use super::{Execution, Graph, GraphPlan, Operation, Policy, Program, compare, execute};
use crate::Value;
use serde::Serialize;
use std::collections::{BTreeMap, btree_map::Entry};

const ALPHABET: [i64; 4] = [i64::MIN, -1, 0, i64::MAX];
const MAX_LENGTH: u32 = 5;
const MAX_QUOTA: usize = 3;
const IMPLEMENTATIONS: [&str; 3] = ["reference", "forced_plan", "value_tie_control"];

#[derive(Serialize)]
pub struct Report {
    policy: Policy,
    property: &'static str,
    witnesses: Witnesses,
    tested_properties: BTreeMap<&'static str, Checks>,
    established_domain_coverage: Option<Domain>,
    unsupported: [&'static str; 4],
}

impl Report {
    pub fn passed(&self) -> bool {
        self.established_domain_coverage.is_some()
            && self.tested_properties["value_tie_control"].representative_disagreements == 0
            && self.tested_properties["value_tie_control"].transport_violations != 0
    }
}

#[derive(Default, Serialize)]
struct Witnesses {
    canonical_plan_disagreement: Option<Witness>,
    canonical_control_disagreement: Option<Witness>,
    reference_transport_violation: Option<Witness>,
    plan_transport_violation: Option<Witness>,
    control_transport_violation: Option<Witness>,
}

#[derive(Serialize)]
struct Witness {
    descending: bool,
    quota: usize,
    representative: Vec<i64>,
    relabeling: Vec<(i64, i64)>,
    input: Vec<i64>,
    representative_outcome: serde_json::Value,
    expected: serde_json::Value,
    observed: serde_json::Value,
}

#[derive(Default, Serialize)]
struct Checks {
    transport_checks: usize,
    transport_violations: usize,
    representative_comparisons: usize,
    representative_disagreements: usize,
}

#[derive(Serialize)]
struct Domain {
    program: &'static str,
    alphabet: [i64; 4],
    maximum_length: u32,
    maximum_quota: usize,
    directions: [&'static str; 2],
    input_configurations: usize,
    representative_configurations: usize,
}

fn ranking(descending: bool, quota: usize) -> Result<(Graph, usize), String> {
    let mut program = Program::default();
    let counts = program.add(0, Operation::Frequencies);
    let keys = program.add(counts, Operation::KeysByCount { descending });
    let prefix = program.add(keys, Operation::Take(quota));
    program.outputs.push(prefix);
    let graph = program.compile()?;
    let [(slot, _)] = program
        .eligible(&graph)
        .try_into()
        .map_err(|_| "expected one eligible ranking plan")?;
    Ok((graph, slot))
}

fn checked_runs(graph: &Graph, slot: usize, input: &[i64]) -> Result<[Execution; 3], String> {
    let reference = execute(graph, input, GraphPlan::Reference);
    let plan = execute(graph, input, GraphPlan::Only(slot));
    // Ascending first occurrences make the same bounded ranking resolve
    // equal-count rows by key value. All counts and strict bounds are unchanged.
    let mut by_value = input.to_vec();
    by_value.sort_unstable();
    let control = execute(graph, &by_value, GraphPlan::Only(slot));
    if !plan.forced || !control.forced {
        return Err("symmetry check did not execute the eligible ranking plan".into());
    }
    Ok([reference, plan, control])
}

struct Relabeling {
    representative: Vec<i64>,
    image: Vec<i64>,
}

impl Relabeling {
    fn from_input(input: &[i64]) -> Self {
        let mut image = Vec::new();
        let representative = input
            .iter()
            .map(|key| {
                let index = image
                    .iter()
                    .position(|value| value == key)
                    .unwrap_or_else(|| {
                        image.push(*key);
                        image.len() - 1
                    });
                ALPHABET[index]
            })
            .collect();
        Self {
            representative,
            image,
        }
    }

    fn transport(&self, run: &Execution) -> Option<Execution> {
        let outcome = match &run.outcome {
            Ok(values) => {
                let [Value::Vector(keys)] = values.as_slice() else {
                    return None;
                };
                let moved = keys
                    .iter()
                    .map(|key| {
                        ALPHABET
                            .iter()
                            .zip(&self.image)
                            .find_map(|(canonical, actual)| (key == canonical).then_some(*actual))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Ok(vec![Value::Vector(moved)])
            }
            Err(error) => Err(error.clone()),
        };
        Some(Execution {
            outcome,
            bounds: run.bounds,
            forced: run.forced,
        })
    }

    fn witness(
        &self,
        config: (bool, usize),
        input: &[i64],
        representative: &Execution,
        expected: Option<&Execution>,
        observed: &Execution,
    ) -> Witness {
        Witness {
            descending: config.0,
            quota: config.1,
            representative: self.representative.clone(),
            relabeling: ALPHABET
                .into_iter()
                .zip(self.image.iter().copied())
                .collect(),
            input: input.to_vec(),
            representative_outcome: representative.witness(),
            expected: expected.map_or_else(
                || serde_json::json!({"invalid_transport": "result contains a non-key or a key absent from the representative"}),
                Execution::witness,
            ),
            observed: observed.witness(),
        }
    }
}

fn inputs() -> impl Iterator<Item = Vec<i64>> {
    (0..=MAX_LENGTH).flat_map(|length| {
        (0..ALPHABET.len().pow(length)).map(move |mut word| {
            (0..length)
                .map(|_| {
                    let key = ALPHABET[word % ALPHABET.len()];
                    word /= ALPHABET.len();
                    key
                })
                .collect()
        })
    })
}

pub fn run() -> Result<Report, String> {
    let mut checks = [Checks::default(), Checks::default(), Checks::default()];
    let mut witnesses = Witnesses::default();
    for descending in [false, true] {
        for quota in 0..=MAX_QUOTA {
            let config = (descending, quota);
            let (graph, slot) = ranking(descending, quota)?;
            let mut canonical = BTreeMap::new();
            for input in inputs() {
                let relabel = Relabeling::from_input(&input);
                let base = match canonical.entry(relabel.representative.clone()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let result = checked_runs(&graph, slot, &relabel.representative)?;
                        for (index, witness) in [
                            (1, &mut witnesses.canonical_plan_disagreement),
                            (2, &mut witnesses.canonical_control_disagreement),
                        ] {
                            checks[index].representative_comparisons += 1;
                            if compare(&result[0], &result[index]).is_some() {
                                checks[index].representative_disagreements += 1;
                                witness.get_or_insert_with(|| {
                                    let canonical = Relabeling::from_input(&relabel.representative);
                                    canonical.witness(
                                        config,
                                        &relabel.representative,
                                        &result[0],
                                        Some(&result[0]),
                                        &result[index],
                                    )
                                });
                            }
                        }
                        entry.insert(result)
                    }
                };
                let observed = checked_runs(&graph, slot, &input)?;
                for (index, witness) in [
                    &mut witnesses.reference_transport_violation,
                    &mut witnesses.plan_transport_violation,
                    &mut witnesses.control_transport_violation,
                ]
                .into_iter()
                .enumerate()
                {
                    checks[index].transport_checks += 1;
                    let expected = relabel.transport(&base[index]);
                    if expected
                        .as_ref()
                        .is_none_or(|expected| compare(expected, &observed[index]).is_some())
                    {
                        checks[index].transport_violations += 1;
                        witness.get_or_insert_with(|| {
                            relabel.witness(
                                config,
                                &input,
                                &base[index],
                                expected.as_ref(),
                                &observed[index],
                            )
                        });
                    }
                }
            }
        }
    }
    let coverage = (checks[0].transport_violations == 0
        && checks[1].transport_violations == 0
        && checks[1].representative_disagreements == 0)
        .then_some(Domain {
            program: "frequencies → keysByCount(direction) → take quota",
            alphabet: ALPHABET,
            maximum_length: MAX_LENGTH,
            maximum_quota: MAX_QUOTA,
            directions: ["asc", "desc"],
            input_configurations: checks[1].transport_checks,
            representative_configurations: checks[1].representative_comparisons,
        });
    Ok(Report {
        policy: Policy::CheckedI64,
        property: "first-occurrence canonicalization transports ordered keys and preserves the first checked error",
        witnesses,
        tested_properties: IMPLEMENTATIONS.into_iter().zip(checks).collect(),
        established_domain_coverage: coverage,
        unsupported: [
            "alphabets, lengths and quotas outside the enumerated domain",
            "numeric consumers and other graph families",
            "effectful and contract-bearing programs",
            "other numeric policies or backends",
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct TieFixture {
        input: Vec<i64>,
        canonical: Vec<i64>,
        ordered: Vec<i64>,
        by_value: Vec<i64>,
    }

    #[test]
    fn key_order_control_passes_canonical_examples_but_fails_transport_at_i64_limits() {
        let fixture: TieFixture =
            serde_json::from_str(include_str!("../../../tests/fixtures/plans/value-tie.json"))
                .unwrap();
        let (graph, slot) = ranking(true, 1).unwrap();
        let relabel = Relabeling::from_input(&fixture.input);
        assert_eq!(relabel.representative, fixture.canonical);
        let [canonical_reference, canonical_plan, canonical_control] =
            checked_runs(&graph, slot, &fixture.canonical).unwrap();
        assert!(compare(&canonical_reference, &canonical_plan).is_none());
        assert!(compare(&canonical_reference, &canonical_control).is_none());
        let [actual_reference, actual_plan, actual_control] =
            checked_runs(&graph, slot, &fixture.input).unwrap();
        for (original, actual) in [
            (&canonical_reference, actual_reference),
            (&canonical_plan, actual_plan),
        ] {
            let expected = relabel.transport(original).unwrap();
            assert!(compare(&expected, &actual).is_none());
            assert_eq!(
                actual.outcome.unwrap(),
                vec![Value::Vector(fixture.ordered.clone())]
            );
        }
        let expected_control = relabel.transport(&canonical_control).unwrap();
        assert!(compare(&expected_control, &actual_control).is_some());
        assert_eq!(
            actual_control.outcome.unwrap(),
            vec![Value::Vector(fixture.by_value)]
        );
    }
}
