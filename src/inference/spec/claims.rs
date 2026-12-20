//! Structured evidence for the declaration and the checked reference body.
use super::*;
use crate::{check, contract::Metric, modules::Target};
use serde::Serialize;
use serde_json::json;

mod selection;
pub use selection::SelectionSearch;
pub(crate) use selection::determination_claims;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Witnessed,
    Proved,
    Refuted,
    Empty,
    Inconclusive,
    Blocked,
    Missing,
    Conditional,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceScope {
    AdmittedDomain,
    ConcreteInput,
    BoundedSearch,
    CheckedReferenceGraph,
    AssumedContracts,
    NoEvidence,
}

#[derive(Debug, Serialize)]
pub struct Claim {
    pub status: ClaimStatus,
    pub scope: EvidenceScope,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<serde_json::Value>,
}

impl Claim {
    fn new(status: ClaimStatus, scope: EvidenceScope, reason: impl Into<String>) -> Self {
        Self {
            status,
            scope,
            reason: reason.into(),
            witness: None,
        }
    }

    fn witness(mut self, witness: serde_json::Value) -> Self {
        self.witness = Some(witness);
        self
    }
}

use ClaimStatus::*;
use EvidenceScope::*;

#[derive(Debug, Serialize)]
pub struct SearchBounds {
    pub input_alphabet: &'static [i64],
    pub exhaustive_input_max_length: u32,
    pub boundary_max_length: Option<usize>,
    pub candidates: &'static str,
    pub admitted_inputs_tested: usize,
    pub exhausted: bool,
}

#[derive(Debug, Serialize)]
pub struct ImplementationClaims {
    pub successful_returns: Claim,
    pub checked_failures: Claim,
    pub termination: Claim,
    pub dependencies: Vec<Target>,
    pub search: Option<SearchBounds>,
    pub body_returns_observed: usize,
}

impl ImplementationClaims {
    pub fn unavailable(status: ClaimStatus, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            successful_returns: Claim::new(status, NoEvidence, &reason),
            checked_failures: Claim::new(status, NoEvidence, &reason),
            termination: Claim::new(status, NoEvidence, reason),
            dependencies: vec![],
            search: Option::None,
            body_returns_observed: 0,
        }
    }

    /// Infer a forwarding call under the callee's declared contract. The
    /// argument is the unchanged input and the result is returned unchanged.
    pub(crate) fn assume_forwarded_contract(&mut self, caller: &str, callee: &str) {
        let implies = || -> Result<bool, String> {
            let caller = declared(caller)?;
            let callee = declared(callee)?;
            let mut state = State::new();
            state.assume(&caller)?;
            Ok(caller
                .outputs
                .iter()
                .map(|(n, id)| (n, caller.ty(*id)))
                .eq(callee.outputs.iter().map(|(n, id)| (n, callee.ty(*id))))
                && callee
                    .contracts
                    .iter()
                    .filter(|c| c.output.is_none())
                    .all(|c| state.implies(c))
                && caller
                    .contracts
                    .iter()
                    .filter(|c| c.output.is_some())
                    .all(|c| {
                        callee
                            .contracts
                            .iter()
                            .any(|d| c.output == d.output && c.predicate == d.predicate)
                    }))
        };
        if implies() == Ok(true) {
            self.successful_returns = Claim::new(
                Conditional,
                AssumedContracts,
                "Requires the named dependency to honor its declared promises on successful return.",
            );
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SpecificationClaims {
    pub fields: Vec<String>,
    pub selected_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_expression: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_search: Option<SelectionSearch>,
    pub domain: Claim,
    pub existence: Claim,
    pub determination: Claim,
    pub implementation: ImplementationClaims,
    pub search: Option<SearchBounds>,
}

impl SpecificationClaims {
    /// All three relational claims need positive evidence for a successful verdict.
    pub fn complete(&self) -> bool {
        self.domain.status == Witnessed
            && self.existence.status == Proved
            && self.determination.status == Proved
            && matches!(self.determination.scope, AdmittedDomain)
    }

    pub(crate) fn unsupported(field: Option<&str>, reason: String) -> Self {
        let unknown = || Claim::new(Inconclusive, NoEvidence, &reason);
        Self {
            fields: vec![],
            selected_field: field.map(str::to_owned),
            selected_expression: Option::None,
            selection_search: Option::None,
            domain: unknown(),
            existence: unknown(),
            determination: unknown(),
            implementation: ImplementationClaims::unavailable(Inconclusive, &reason),
            search: Option::None,
        }
    }
}

pub(crate) fn declared(header: &str) -> Result<Graph, String> {
    if crate::quantile::present(header) {
        crate::quantile::interface(header)
    } else if report_header(header) {
        report::synthesize(header).map(|s| s.graph)
    } else if let Some(record) = record_interface(header, true)? {
        Ok(record)
    } else {
        interface(header)
    }
}

pub(crate) fn declaration_claims(
    header: &str,
    field: Option<&str>,
) -> Result<SpecificationClaims, String> {
    let g = match declared(header) {
        Ok(graph) => graph,
        Err(reason) => return Ok(SpecificationClaims::unsupported(field, reason)),
    };
    let mut claims =
        SpecificationClaims::unsupported(field, "No supported rule established this claim.".into());
    claims.fields = g.outputs.iter().map(|(name, _)| name.clone()).collect();
    if let Some(field) = field
        && !claims.fields.iter().any(|f| f == field)
    {
        return Err(format!("unknown result field '{field}'"));
    }
    let mut state = State::new();
    if let Err(reason) = state.assume(&g) {
        claims.domain = Claim::new(Empty, AdmittedDomain, reason);
        claims.existence = Claim::new(Blocked, NoEvidence, "The input domain is empty.");
        claims.determination = Claim::new(Blocked, NoEvidence, "The input domain is empty.");
        return Ok(claims);
    }
    if g.is_quantile() {
        rank_claims(header, &g, state.dims[0].min, &mut claims);
    } else if g.is_report() {
        report_claims(&g, state.dims[0].min, &mut claims)?;
    } else {
        vector_claims(&g, &state, &mut claims);
    }
    if claims.existence.status == Refuted && claims.determination.status != Refuted {
        claims.determination = Claim::new(
            Blocked,
            NoEvidence,
            "An admitted input has no legal result.",
        );
    }
    Ok(claims)
}

fn rank_claims(header: &str, g: &Graph, min: usize, claims: &mut SpecificationClaims) {
    // Only the recognized complementary-bound fragment admits these rules.
    let verdict = match crate::quantile::classify(header) {
        Ok(verdict) => verdict,
        Err(reason) => {
            claims.domain = Claim::new(
                Inconclusive,
                BoundedSearch,
                "Search found no admitted input.",
            );
            let witness = relation_inputs(min, []).find(|xs| g.admit(xs).is_ok());
            let admitted = usize::from(witness.is_some());
            if let Some(input) = witness {
                claims.domain = domain_witness(&input);
            }
            claims.search = Some(SearchBounds {
                input_alphabet: ALPHABET,
                exhaustive_input_max_length: SHORT_LENGTH,
                boundary_max_length: Some(LIMIT),
                candidates: "Domain search only, including input lengths at the minimum and one above.",
                admitted_inputs_tested: admitted,
                exhausted: admitted == 0,
            });
            claims.existence = Claim::new(Inconclusive, NoEvidence, &reason);
            claims.determination = Claim::new(Inconclusive, NoEvidence, reason);
            return;
        }
    };
    claims.domain = domain_witness(&[0]);
    match verdict {
        Specification::Complete(reason) => {
            claims.existence = Claim::new(Proved, AdmittedDomain, reason);
            claims.determination = Claim::new(Proved, AdmittedDomain, reason);
        }
        Specification::Ambiguous {
            input,
            first,
            second,
        } => {
            claims.existence = Claim::new(
                Proved,
                AdmittedDomain,
                "A boundary rank meets both weak bounds on every nonempty input.",
            );
            claims.determination = Claim::new(Refuted, ConcreteInput, "The boundary admits two ranks.")
                .witness(json!({"input": input, "field": "result", "first": {"result": first[0]}, "second": {"result": second[0]}}));
        }
        Specification::NoOutput { input, reason } => {
            claims.existence = no_result(&input, "result", reason);
        }
        _ => unreachable!("rank verdict"),
    }
}

fn domain_witness(input: &[i64]) -> Claim {
    Claim::new(
        Witnessed,
        ConcreteInput,
        "This input satisfies the requirements.",
    )
    .witness(json!({"input": input}))
}

fn no_result(input: &[i64], field: &str, reason: &str) -> Claim {
    Claim::new(Refuted, ConcreteInput, reason).witness(json!({"input": input, "field": field}))
}

fn report_claims(g: &Graph, min: usize, claims: &mut SpecificationClaims) -> Result<(), String> {
    let (_, goals) = g.report_goals()?;
    let mut admitted = 0;
    let boundary = (min <= LIMIT).then(|| [vec![0; min], vec![i64::MAX; min.clamp(2, LIMIT)]]);
    for input in check::failure_inputs().chain(boundary.into_iter().flatten()) {
        if g.admit(&input).is_err() {
            continue;
        }
        admitted += 1;
        if admitted == 1 {
            claims.domain = domain_witness(&input);
        }
        if let Some((name, _)) = goals
            .iter()
            .find(|(_, metric)| metric.result(&input).is_none())
        {
            claims.existence =
                no_result(&input, name, "The declared checked formula has no value.");
            break;
        }
    }
    claims.search = Some(SearchBounds {
        input_alphabet: check::FAILURE_ALPHABET,
        exhaustive_input_max_length: check::FAILURE_LENGTH,
        boundary_max_length: Some(LIMIT),
        candidates: "Evaluate each declared checked formula on admitted inputs; also try zero and maximum-integer boundary vectors.",
        admitted_inputs_tested: admitted,
        exhausted: claims.existence.status != Refuted,
    });
    if admitted == 0 {
        claims.domain = Claim::new(
            Inconclusive,
            BoundedSearch,
            "Search found no admitted input.",
        );
    } else if goals.iter().all(|(_, metric)| *metric == Metric::Count) {
        claims.existence = Claim::new(Proved, AdmittedDomain, "Every count formula is defined.");
        claims.determination = Claim::new(Proved, AdmittedDomain, "Each field has a unique count.");
    } else if claims.existence.status != Refuted {
        claims.existence = Claim::new(
            Inconclusive,
            BoundedSearch,
            "No undefined formula was found within the search bounds.",
        );
        claims.determination = Claim::new(
            Inconclusive,
            NoEvidence,
            "The formulas are single-valued when defined; existence remains open.",
        );
    }
    Ok(())
}

fn vector_claims(g: &Graph, state: &State, claims: &mut SpecificationClaims) {
    let names = &claims.fields;
    let mut fields = vec![];
    for name in names {
        let field = Graph {
            contracts: g
                .contracts
                .iter()
                .filter(|c| c.output.as_ref().is_none_or(|n| n == name))
                .cloned()
                .collect(),
            ..Graph::default()
        };
        let mut post = Promises::default();
        for clause in field.contracts.iter().filter(|c| c.output.is_some()) {
            post.add(clause.predicate);
        }
        let unique = post.complete(state, &field);
        // A solution of a stronger relation also solves the original one.
        let mut ordered = post.clone();
        if !post.desc {
            ordered.asc = true;
        }
        let domain = state.dims[0];
        let max = post.max.unwrap_or(usize::MAX);
        let constant_solution = !post.included
            && !post.distinct
            && post.min <= max
            && post.min <= LIMIT
            && (!post.same_length || (post.min <= domain.min && max >= domain.max));
        let exists = unique.is_some()
            || (!post.frequency
                && (constant_solution || ordered.complete(state, &field).is_some()));
        fields.push((field, post, unique, exists));
    }
    let exists = fields.iter().all(|(_, _, _, exists)| *exists);
    let selected = |i: usize| {
        claims
            .selected_field
            .as_ref()
            .is_none_or(|f| f == &names[i])
    };
    let unique = fields
        .iter()
        .enumerate()
        .all(|(i, (_, _, unique, _))| !selected(i) || unique.is_some());
    let mut admitted = 0;
    let mut candidate_inputs = 0;
    let mut contradiction = Option::None;
    let mut ambiguity = Option::None;
    let mut exhausted = true;
    for input in relation_inputs(state.dims[0].min, fields.iter().map(|(_, p, _, _)| p.min)) {
        if g.admit(&input).is_err() {
            continue;
        }
        admitted += 1;
        if admitted == 1 {
            claims.domain = domain_witness(&input);
        }
        if exists && unique {
            exhausted = false;
            break;
        }
        candidate_inputs += 1;
        let mut candidates = vec![];
        for (i, (field, post, _, _)) in fields.iter().enumerate() {
            match post.legal_candidates(field, &input) {
                Ok(legal) => candidates.push(legal),
                Err(reason) => {
                    contradiction.get_or_insert_with(|| no_result(&input, &names[i], reason));
                    break;
                }
            }
        }
        // Field predicates are independent, but both full results must be legal.
        if ambiguity.is_none()
            && candidates.len() == fields.len()
            && candidates.iter().all(|legal| !legal.is_empty())
        {
            for (i, legal) in candidates.iter().enumerate().filter(|(i, _)| selected(*i)) {
                if let Some(other) = legal.iter().find(|ys| *ys != &legal[0]) {
                    let first = names
                        .iter()
                        .zip(candidates.iter().map(|ys| &ys[0]))
                        .collect::<std::collections::BTreeMap<_, _>>();
                    let mut second = first.clone();
                    second.insert(&names[i], other);
                    ambiguity = Some(Claim::new(Refuted, ConcreteInput, "Two legal results disagree.")
                        .witness(json!({"input": input, "field": names[i], "first": first, "second": second})));
                    break;
                }
            }
        }
        if ambiguity.is_some() && (contradiction.is_some() || exists) {
            exhausted = false;
            break;
        }
    }
    claims.search = Some(SearchBounds {
        input_alphabet: ALPHABET,
        exhaustive_input_max_length: SHORT_LENGTH,
        boundary_max_length: Some(LIMIT),
        candidates: "Boundary input patterns at the input and output minima and one above; output prefixes, suffixes, orders and constants at minimum length and one above (maximum length 64). Candidate outputs are not exhaustive.",
        admitted_inputs_tested: admitted,
        exhausted,
    });
    if admitted == 0 {
        claims.domain = Claim::new(
            Inconclusive,
            BoundedSearch,
            "Search found no admitted input.",
        );
    }
    claims.existence = contradiction.unwrap_or_else(|| {
        if admitted > 0 && exists {
            Claim::new(Proved, AdmittedDomain, "A constructive rule supplies every field on all admitted inputs.")
        } else {
            Claim::new(Inconclusive, BoundedSearch, format!("No contradiction proved after checking candidate outputs on {candidate_inputs} admitted inputs."))
        }
    });
    claims.determination = ambiguity.unwrap_or_else(|| {
        if admitted > 0 && exists && unique {
            Claim::new(Proved, AdmittedDomain, "A relation rule gives a unique value for each selected field.")
        } else {
            Claim::new(Inconclusive, BoundedSearch, format!("No disagreement found after checking candidate outputs on {candidate_inputs} admitted inputs."))
        }
    });
}

pub(crate) fn implementation_claims(
    g: &Graph,
    declared: &Graph,
    domain: &Claim,
) -> ImplementationClaims {
    let mut claims = ImplementationClaims::unavailable(
        Inconclusive,
        "No supported rule established this claim.",
    );
    if domain.status == Empty {
        return ImplementationClaims::unavailable(Blocked, "The input domain is empty.");
    }
    claims.termination = Claim::new(
        Proved,
        CheckedReferenceGraph,
        "The acyclic reference graph has only finite operations on finite inputs; checked failure also terminates.",
    );
    let mut state = State::new();
    let propagated = state.assume(g).and_then(|()| state.propagate(g));
    let same_interface = g.outputs.len() == declared.outputs.len()
        && declared.outputs.iter().all(|(name, slot)| {
            g.outputs
                .iter()
                .any(|(n, s)| n == name && g.ty(*s) == declared.ty(*slot))
        });
    let infers_promises = same_interface
        && propagated.is_ok()
        && g.contracts
            .iter()
            .filter(|c| c.output.is_some())
            .all(|c| state.implies(c) || g.matches_reduction(c) || g.matches_rank(c));
    let discharges_guards =
        propagated.is_ok() && state.guards.is_empty() && domain.status == Witnessed;
    let mut tested = 0;
    let mut exhausted = true;
    let boundary = domain
        .witness
        .as_ref()
        .and_then(|w| serde_json::from_value::<Vec<i64>>(w["input"].clone()).ok());
    for (input, outcome) in g.admitted_cases_from(check::failure_inputs().chain(boundary)) {
        tested += 1;
        match outcome {
            Ok(values) => {
                claims.body_returns_observed += 1;
                if claims.successful_returns.status != Refuted
                    && let Some(c) = g
                        .contracts
                        .iter()
                        .find(|c| c.output.is_some() && !c.holds(&values))
                {
                    claims.successful_returns = Claim::new(Refuted, ConcreteInput, &c.text)
                        .witness(json!({"input": input, "field": c.output, "actual": witness_value(&values[c.slot])}));
                }
            }
            Err(reason) if claims.checked_failures.status != Refuted => {
                claims.checked_failures =
                    Claim::new(Refuted, ConcreteInput, reason).witness(json!({"input": input}));
            }
            Err(_) => {}
        }
        if (claims.successful_returns.status == Refuted
            || infers_promises && claims.body_returns_observed > 0)
            && (claims.checked_failures.status == Refuted || discharges_guards)
        {
            exhausted = false;
            break;
        }
    }
    claims.search = Some(SearchBounds {
        input_alphabet: check::FAILURE_ALPHABET,
        exhaustive_input_max_length: check::FAILURE_LENGTH,
        boundary_max_length: Option::None,
        candidates: "Checked reference body on admitted test inputs and the domain witness, stopping once the obligations have evidence.",
        admitted_inputs_tested: tested,
        exhausted,
    });
    if claims.checked_failures.status != Refuted {
        claims.checked_failures = if discharges_guards {
            Claim::new(
                Proved,
                CheckedReferenceGraph,
                "Inference discharges all checked body guards.",
            )
        } else {
            let mut outstanding = propagated
                .err()
                .into_iter()
                .chain(state.guards)
                .collect::<Vec<_>>();
            if outstanding.is_empty() {
                outstanding.push("No admitted input established.".into());
            }
            Claim::new(
                Inconclusive,
                BoundedSearch,
                format!(
                    "No checked failure witnessed; outstanding: {}",
                    outstanding.join("; ")
                ),
            )
        };
    }
    if !same_interface && claims.successful_returns.status != Refuted {
        claims.successful_returns = Claim::new(
            Inconclusive,
            CheckedReferenceGraph,
            "The body output names or types differ from the declaration's analyzed interface.",
        );
    } else if claims.successful_returns.status != Refuted {
        claims.successful_returns = if infers_promises
            && (claims.body_returns_observed > 0 || discharges_guards)
        {
            Claim::new(
                Proved,
                CheckedReferenceGraph,
                "Inference establishes every promise on successful body returns.",
            )
        } else {
            Claim::new(
                Inconclusive,
                BoundedSearch,
                "No violating return was found, and the promises on successful returns were not confirmed.",
            )
        };
    }
    claims
}

fn witness_value(value: &Value) -> serde_json::Value {
    match value {
        Value::Vector(xs) => json!(xs),
        Value::Counts(xs) => json!(xs),
        Value::Int(x) => json!(x),
        Value::Real(x) => json!(x),
        Value::Reals(xs) => json!(xs),
        Value::Bool(value) => json!(value),
        Value::Tuple(values) => json!(values.iter().map(witness_value).collect::<Vec<_>>()),
    }
}
