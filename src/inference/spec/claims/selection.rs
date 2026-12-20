use super::*;
use std::collections::BTreeMap;

const VISIT_LIMIT: usize = 4096;

#[derive(Debug, Serialize)]
pub struct SelectionSearch {
    pub input: Option<Vec<i64>>,
    pub admitted_inputs_tested: usize,
    pub sampled_input_alphabet: &'static [i64],
    pub sampled_input_max_length: u32,
    pub boundary_max_length: usize,
    pub output_max_length: usize,
    pub visits_per_field_limit: usize,
    pub all_legal_results_covered: bool,
    pub candidates: &'static str,
}

struct Selection<'a> {
    field: &'a str,
    reduction: Option<Metric>,
}

impl<'a> Selection<'a> {
    fn parse(source: &'a str) -> Result<Self, String> {
        let reduction = |word: &str| match word.trim() {
            "length" => Some(Metric::Count),
            "sum" => Some(Metric::Sum),
            "product" => Some(Metric::Product),
            _ => None,
        };
        let invalid = || {
            "select a result field, or apply length, sum or product to a vector result field"
                .to_string()
        };
        let source = source.trim();
        let (field, metric) = if let Some((field, op)) = source.split_once('→') {
            (field.trim(), Some(reduction(op).ok_or_else(invalid)?))
        } else if let Some((op, arg)) = source.split_once('(') {
            (
                arg.strip_suffix(')').ok_or_else(invalid)?.trim(),
                Some(reduction(op).ok_or_else(invalid)?),
            )
        } else if let Some((op, arg)) = source.split_once(char::is_whitespace) {
            (arg.trim(), Some(reduction(op).ok_or_else(invalid)?))
        } else {
            (source, None)
        };
        let field = field.strip_prefix("result.").unwrap_or(field);
        if !crate::source::identifier(field) {
            return Err(invalid());
        }
        Ok(Self {
            field,
            reduction: metric,
        })
    }

    fn observe(&self, value: &Value) -> Option<serde_json::Value> {
        match (self.reduction, value) {
            (None, value) => Some(witness_value(value)),
            (Some(metric), Value::Vector(xs)) => metric.result(xs).as_ref().map(witness_value),
            _ => unreachable!("selection type already checked"),
        }
    }
}

pub(crate) fn determination_claims(
    header: &str,
    expression: &str,
    input: Option<&[i64]>,
) -> Result<SpecificationClaims, String> {
    let selection = Selection::parse(expression)?;
    let mut claims = declaration_claims(header, None)?;
    claims.selected_field = Some(selection.field.into());
    claims.selected_expression = Some(expression.trim().into());
    let Ok(g) = declared(header) else {
        return Ok(claims);
    };
    let selected = g
        .outputs
        .iter()
        .position(|(name, _)| name == selection.field)
        .ok_or_else(|| format!("unknown result field '{}'", selection.field))?;
    if selection.reduction.is_some() && g.ty(g.outputs[selected].1) != crate::Ty::Vector {
        return Err(format!("'{}' is not an integer vector", selection.field));
    }
    if claims.domain.status == Empty {
        return Ok(claims);
    }

    let mut search = SelectionSearch {
        input: input.map(<[i64]>::to_vec),
        admitted_inputs_tested: 0,
        sampled_input_alphabet: if input.is_none() { ALPHABET } else { &[] },
        sampled_input_max_length: if input.is_none() { SHORT_LENGTH } else { 0 },
        boundary_max_length: LIMIT,
        output_max_length: LIMIT,
        visits_per_field_limit: VISIT_LIMIT,
        all_legal_results_covered: false,
        candidates: "Enumerate input-submultiset vectors within the path and length limits; otherwise use bounded vector candidates. Scalar rank candidates come from the input; declared formulas are evaluated directly.",
    };
    if let Some(xs) = input {
        g.admit(xs)
            .map_err(|err| format!("selection input is not admitted: {err}"))?;
        search.admitted_inputs_tested = 1;
        let case = examine(&g, &selection, selected, xs)?;
        search.all_legal_results_covered = case.exact;
        claims.determination = case.claim;
    } else {
        if selection.reduction.is_none() {
            let field = declaration_claims(header, Some(selection.field))?.determination;
            if matches!(field.status, Proved | Refuted) {
                claims.determination = field;
                return Ok(claims);
            }
        }
        let mut state = State::new();
        state.assume(&g)?;
        let minima = g.contracts.iter().filter_map(|c| match c.predicate {
            Length(n) | AtLeast(n) if c.output.is_some() => Some(n),
            _ => None,
        });
        let domain_witness = claims
            .domain
            .witness
            .as_ref()
            .and_then(|w| serde_json::from_value::<Vec<i64>>(w["input"].clone()).ok());
        let mut contradiction = None;
        let mut overflow = None;
        let mut disagreement = None;
        for xs in domain_witness
            .into_iter()
            .chain(relation_inputs(state.dims[0].min, minima))
        {
            if g.admit(&xs).is_err() {
                continue;
            }
            search.admitted_inputs_tested += 1;
            let case = examine(&g, &selection, selected, &xs)?;
            match case.claim.status {
                Refuted => {
                    disagreement = Some(case.claim);
                    break;
                }
                Blocked if contradiction.is_none() => contradiction = Some(case.claim),
                Inconclusive if overflow.is_none() && matches!(case.claim.scope, ConcreteInput) => {
                    overflow = Some(case.claim);
                }
                _ => {}
            }
        }
        claims.determination = disagreement
            .or(contradiction)
            .or_else(|| {
                (claims.existence.status == Refuted).then(|| {
                    Claim::new(
                        Blocked,
                        NoEvidence,
                        "An admitted input has no legal result.",
                    )
                })
            })
            .or(overflow)
            .unwrap_or_else(|| {
                Claim::new(
                    Inconclusive,
                    BoundedSearch,
                    "No disagreement established in the bounded search.",
                )
            });
    }
    claims.selection_search = Some(search);
    Ok(claims)
}

struct Case {
    claim: Claim,
    exact: bool,
}

fn examine(
    g: &Graph,
    selection: &Selection<'_>,
    selected: usize,
    xs: &[i64],
) -> Result<Case, String> {
    let mut fields = Vec::new();
    let mut exact = true;
    for (name, slot) in &g.outputs {
        let (legal, exhaustive) = candidates(g, name, g.ty(*slot), xs)?;
        if legal.is_empty() && exhaustive {
            return Ok(Case {
                claim: Claim::new(
                    Blocked,
                    ConcreteInput,
                    "This admitted input has no legal result.",
                )
                .witness(json!({"input": xs, "field": name})),
                exact: true,
            });
        }
        fields.push(legal);
        exact &= exhaustive;
    }
    if fields.iter().any(Vec::is_empty) {
        return Ok(Case {
            claim: Claim::new(
                Inconclusive,
                BoundedSearch,
                "Search did not find a legal full result.",
            ),
            exact: false,
        });
    }
    let record = |observed: &Value| {
        g.outputs
            .iter()
            .zip(&fields)
            .enumerate()
            .map(|(i, ((name, _), values))| {
                (
                    name,
                    witness_value(if i == selected { observed } else { &values[0] }),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let mut first: Option<(&Value, serde_json::Value)> = None;
    let mut undefined = None;
    for candidate in &fields[selected] {
        let Some(value) = selection.observe(candidate) else {
            undefined.get_or_insert(candidate);
            continue;
        };
        match &first {
            Some((prior, prior_value)) if *prior_value != value => {
                return Ok(Case {
                    claim: Claim::new(
                        Refuted,
                        ConcreteInput,
                        "Two legal results disagree on the selection.",
                    )
                    .witness(json!({"input": xs, "field": selection.field,
                            "first": record(prior), "second": record(candidate),
                            "first_value": prior_value, "second_value": value})),
                    exact,
                });
            }
            None => first = Some((candidate, value)),
            _ => {}
        }
    }
    let claim = if let Some(candidate) = undefined {
        Claim::new(
            Inconclusive,
            ConcreteInput,
            "The selection overflows on a legal result.",
        )
        .witness(json!({"input": xs, "result": record(candidate)}))
    } else if let Some((candidate, value)) = first.filter(|_| exact) {
        Claim::new(
            Proved,
            ConcreteInput,
            "Every legal result on this input has the same selected value.",
        )
        .witness(json!({"input": xs, "result": record(candidate), "value": value}))
    } else {
        Claim::new(
            Inconclusive,
            BoundedSearch,
            "The legal result space was not exhausted.",
        )
    };
    Ok(Case { claim, exact })
}

pub(crate) fn candidates(
    g: &Graph,
    name: &str,
    ty: crate::Ty,
    xs: &[i64],
) -> Result<(Vec<Value>, bool), String> {
    let input = Value::Vector(xs.to_vec());
    let mut clauses = g
        .contracts
        .iter()
        .filter(|c| c.output.as_deref() == Some(name));
    if g.is_report() {
        let (_, goals) = g.report_goals()?;
        let (_, metric) = goals
            .iter()
            .find(|(field, _)| *field == name)
            .ok_or("missing declared formula")?;
        return Ok((
            metric
                .result(xs)
                .into_iter()
                .filter(|v| clauses.all(|c| c.accepts(&input, v)))
                .collect(),
            true,
        ));
    }
    if g.is_quantile() && ty == crate::Ty::Int {
        // Only a rank clause that entails input membership gives a finite pool.
        if !clauses
            .clone()
            .any(|c| matches!(c.predicate, Rank(crate::quantile::Property::Member)))
        {
            return Ok((vec![], false));
        }
        let mut values = xs.to_vec();
        values.sort_unstable();
        values.dedup();
        let exact = values.len() <= VISIT_LIMIT;
        let legal = values
            .into_iter()
            .take(VISIT_LIMIT)
            .map(Value::Int)
            .filter(|v| clauses.clone().all(|c| c.accepts(&input, v)))
            .collect();
        return Ok((legal, exact));
    }
    let field = Graph {
        contracts: clauses.cloned().collect(),
        ..Graph::default()
    };
    let mut post = Promises::default();
    for c in &field.contracts {
        post.add(c.predicate);
    }
    let seed = match post.legal_candidates(&field, xs) {
        Ok(seed) => seed,
        Err(_) => return Ok((vec![], true)),
    };
    if !post.included && post.max != Some(0) {
        return Ok((seed.into_iter().map(Value::Vector).collect(), false));
    }
    if post.max == Some(0) {
        return Ok((seed.into_iter().map(Value::Vector).collect(), true));
    }
    let mut pool = Vec::<(i64, usize)>::new();
    let mut indices = BTreeMap::new();
    for &x in xs {
        let i = *indices.entry(x).or_insert_with(|| {
            pool.push((x, 0));
            pool.len() - 1
        });
        pool[i].1 = if post.distinct { 1 } else { pool[i].1 + 1 };
    }
    let available = pool.iter().map(|(_, n)| n).sum();
    let min = if post.same_length {
        post.min.max(xs.len())
    } else {
        post.min
    };
    let mut max = post.max.unwrap_or(available).min(available);
    if post.same_length {
        max = max.min(xs.len());
    }
    let mut search = Vectors {
        input: &input,
        field: &field,
        min,
        max: max.min(LIMIT),
        remaining: VISIT_LIMIT,
        legal: vec![],
    };
    let exact = search.visit(&mut pool, &mut vec![]) && max <= LIMIT;
    if !exact {
        search.legal.extend(seed.into_iter().map(Value::Vector));
    }
    Ok((search.legal, exact))
}

struct Vectors<'a> {
    input: &'a Value,
    field: &'a Graph,
    min: usize,
    max: usize,
    remaining: usize,
    legal: Vec<Value>,
}

impl Vectors<'_> {
    fn visit(&mut self, pool: &mut [(i64, usize)], prefix: &mut Vec<i64>) -> bool {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            return false;
        };
        self.remaining = remaining;
        if prefix.len() >= self.min {
            let value = Value::Vector(prefix.clone());
            if self
                .field
                .contracts
                .iter()
                .all(|c| c.accepts(self.input, &value))
            {
                self.legal.push(value);
            }
        }
        if prefix.len() == self.max {
            return true;
        }
        for i in 0..pool.len() {
            if pool[i].1 > 0 {
                pool[i].1 -= 1;
                prefix.push(pool[i].0);
                let covered = self.visit(pool, prefix);
                prefix.pop();
                pool[i].1 += 1;
                if !covered {
                    return false;
                }
            }
        }
        true
    }
}
