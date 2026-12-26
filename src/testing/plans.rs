//! Seeded differential execution of small, pure, checked integer graphs.
use crate::{
    FailureClass, Graph, GraphPlan, Op, Value,
    observe::{Progress, node_work_id},
    quantile::Rank,
    random::{Distribution, Draw, Key},
    verification::Claim,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod ordered;
pub mod symmetry;

const MAX_DRAWS: u32 = 1024;
const MAX_NODES: usize = 24;
const MAX_INPUT: usize = 24;
const SHRINK_CHECKS: usize = 256;
pub const MAX_CASE_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Policy {
    #[serde(rename = "checked-i64/1")]
    CheckedI64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Version {
    #[serde(rename = "typed-plan-case/1")]
    V1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Abs,
    Sign,
    Frequencies,
    KeysByCount { descending: bool },
    Take(usize),
    Median { upper: bool },
    Distance,
    Product,
    Sum,
    Length,
    Reverse,
    Positive,
    Sort,
}

impl Operation {
    fn lower(self) -> Result<Op, String> {
        Ok(match self {
            Self::Abs => Op::Abs,
            Self::Sign => Op::Sign,
            Self::Frequencies => Op::Frequencies,
            Self::KeysByCount { descending } => Op::KeysByCount { descending },
            Self::Take(k) if k <= MAX_INPUT => Op::Take(k),
            Self::Take(_) => return Err("quota exceeds the plan case bound".into()),
            Self::Median { upper } => Op::SelectRank(Rank::new(1, 2, upper)?),
            Self::Distance => Op::Indexed(Box::new(crate::indexed::Program::parse(
                "f(xs) ← ∑i,j (xs[i] - xs[j])²",
            )?)),
            Self::Product => Op::Product,
            Self::Sum => Op::Sum,
            Self::Length => Op::Length,
            Self::Reverse => Op::Reverse,
            Self::Positive => Op::Positive,
            Self::Sort => Op::Sort,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: usize,
    source: usize,
    operation: Operation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    nodes: Vec<Node>,
    outputs: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Example {
    program: Program,
    input: Vec<i64>,
}

impl Program {
    fn add(&mut self, source: usize, operation: Operation) -> usize {
        let id = self.nodes.len() + 1;
        self.nodes.push(Node {
            id,
            source,
            operation,
        });
        id
    }

    fn compile(&self) -> Result<Graph, String> {
        if self.nodes.len() > MAX_NODES || !(1..=MAX_NODES).contains(&self.outputs.len()) {
            return Err("invalid plan case graph size".into());
        }
        let mut graph = Graph::default();
        let mut slots = BTreeMap::from([(0, 0)]);
        for node in &self.nodes {
            if node.id <= *slots.last_key_value().unwrap().0 || node.id > MAX_NODES {
                return Err("plan case node IDs must be increasing and in bounds".into());
            }
            let source = *slots
                .get(&node.source)
                .ok_or("invalid plan case dependency")?;
            slots.insert(
                node.id,
                graph.push(source, node.operation.lower()?, node.id)?,
            );
        }
        for (index, id) in self.outputs.iter().enumerate() {
            let slot = *slots.get(id).ok_or("invalid plan case output")?;
            graph.outputs.push((format!("out{index}"), slot));
        }
        Ok(graph)
    }

    fn eligible(&self, graph: &Graph) -> Vec<(usize, Plan)> {
        let mut plans = graph
            .obligations()
            .into_iter()
            .map(|site| {
                let producer = &self.nodes[site.producer - 1];
                let consumer = &self.nodes[site.take - 1];
                let Operation::Take(quota) = consumer.operation else {
                    unreachable!("prefix consumer")
                };
                let (limit, candidate_descending) = match site.claim {
                    Claim::StablePrefix { candidate, .. } => {
                        (candidate.k, Some(candidate.descending))
                    }
                    Claim::VectorPrefix { limit, .. } => (limit, None),
                    _ => unreachable!("graph prefix planner emitted another claim"),
                };
                (
                    site.producer,
                    Plan {
                        producer: producer.id,
                        operation: producer.operation,
                        prefix: Some(Prefix {
                            consumer: consumer.id,
                            quota,
                            limit,
                            candidate_descending,
                        }),
                    },
                )
            })
            .collect::<Vec<_>>();
        plans.extend(self.nodes.iter().enumerate().filter_map(|(index, node)| {
            matches!(
                node.operation,
                Operation::Median { .. } | Operation::Distance
            )
            .then_some((
                index + 1,
                Plan {
                    producer: node.id,
                    operation: node.operation,
                    prefix: None,
                },
            ))
        }));
        plans
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prefix {
    consumer: usize,
    quota: usize,
    limit: usize,
    candidate_descending: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    producer: usize,
    operation: Operation,
    prefix: Option<Prefix>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstError {
    node: usize,
    class: FailureClass,
    operation: Option<String>,
}

struct Execution {
    outcome: Result<Vec<Value>, FirstError>,
    bounds: Option<(&'static str, usize, usize)>,
    forced: bool,
}

impl Execution {
    fn witness(&self) -> serde_json::Value {
        match &self.outcome {
            Ok(values) => {
                let values: Vec<_> = values.iter().map(crate::large::shown).collect();
                serde_json::json!({ "ordered_outputs": values })
            }
            Err(error) => serde_json::json!({ "first_error": error, "bounds": self.bounds }),
        }
    }
}

fn execute(graph: &Graph, input: &[i64], plan: GraphPlan) -> Execution {
    let mut forced = false;
    let mut failed_slot = None;
    let result = graph.body_recording::<true, false>(
        input.to_vec(),
        plan,
        |work, progress| match progress {
            Progress::Enter(_) if matches!(plan, GraphPlan::Only(slot) if work == node_work_id(slot, true)) => {
                forced = true;
            }
            Progress::Finished(Some(_)) => failed_slot = Some(work.div_ceil(2)),
            _ => {}
        },
        |_, _| {},
    );
    let bounds = result.as_ref().err().and_then(|error| {
        error
            .counts
            .as_ref()
            .map(|counts| (counts.unit, counts.observed, counts.permitted))
    });
    let outcome = result
        .map(|values| {
            graph
                .encode_fields(&values, Value::clone)
                .into_iter()
                .map(|(_, value)| value)
                .collect()
        })
        .map_err(|error| FirstError {
            node: graph.nodes[failed_slot.expect("checked failure was recorded") - 1].line,
            class: error.class,
            operation: error.operation,
        });
    Execution {
        outcome,
        bounds,
        forced,
    }
}

fn same_shape(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(_), Value::Int(_)) => true,
        (Value::Vector(a), Value::Vector(b)) => a.len() == b.len(),
        (Value::Counts(a), Value::Counts(b)) => a.len() == b.len(),
        (Value::Large(a), Value::Large(b)) => a.label() == b.label(),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Difference {
    Shape,
    OrderedValues,
    FirstError,
    ErrorBounds,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Disagreement {
    difference: Difference,
    reference_error: Option<FirstError>,
    plan_error: Option<FirstError>,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    reference: serde_json::Value,
    forced_plan: serde_json::Value,
}

impl Witness {
    fn new(reference: &Execution, plan: &Execution) -> Self {
        Self {
            reference: reference.witness(),
            forced_plan: plan.witness(),
        }
    }
}

fn compare(reference: &Execution, plan: &Execution) -> Option<Disagreement> {
    let difference = match (&reference.outcome, &plan.outcome) {
        (Ok(a), Ok(b)) if a.len() != b.len() || !a.iter().zip(b).all(|(a, b)| same_shape(a, b)) => {
            Difference::Shape
        }
        (Ok(a), Ok(b)) if a != b => Difference::OrderedValues,
        (Ok(_), Ok(_)) => return None,
        (Err(a), Err(b)) if a == b && reference.bounds == plan.bounds => return None,
        (Err(a), Err(b)) if a == b => Difference::ErrorBounds,
        _ => Difference::FirstError,
    };
    Some(Disagreement {
        difference,
        reference_error: reference.outcome.as_ref().err().cloned(),
        plan_error: plan.outcome.as_ref().err().cloned(),
    })
}

fn shrink(original: &Example, plan: Plan, mut preserves: impl FnMut(&Example) -> bool) -> Example {
    let mut current = original.clone();
    let mut budget = SHRINK_CHECKS;
    while budget != 0 {
        let mut next = None;
        for candidate in reductions(&current, plan) {
            if budget == 0 {
                break;
            }
            budget -= 1;
            if preserves(&candidate) {
                next = Some(candidate);
                break;
            }
        }
        let Some(smaller) = next else { break };
        current = smaller;
    }
    current
}

fn reductions(example: &Example, plan: Plan) -> Vec<Example> {
    let mut candidates = Vec::new();
    if example.program.outputs.len() > 1 {
        for index in 0..example.program.outputs.len() {
            let mut candidate = example.clone();
            candidate.program.outputs.remove(index);
            candidates.push(candidate);
        }
    }
    for (index, node) in example.program.nodes.iter().enumerate() {
        if node.id == plan.producer || plan.prefix.is_some_and(|prefix| prefix.consumer == node.id)
        {
            continue;
        }
        let mut candidate = example.clone();
        candidate.program.nodes.remove(index);
        for other in &mut candidate.program.nodes {
            if other.source == node.id {
                other.source = node.source;
            }
        }
        for id in &mut candidate.program.outputs {
            if *id == node.id {
                *id = node.source;
            }
        }
        candidates.push(candidate);
    }
    for length in (1..=example.input.len()).rev() {
        for start in (0..=example.input.len() - length).step_by(length) {
            let mut candidate = example.clone();
            candidate.input.drain(start..start + length);
            candidates.push(candidate);
        }
    }
    for (index, &value) in example.input.iter().enumerate() {
        if value != 0 {
            for simpler in [0, value / 2] {
                let mut candidate = example.clone();
                candidate.input[index] = simpler;
                candidates.push(candidate);
            }
        }
    }
    candidates
}

fn check(example: &Example, plan: Plan) -> Result<(Execution, Execution), String> {
    if example.input.len() > MAX_INPUT {
        return Err("input exceeds the plan case bound".into());
    }
    let graph = example.program.compile()?;
    let slot = example
        .program
        .eligible(&graph)
        .into_iter()
        .find_map(|(slot, candidate)| (candidate == plan).then_some(slot))
        .ok_or("retained plan is no longer eligible")?;
    let reference = execute(&graph, &example.input, GraphPlan::Reference);
    let forced = execute(&graph, &example.input, GraphPlan::Only(slot));
    Ok((reference, forced))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    version: Version,
    policy: Policy,
    seed: u64,
    draw: u32,
    plan: Plan,
    disagreement: Disagreement,
    original: Example,
    minimized: Example,
    original_witness: Witness,
    minimized_witness: Witness,
}

impl Case {
    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(self).map_err(|err| err.to_string())
    }

    pub fn replay(bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > MAX_CASE_BYTES {
            return Err("plan case exceeds the byte bound".into());
        }
        #[derive(Deserialize)]
        struct Header {
            version: String,
        }
        let header: Header = serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
        if header.version == "ordered-plan-case/1" {
            return ordered::Case::replay(bytes);
        }
        let case: Self = serde_json::from_slice(bytes).map_err(|err| err.to_string())?;
        if case.draw >= MAX_DRAWS || case.original != generate(case.seed, case.draw)? {
            return Err("original plan case does not match its seed and draw".into());
        }
        for (example, witness) in [
            (&case.original, &case.original_witness),
            (&case.minimized, &case.minimized_witness),
        ] {
            let (reference, plan) = check(example, case.plan)?;
            if !plan.forced
                || compare(&reference, &plan).as_ref() != Some(&case.disagreement)
                || Witness::new(&reference, &plan) != *witness
            {
                return Err("plan run no longer reproduces the retained disagreement".into());
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Report {
    policy: Policy,
    seed: u64,
    draws: u32,
    eligible: usize,
    executed: usize,
    blocked_by_first_error: usize,
    no_eligible_plan: usize,
    matching_returns: usize,
    matching_first_errors: usize,
    disagreements: usize,
    not_run_after_disagreement: usize,
    unsupported: [&'static str; 4],
}

pub fn run(seed: u64, draws: u32) -> Result<(Report, Option<Case>), String> {
    if !(1..=MAX_DRAWS).contains(&draws) {
        return Err(format!("plan draws must be in 1..={MAX_DRAWS}"));
    }
    let mut report = Report {
        policy: Policy::CheckedI64,
        seed,
        draws: 0,
        eligible: 0,
        executed: 0,
        blocked_by_first_error: 0,
        no_eligible_plan: 0,
        matching_returns: 0,
        matching_first_errors: 0,
        disagreements: 0,
        not_run_after_disagreement: 0,
        unsupported: [
            "forcing rewrites in effectful or contract-bearing programs",
            "non-integer and tensor graphs",
            "generated CPU and device backends",
            "interactions between multiple selected rewrites",
        ],
    };
    for draw in 0..draws {
        let example = generate(seed, draw)?;
        let graph = example.program.compile()?;
        let plans = example.program.eligible(&graph);
        let reference = execute(&graph, &example.input, GraphPlan::Reference);
        report.draws += 1;
        report.eligible += plans.len();
        report.no_eligible_plan += usize::from(plans.is_empty());
        let total = plans.len();
        for (index, (slot, plan)) in plans.into_iter().enumerate() {
            let forced = execute(&graph, &example.input, GraphPlan::Only(slot));
            let disagreement = compare(&reference, &forced);
            if !forced.forced {
                if disagreement.is_some() || forced.outcome.is_ok() {
                    return Err("forced dispatch did not reach the eligible plan".into());
                }
                report.blocked_by_first_error += 1;
                continue;
            }
            report.executed += 1;
            if let Some(disagreement) = disagreement {
                report.disagreements += 1;
                report.not_run_after_disagreement = total - index - 1;
                let minimized = shrink(&example, plan, |candidate| {
                    check(candidate, plan).is_ok_and(|(reference, forced)| {
                        forced.forced
                            && compare(&reference, &forced).as_ref() == Some(&disagreement)
                    })
                });
                let (minimized_reference, minimized_plan) = check(&minimized, plan)?;
                let case = Case {
                    version: Version::V1,
                    policy: report.policy,
                    seed,
                    draw,
                    plan,
                    disagreement,
                    original: example,
                    minimized,
                    original_witness: Witness::new(&reference, &forced),
                    minimized_witness: Witness::new(&minimized_reference, &minimized_plan),
                };
                return Ok((report, Some(case)));
            }
            if forced.outcome.is_ok() {
                report.matching_returns += 1;
            } else {
                report.matching_first_errors += 1;
            }
        }
    }
    Ok((report, None))
}

fn generate(seed: u64, draw: u32) -> Result<Example, String> {
    struct Samples(Draw, u64);
    impl Samples {
        fn next(&mut self, count: usize) -> usize {
            let value = self.0.at(self.1).expect("bounded local generator");
            self.1 += 1;
            (value as u64 % count as u64) as usize
        }
    }
    use Operation::*;
    let key = Key::new(seed)
        .derive(crate::random::Label::Text("typed-plan-case/1".into()))
        .derive(crate::random::Label::Int(i64::from(draw)));
    let mut pick = Samples(
        key.prepare(Distribution::UniformI64 {
            lower: 0,
            upper: 1 << 32,
        })
        .map_err(|err| err.to_string())?,
        0,
    );
    let mut program = Program::default();
    for _ in 0..(1 + pick.next(3)) {
        let mut source = 0;
        for _ in 0..pick.next(3) {
            source = program.add(source, [Abs, Sign, Reverse, Positive][pick.next(4)]);
        }
        let terminal = match pick.next(7) {
            0 => program.add(
                source,
                Median {
                    upper: pick.next(2) == 0,
                },
            ),
            1 => program.add(source, Distance),
            variant => {
                let producer = if variant <= 3 {
                    let counts = program.add(source, Frequencies);
                    program.add(
                        counts,
                        KeysByCount {
                            descending: variant == 2,
                        },
                    )
                } else {
                    program.add(source, [Sort, Reverse, Positive][variant - 4])
                };
                let quota = if pick.next(8) == 0 { 17 } else { pick.next(6) };
                let prefix = program.add(producer, Take(quota));
                if pick.next(8) == 0 {
                    // A materialized producer is no longer eligible for truncation.
                    program.outputs.push(producer);
                }
                match pick.next(4) {
                    0 => prefix,
                    1 => program.add(prefix, Sum),
                    2 => program.add(prefix, Product),
                    _ => program.add(prefix, Length),
                }
            }
        };
        program.outputs.push(terminal);
    }
    let input = match pick.next(5) {
        0 => vec![],
        1 => vec![i64::MIN, i64::MAX],
        2 => vec![i64::MAX, 1, 1, 2, 0],
        _ => (0..pick.next(MAX_INPUT + 1))
            .map(|_| pick.next(11) as i64 - 5)
            .collect(),
    };
    Ok(Example { program, input })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Example {
        serde_json::from_str(include_str!(
            "../../tests/fixtures/plans/ordered-checked.json"
        ))
        .unwrap()
    }

    #[test]
    fn dispatch_records_attempts_outputs_shape_and_first_error() {
        let mut example = fixture();
        let graph = example.program.compile().unwrap();
        let [(prefix_slot, _), (distance_slot, _)] =
            example.program.eligible(&graph).try_into().unwrap();
        let reference = execute(&graph, &example.input, GraphPlan::Reference);
        let forced = execute(&graph, &example.input, GraphPlan::Only(prefix_slot));
        let blocked = execute(&graph, &example.input, GraphPlan::Only(distance_slot));
        assert!(forced.forced);
        assert!(!blocked.forced);
        assert!(compare(&reference, &forced).is_none());
        assert_eq!(
            reference.outcome.unwrap_err(),
            FirstError {
                node: 3,
                class: FailureClass::Bounds,
                operation: Some("take".into())
            }
        );
        assert_eq!(reference.bounds, Some(("elements", 4, 5)));

        example.input = vec![1];
        let reference = execute(&graph, &example.input, GraphPlan::Reference);
        let forced = execute(&graph, &example.input, GraphPlan::Only(prefix_slot));
        assert_eq!(reference.outcome.as_ref().unwrap_err().node, 2);
        assert_eq!(reference.bounds, Some(("elements", 1, 2)));
        assert!(compare(&reference, &forced).is_none());

        example.input = vec![5, 1, 2, 2, 2];
        let reference = execute(&graph, &example.input, GraphPlan::Reference);
        let forced = execute(&graph, &example.input, GraphPlan::Only(prefix_slot));
        assert_eq!(
            reference.outcome.as_ref().unwrap(),
            &[
                Value::Vector(vec![2, 2]),
                Value::Vector(vec![5, 1, 2, 2, 2]),
                Value::Int(92)
            ]
        );
        assert!(compare(&reference, &forced).is_none());
        for (output, difference) in [
            (Value::Vector(vec![1, 2]), Difference::OrderedValues),
            (Value::Vector(vec![2]), Difference::Shape),
        ] {
            let mut changed = execute(&graph, &example.input, GraphPlan::Only(prefix_slot));
            changed.outcome.as_mut().unwrap()[0] = output;
            assert_eq!(
                compare(&reference, &changed).unwrap().difference,
                difference
            );
        }
    }

    #[test]
    fn reduction_keeps_the_executed_plan_and_the_same_first_failure() {
        let original = fixture();
        let plan = original
            .program
            .eligible(&original.program.compile().unwrap())[0]
            .1;
        let check_mutant = |example: &Example| -> Option<Disagreement> {
            let (reference, actual) = check(example, plan).ok()?;
            if !actual.forced {
                return None;
            }
            // Inject a fault that would let a checked step return.
            let fault_at_step = actual
                .outcome
                .as_ref()
                .err()
                .is_some_and(|err| err.node == 3);
            let mut mutant = example.program.clone();
            if fault_at_step {
                mutant.nodes.retain(|node| node.id != 3);
                mutant.outputs.retain(|id| *id != 3);
            }
            let graph = mutant.compile().ok()?;
            let slot = mutant
                .eligible(&graph)
                .into_iter()
                .find(|(_, p)| *p == plan)?
                .0;
            let actual = execute(&graph, &example.input, GraphPlan::Only(slot));
            compare(&reference, &actual)
        };
        // Replace the later distance with harmless dead work so a skipped
        // failure produces a return; the dead work should then shrink away.
        let mut original = original;
        original.program.outputs.pop();
        original.program.nodes.pop();
        original.program.add(0, Operation::Length);
        let failure = check_mutant(&original).unwrap();
        let reduced = shrink(&original, plan, |candidate| {
            check_mutant(candidate).as_ref() == Some(&failure)
        });
        assert!(reduced.program.nodes.len() < original.program.nodes.len());
        assert!(reduced.input.len() < original.input.len());
        assert_eq!(check_mutant(&reduced), Some(failure));
    }
}
