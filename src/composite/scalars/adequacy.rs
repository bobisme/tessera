//! Exercise entry predicates against alternate returns using the checked scalar
//! interpreter. Candidates do not run the implementation or dispatch effects.
use super::*;
use crate::modules::{Linked, Project};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;

const MAX_STEPS: usize = 256;
const MAX_ARGUMENTS: usize = 4;
const MAX_FIELDS: usize = 4;
const MAX_INPUTS: usize = 128;
const MAX_RETURNS: usize = 128;
pub(super) const INTS: [i64; 7] = [0, 1, -1, 2, -2, i64::MIN, i64::MAX];
const STRINGS: [&str; 5] = ["", "account-a", "account-b", "DivisionByZero", "Overflow"];

#[derive(Serialize)]
pub struct AdequacyReport {
    pub version: u32,
    module: PathBuf,
    definition: String,
    clauses: Vec<Value>,
    pub status: &'static str,
    pub bounds: Value,
    allowed_authority: BTreeSet<&'static str>,
    pub required_authority: BTreeSet<&'static str>,
    pub skipped: Option<&'static str>,
    pub inputs_exhaustive: bool,
    pub returns_exhaustive: bool,
    counts: Counts,
    findings: Vec<Finding>,
}

#[derive(Default, Serialize)]
struct Counts {
    inputs: usize,
    admitted: usize,
    rejected: usize,
    admission_errors: usize,
    implementation_ok: usize,
    implementation_err: usize,
    implementation_failures: usize,
    return_trials: usize,
    return_predicate_errors: usize,
}

#[derive(Serialize)]
struct Finding {
    kind: &'static str,
    evidence: &'static str,
    advice: &'static str,
    witness: Value,
}

impl AdequacyReport {
    /// Finding indices match the serialized `findings` array.
    pub fn finding_kinds(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        self.findings.iter().map(|f| (f.kind, f.evidence))
    }

    fn add(
        &mut self,
        kind: &'static str,
        evidence: &'static str,
        advice: &'static str,
        witness: Value,
    ) {
        self.findings.push(Finding {
            kind,
            evidence,
            advice,
            witness,
        });
    }

    fn example(&mut self, kind: &'static str, advice: &'static str, witness: Value) {
        if !self.findings.iter().any(|finding| finding.kind == kind) {
            self.add(kind, "witness", advice, witness);
        }
    }
}

impl Project {
    /// Analyze one linked scalar Result entry. `allow` is an independent
    /// review policy, not an execution grant. No providers are bound.
    pub fn spec_adequacy(
        &self,
        only: Option<&str>,
        account: Option<(&str, &str)>,
        allow: &[String],
    ) -> Result<AdequacyReport, String> {
        let allowed_authority = allow
            .iter()
            .map(|name| {
                Capability::named(name)
                    .map(Capability::name)
                    .ok_or_else(|| format!("unknown authority capability '{name}'"))
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        let entry = &self.workspace.entry;
        let definition = self.files[entry].module.select_spec(only, false)?;
        let linked = self.link_definition(entry, definition)?;
        let mut report = AdequacyReport {
            version: 1,
            module: entry.clone(),
            definition: definition.name.text.clone(),
            clauses: definition
                .clauses
                .iter()
                .map(|clause| json!({"line": clause.line + 1, "text": clause.text}))
                .collect(),
            status: "inconclusive",
            bounds: json!({
                "max_steps": MAX_STEPS, "max_arguments": MAX_ARGUMENTS, "max_record_fields": MAX_FIELDS,
                "max_inputs": MAX_INPUTS, "max_generated_returns_per_input": MAX_RETURNS,
                "integer_samples": INTS, "string_samples": STRINGS,
            }),
            allowed_authority,
            required_authority: BTreeSet::new(),
            skipped: None,
            inputs_exhaustive: false,
            returns_exhaustive: false,
            counts: Counts::default(),
            findings: vec![],
        };
        let ordered = match linked.scalar_plan() {
            Ok(ordered) => ordered,
            Err(_) if !definition.has_scalar_contract() => {
                report.skipped = Some("search requires a scalar Result entry");
                return Ok(report);
            }
            Err(error) => return Err(error),
        };
        let plan = ordered.scalar_plan();
        for step in &plan.steps {
            for capability in Plan::required_capabilities(step) {
                let name = capability.name();
                if report.required_authority.insert(name)
                    && !report.allowed_authority.contains(name)
                {
                    let site = linked.execution_failure(at_step(
                        step,
                        FailureClass::HostAbort,
                        step.op.name(),
                        "authority required",
                    ));
                    report.add(
                        "authority_gap", "static_requirement",
                        "Remove the operation or explicitly approve this capability in the independent review policy.",
                        json!({"capability": name, "operation": site.operation,
                               "declaration": site.declaration, "call": site.call}),
                    );
                }
            }
        }
        let requires = definition
            .clauses
            .iter()
            .filter(|clause| clause.text.split_whitespace().next() == Some("requires"))
            .count();
        let ensures = definition.clauses.len() - requires;
        let search = Search::new(plan, requires, ensures);
        match search {
            Ok(search) => {
                let account = account
                    .map(|(parameter, field)| {
                        let index = definition
                            .parameters
                            .iter()
                            .flatten()
                            .position(|name| name.text == parameter)
                            .ok_or_else(|| format!("unknown account parameter '{parameter}'"))?;
                        search.account(index, field)
                    })
                    .transpose()?;
                search.run(&linked, &mut report, account);
            }
            Err(reason) => report.skipped = Some(reason),
        }
        if report
            .findings
            .iter()
            .any(|finding| finding.evidence != "bounded_absence")
        {
            report.status = "findings";
        } else if report.skipped.is_none() && report.findings.is_empty() {
            report.status = "no_findings_in_bounds";
        }
        Ok(report)
    }
}

fn at_step(step: &Step, class: FailureClass, operation: &str, message: &str) -> ExecutionFailure {
    let mut failure = ExecutionFailure::new(class, operation, message);
    failure.declaration = step.origin.clone().map(Box::new);
    failure.call = step.call.clone().map(Box::new);
    failure
}

pub(super) struct Samples {
    pub(super) values: Vec<Scalar>,
    pub(super) exhaustive: bool,
}

fn atoms(kind: &Kind) -> Option<Samples> {
    let (values, exhaustive) = match kind {
        Kind::Unit => (vec![Scalar::Unit], true),
        Kind::Bool => (vec![Scalar::Bool(false), Scalar::Bool(true)], true),
        Kind::String => (STRINGS.map(|s| Scalar::String(s.into())).to_vec(), false),
        Kind::Int(_) | Kind::I64 | Kind::U8 => {
            let (lo, hi) = kind.interval().unwrap_or((i64::MIN, i64::MAX));
            let exhaustive = i128::from(hi) - i128::from(lo) < INTS.len() as i128;
            let mut values = vec![];
            for n in INTS
                .into_iter()
                .filter(|n| (lo..=hi).contains(n))
                .chain(exhaustive.then_some(lo..=hi).into_iter().flatten())
                .chain([lo, hi])
            {
                let n = Scalar::int(n);
                if !values.contains(&n) {
                    values.push(n);
                }
            }
            (values, exhaustive)
        }
        _ => return None,
    };
    Some(Samples { values, exhaustive })
}

// Visit the baseline and all single-coordinate changes before the Cartesian
// prefix so even a truncated product explores every parameter or field.
pub(super) fn product(domains: &[Samples], limit: usize) -> (Vec<Vec<Scalar>>, bool) {
    let baseline: Vec<_> = domains
        .iter()
        .map(|domain| domain.values[0].clone())
        .collect();
    let mut cases = vec![baseline.clone()];
    for (i, domain) in domains.iter().enumerate() {
        for value in &domain.values[1..] {
            if cases.len() == limit {
                return (cases, false);
            }
            let mut case = baseline.clone();
            case[i] = value.clone();
            cases.push(case);
        }
    }
    let size = domains.iter().fold(1usize, |size, domain| {
        size.saturating_mul(domain.values.len())
    });
    for mut cursor in 0..size {
        let case = domains
            .iter()
            .map(|domain| {
                let value = domain.values[cursor % domain.values.len()].clone();
                cursor /= domain.values.len();
                value
            })
            .collect::<Vec<_>>();
        if !cases.contains(&case) {
            if cases.len() == limit {
                return (cases, false);
            }
            cases.push(case);
        }
    }
    (cases, domains.iter().all(|domain| domain.exhaustive))
}

fn payloads(kind: &Kind, limit: usize) -> Option<Samples> {
    let Kind::Record(fields) = kind else {
        return atoms(kind);
    };
    if fields.len() > MAX_FIELDS {
        return None;
    }
    let domains = fields
        .iter()
        .map(|(_, kind)| atoms(kind))
        .collect::<Option<Vec<_>>>()?;
    let (cases, exhaustive) = product(&domains, limit);
    let values = cases
        .into_iter()
        .map(|case| {
            Scalar::Record(
                fields
                    .iter()
                    .map(|(name, _)| name.as_str().into())
                    .zip(case)
                    .collect(),
            )
        })
        .collect();
    Some(Samples { values, exhaustive })
}

fn as_json(value: &Scalar) -> Value {
    match value {
        Scalar::Unit => Value::Null,
        Scalar::Bool(value) => json!(value),
        Scalar::Int(value) => match value.word_or_error() {
            Ok(value) => json!(value),
            Err(_) => json!(value.to_string()),
        },
        Scalar::String(value) => json!(value.as_ref()),
        Scalar::Record(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.to_string(), as_json(value)))
                .collect(),
        ),
        Scalar::Result(Ok(value)) => json!({"ok": as_json(value)}),
        Scalar::Result(Err(value)) => json!({"err": as_json(value)}),
        _ => unreachable!("adequacy supports only public sampled data"),
    }
}

fn as_input(input: &[Scalar]) -> Vec<Value> {
    input.iter().map(as_json).collect()
}

pub(super) fn evaluate(
    plan: &Plan,
    run: &mut Evaluation<'_, '_, '_>,
    range: Range<usize>,
) -> Result<Option<Scalar>, ExecutionFailure> {
    match plan.evaluate_steps::<false>(range, run, &mut |_| {}) {
        Ok(()) => Ok(None),
        Err(Exit::Return(value)) => Ok(Some(value)),
        Err(Exit::Failure(failure)) => Err(failure),
        Err(_) => unreachable!("pure straight-line search cannot suspend"),
    }
}

const PROBE: &str = "entry guarantees did not lower to a probe region";

/// Where an entry's requirements, body and guarantees sit in its plan.
pub(super) struct Regions {
    pub(super) before_body: usize,
    pub(super) after_body: usize,
    /// The slot that the guarantees read, if there are any.
    pub(super) result_slot: Option<usize>,
}

impl Regions {
    pub(super) fn new(plan: &Plan, requires: usize, ensures: usize) -> Result<Self, &'static str> {
        let statements = plan.block_steps(0..plan.steps.len()).collect::<Vec<_>>();
        let arguments = statements
            .iter()
            .take_while(|&&i| {
                // A tuple parameter, `f((a, b))`, reads its parts first.
                matches!(
                    plan.steps[i].op,
                    ScalarOp::Argument(_) | ScalarOp::MatchProject(patterns::Projection::Field(_))
                )
            })
            .count();
        // Entry requirements are a prefix and entry guarantees a suffix. Do
        // not substitute into the body or into a helper's contract.
        let admission_end = arguments + requires;
        let guarantee_start = statements
            .len()
            .checked_sub(ensures)
            .filter(|&i| i >= admission_end)
            .ok_or("entry clauses did not lower to separate probe regions")?;
        for &i in &statements[arguments..admission_end] {
            if plan.steps[i].helper_depth != 0
                || !matches!(plan.steps[i].op, ScalarOp::Contract { result: None, .. })
            {
                return Err("entry requirements did not lower to a probe region");
            }
        }
        let mut after_body = plan.steps.len();
        let mut result_slot = None;
        for &i in statements[guarantee_start..].iter().rev() {
            let ScalarOp::Contract {
                result: Some(slot),
                predicate,
            } = &plan.steps[i].op
            else {
                return Err(PROBE);
            };
            if *result_slot.get_or_insert(*slot) != *slot || plan.steps[i].helper_depth != 0 {
                return Err(PROBE);
            }
            after_body = predicate.steps.start;
        }
        Ok(Self {
            before_body: statements[..admission_end].last().map_or(0, |i| i + 1),
            after_body,
            result_slot,
        })
    }
}

impl Plan {
    /// Start an evaluation with no provider, so no effect can run.
    pub(super) fn probe<'input>(
        &self,
        input: &'input [Scalar],
    ) -> Evaluation<'input, 'static, 'static> {
        let mut values = vec![Scalar::Unit; self.slots.len()];
        values[0] = input.first().cloned().unwrap_or(Scalar::Unit);
        Evaluation {
            inputs: input.into(),
            values,
            warnings: vec![],
            output: None,
            provider: None,
            reference: true,
            optimize: false,
            tasks: tasks::Tasks::default(),
            task_checkpoint: None,
            worker: false,
            meter: Default::default(),
            fold_indexes: Default::default(),
            depth: 0,
        }
    }
}

struct Search<'a> {
    plan: &'a Plan,
    inputs: Vec<Vec<Scalar>>,
    exhaustive_inputs: bool,
    returns: Vec<Scalar>,
    exhaustive_returns: bool,
    result_slot: usize,
    before_body: usize,
    after_body: usize,
    ok_kind: &'a Kind,
}

impl<'a> Search<'a> {
    fn new(plan: &'a Plan, requires: usize, ensures: usize) -> Result<Self, &'static str> {
        if plan.has_secret_data() {
            return Err("classified data cannot be probed");
        }
        if plan.inputs.len() > MAX_ARGUMENTS || plan.steps.len() > MAX_STEPS {
            return Err("entry exceeds the argument or scalar step limit");
        }
        // A scalar-step limit also bounds execution: there are no repeats,
        // external effects, arrays, streams, or string-building operations.
        if plan.steps.iter().any(|step| {
            !matches!(
                step.op,
                ScalarOp::Argument(_)
                    | ScalarOp::Constant(..)
                    | ScalarOp::Product(..)
                    | ScalarOp::Ascribe(..)
                    | ScalarOp::Field(_)
                    | ScalarOp::MatchProject(_)
                    | ScalarOp::Match(_)
                    | ScalarOp::Unary(_)
                    | ScalarOp::Binary(..)
                    | ScalarOp::Text(TextOp::IsOk, _)
                    | ScalarOp::Boundary(_)
                    | ScalarOp::Contract { .. }
                    | ScalarOp::Sum(_)
                    | ScalarOp::MapErrInput
                    | ScalarOp::MapErr { .. }
                    | ScalarOp::Select { .. }
                    | ScalarOp::Logical { .. }
                    | ScalarOp::Chain(_)
            )
        }) {
            return Err("entry contains an operation outside the pure scalar search fragment");
        }
        let Layout::Leaf(result_slot) = plan.result_layout else {
            return Err("search requires a scalar Result entry");
        };
        let [Kind::Result(ok, err)] = plan.output_kinds.as_slice() else {
            return Err("search requires a scalar Result entry");
        };
        let domains = plan
            .inputs
            .iter()
            .map(atoms)
            .collect::<Option<Vec<_>>>()
            .ok_or("arguments must be Int, Bool, String or Unit")?;
        let (inputs, exhaustive_inputs) = product(&domains, MAX_INPUTS);
        let ok_samples = payloads(ok, MAX_RETURNS / 2).ok_or("unsupported Ok payload type")?;
        let err_samples = payloads(err, MAX_RETURNS / 2).ok_or("unsupported Err payload type")?;
        let returns = ok_samples
            .values
            .into_iter()
            .map(Scalar::ok)
            .chain(
                err_samples
                    .values
                    .into_iter()
                    .map(|value| Scalar::Result(Err(value.into()))),
            )
            .collect();

        let regions = Regions::new(plan, requires, ensures)?;
        if regions.result_slot.is_some_and(|slot| slot != result_slot) {
            return Err(PROBE);
        }
        Ok(Self {
            plan,
            inputs,
            exhaustive_inputs,
            returns,
            exhaustive_returns: ok_samples.exhaustive && err_samples.exhaustive,
            result_slot,
            before_body: regions.before_body,
            after_body: regions.after_body,
            ok_kind: ok,
        })
    }

    fn account(&self, index: usize, field: &str) -> Result<Account<'_>, String> {
        let (field, kind) = match self.ok_kind {
            Kind::Record(fields) => {
                let (name, kind) = fields
                    .iter()
                    .find(|(name, _)| name == field)
                    .ok_or_else(|| format!("unknown Ok account field '{field}'"))?;
                (Some(name.as_str()), kind)
            }
            kind if field == "result" => (None, kind),
            _ => {
                return Err("use 'result' as the account field for a non-record Ok payload".into());
            }
        };
        if !matches!(
            (&self.plan.inputs[index], kind),
            (Kind::Int(_), Kind::Int(_))
                | (Kind::I64, Kind::I64)
                | (Kind::U8, Kind::U8)
                | (Kind::String, Kind::String)
        ) {
            return Err("account parameter and field must both be Int or both be String".into());
        }
        Ok(Account { index, field })
    }

    fn admission<'input>(&self, input: &'input [Scalar]) -> Evaluation<'input, 'static, 'static> {
        self.plan.probe(input)
    }

    fn run(&self, linked: &Linked, report: &mut AdequacyReport, account: Option<Account<'_>>) {
        report.inputs_exhaustive = self.exhaustive_inputs;
        report.returns_exhaustive = self.exhaustive_returns;
        report.counts.inputs = self.inputs.len();
        let mut admitted = vec![];
        let mut rejected = vec![];
        for input in &self.inputs {
            let mut run = self.admission(input);
            match evaluate(self.plan, &mut run, 0..self.before_body) {
                Ok(_) => admitted.push(input.as_slice()),
                Err(failure) if failure.class == FailureClass::Precondition => {
                    report.counts.rejected += 1;
                    if rejected.len() < 4 {
                        rejected.push(json!({
                            "input": as_input(input), "failure": linked.execution_failure(failure),
                        }));
                    }
                }
                Err(failure) => {
                    report.counts.admission_errors += 1;
                    report.example(
                        "requirement_evaluation_failed",
                        "Make the predicate total on its typed arguments; guard operations that can fail.",
                        json!({"input": as_input(input), "failure": linked.execution_failure(failure)}),
                    );
                }
            }
        }
        report.counts.admitted = admitted.len();
        if admitted.is_empty() {
            let contradictory = self.exhaustive_inputs && report.counts.admission_errors == 0;
            report.add(
                if contradictory {
                    "conflicting_requirements"
                } else {
                    "no_admitted_input"
                },
                if contradictory {
                    "exhaustive_finite"
                } else {
                    "bounded_absence"
                },
                "Review the first failing requirement in each example and add a known valid input.",
                json!({"tested_inputs": self.inputs.len(), "rejected_examples": rejected}),
            );
            return;
        }

        let mut constants = None::<Vec<Scalar>>;
        let mut fields = BTreeSet::new();
        let mut first_ok = None;
        let mut first_err = None;
        for &input in &admitted {
            let original = self.implementation(input);
            let actual = match original {
                Ok(value) => {
                    match &value {
                        Scalar::Result(Ok(_)) => {
                            report.counts.implementation_ok += 1;
                            first_ok.get_or_insert_with(|| example(input, &value));
                        }
                        Scalar::Result(Err(_)) => {
                            report.counts.implementation_err += 1;
                            first_err.get_or_insert_with(|| example(input, &value));
                        }
                        _ => unreachable!("checked Result entry"),
                    }
                    Some(value)
                }
                Err(failure) => {
                    report.counts.implementation_failures += 1;
                    report.example(
                        "failure_bypasses_guarantees",
                        "Guard the checked operation or return a modeled Err and specify when it is required.",
                        json!({"input": as_input(input), "failure": linked.execution_failure(failure)}),
                    );
                    None
                }
            };
            let legal = self.legal_returns(linked, report, input, actual.as_ref());
            if legal.len() >= 2 {
                report.example(
                    "competing_answers",
                    "Add a guarantee that selects the intended return for this input.",
                    json!({"input": as_input(input), "first": as_json(legal[0]), "second": as_json(legal[1])}),
                );
            }
            let successes: Vec<_> = legal
                .iter()
                .copied()
                .filter(|value| matches!(value, Scalar::Result(Ok(_))))
                .collect();
            if let Some(actual @ Scalar::Result(Err(_))) = &actual
                && legal.contains(&actual)
                && let Some(ok) = successes.first()
            {
                report.example(
                    "missing_failure_requirement",
                    "Require Err for the failure-triggering inputs and constrain its payload as needed.",
                    json!({"input": as_input(input), "observed_error": as_json(actual), "accepted_ok": as_json(ok)}),
                );
            }
            if let Some(account) = &account {
                account.review(report, &admitted, input, &successes);
            }
            constants
                .get_or_insert_with(|| successes.iter().map(|value| (*value).clone()).collect())
                .retain(|value| successes.contains(&value));
            for (i, &first) in successes.iter().enumerate() {
                for second in &successes[i + 1..] {
                    if let Some(name) = differing_field(first, second)
                        && fields.insert(name.to_string())
                    {
                        report.add(
                            "field_alternative",
                            "witness",
                            "Constrain the field to the intended value or relation.",
                            json!({"input": as_input(input), "field": name,
                                   "first": as_json(first), "second": as_json(second)}),
                        );
                    }
                }
            }
        }
        if let [first, second, ..] = admitted.as_slice()
            && let Some(value) = constants.as_ref().and_then(|values| values.first())
        {
            report.add(
                "constant_answer",
                "bounded_witness",
                "Relate the output to the input wherever the answer is intended to change.",
                json!({"first_input": as_input(first), "second_input": as_input(second),
                       "accepted_return": as_json(value), "accepted_inputs": admitted.len()}),
            );
        }
        if self.after_body < self.plan.steps.len() {
            for (missing, count, observed) in [
                ("ok", report.counts.implementation_ok, first_err),
                ("err", report.counts.implementation_err, first_ok),
            ] {
                if count == 0 {
                    report.add(
                        "unexercised_result_variant", "bounded_absence",
                        "Supply an admitted example for this variant if intended; otherwise specify why it is forbidden.",
                        json!({"variant": missing, "other_variant_example": observed}),
                    );
                }
            }
        }
    }

    fn implementation(&self, input: &[Scalar]) -> Result<Scalar, ExecutionFailure> {
        let mut run = self.admission(input);
        evaluate(self.plan, &mut run, 0..self.before_body)?;
        if let Some(value) = evaluate(self.plan, &mut run, self.before_body..self.after_body)? {
            run.values[self.result_slot] = value;
        }
        self.plan
            .check_outputs(&run.values, &self.plan.output_kinds)?;
        Ok(run.values[self.result_slot].clone())
    }

    fn legal_returns<'s>(
        &'s self,
        linked: &Linked,
        report: &mut AdequacyReport,
        input: &[Scalar],
        actual: Option<&'s Scalar>,
    ) -> Vec<&'s Scalar> {
        let mut legal = vec![];
        let mut rejected = vec![];
        let mut undecided = 0;
        let candidates = actual
            .into_iter()
            .chain(self.returns.iter().filter(|value| Some(*value) != actual));
        let mut trials = 0;
        for value in candidates {
            trials += 1;
            let mut run = self.admission(input);
            evaluate(self.plan, &mut run, 0..self.before_body).expect("admitted pure input");
            run.values[self.result_slot] = value.clone();
            match evaluate(self.plan, &mut run, self.after_body..self.plan.steps.len()) {
                Ok(_) => legal.push(value),
                Err(failure) => {
                    let rejected_by_contract = failure.class == FailureClass::Postcondition;
                    let failure = linked.execution_failure(failure);
                    if !rejected_by_contract {
                        undecided += 1;
                        report.example(
                            "guarantee_evaluation_failed",
                            "Guard the operation in the guarantee so it can decide this candidate.",
                            json!({"input": as_input(input), "return": as_json(value), "failure": failure}),
                        );
                    } else if Some(value) == actual {
                        report.example(
                            "implementation_violates_guarantee",
                            "Repair the implementation or review the failing guarantee against the intended return.",
                            json!({"input": as_input(input), "return": as_json(value), "failure": failure}),
                        );
                    }
                    if rejected_by_contract && rejected.len() < 4 {
                        rejected.push(json!({"return": as_json(value), "failure": failure}));
                    }
                }
            }
        }
        report.counts.return_trials += trials;
        report.counts.return_predicate_errors += undecided;
        if legal.is_empty() {
            let contradictory = self.exhaustive_returns && undecided == 0;
            let kind = if contradictory {
                "conflicting_guarantees"
            } else {
                "no_legal_candidate"
            };
            if !report.findings.iter().any(|finding| finding.kind == kind) {
                report.add(
                    kind, if contradictory { "exhaustive_finite" } else { "bounded_absence" },
                    "Compare the rejecting guarantees and add an intended valid return for this input.",
                    json!({"input": as_input(input), "trials": trials, "undecided": undecided,
                           "rejected_examples": rejected}),
                );
            }
        }
        legal
    }
}

fn example(input: &[Scalar], value: &Scalar) -> Value {
    json!({"input": as_input(input), "return": as_json(value)})
}

fn differing_field<'a>(first: &'a Scalar, second: &Scalar) -> Option<&'a str> {
    let (Scalar::Result(Ok(first)), Scalar::Result(Ok(second))) = (first, second) else {
        return None;
    };
    let (Scalar::Record(first), Scalar::Record(second)) = (first.as_ref(), second.as_ref()) else {
        return None;
    };
    let mut changes = first.iter().filter(|(name, value)| {
        second
            .iter()
            .find(|(other, _)| other == name)
            .is_some_and(|(_, other)| other != value)
    });
    let name = &changes.next()?.0;
    changes.next().is_none().then_some(&**name)
}

struct Account<'a> {
    index: usize,
    field: Option<&'a str>,
}

impl Account<'_> {
    fn review(
        &self,
        report: &mut AdequacyReport,
        admitted: &[&[Scalar]],
        input: &[Scalar],
        legal: &[&Scalar],
    ) {
        for value in legal {
            let Scalar::Result(Ok(payload)) = value else {
                unreachable!("successful candidate")
            };
            let owner = match self.field {
                Some(name) => {
                    let Scalar::Record(fields) = payload.as_ref() else {
                        unreachable!("checked record")
                    };
                    &fields
                        .iter()
                        .find(|(field, _)| **field == *name)
                        .expect("checked account field")
                        .1
                }
                None => payload.as_ref(),
            };
            if owner == &input[self.index] {
                continue;
            }
            if let Some(other) = admitted.iter().find(|other| {
                other[self.index] == *owner
                    && other
                        .iter()
                        .zip(input)
                        .enumerate()
                        .all(|(i, (a, b))| i == self.index || a == b)
            }) {
                report.example(
                    "unrelated_account",
                    "Bind the returned account to the requested account in the guarantee (and check authorization separately).",
                    json!({"input": as_input(input), "other_account_input": as_input(other),
                           "field": self.field.unwrap_or("result"), "accepted_return": as_json(value)}),
                );
                break;
            }
        }
    }
}
