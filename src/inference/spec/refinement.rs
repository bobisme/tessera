//! Example-guided refinement of a single vector result. Examples only
//! eliminate alternatives; they never establish completeness or intent.
use super::{
    Graph, LIMIT, Predicate, Predicate::*, Specification, State, Synthesis, Value, classify,
    interface, synthesize,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct Alternative {
    pub additions: Vec<String>,
    pub spec: String,
    pub program: Synthesis,
}

pub struct Question {
    pub input: Vec<i64>,
    /// Each output maps to indices in this response's alternatives.
    pub answers: BTreeMap<Vec<i64>, Vec<usize>>,
}

pub struct Report {
    pub original: Specification,
    pub generated: usize,
    pub alternatives: Vec<Alternative>,
    pub question: Option<Question>,
    pub tested: usize,
}

// Enumerate subsets in increasing size, including singleton membership for
// quotas where ordering is immaterial. No template invents a quota or guard.
fn templates(g: &Graph) -> Vec<Vec<Predicate>> {
    let mut sets = vec![];
    let mut add = |family: &[Predicate]| {
        for mask in 1..(1 << family.len()) {
            let missing = family
                .iter()
                .enumerate()
                .filter_map(|(i, &p)| {
                    (mask & (1 << i) != 0
                        && !g
                            .contracts
                            .iter()
                            .any(|c| c.output.is_some() && c.predicate == p))
                    .then_some(p)
                })
                .collect::<Vec<_>>();
            if !missing.is_empty() && !sets.contains(&missing) {
                sets.push(missing);
            }
        }
    };
    for p in [
        Permutation,
        Smallest,
        Largest,
        SmallestPositive,
        LargestPositive,
    ] {
        for order in [Asc, Desc] {
            add(&[p, order]);
        }
    }
    for d in [true, false] {
        add(&[Frequent(d), FrequencyOrder(d), FirstTies]);
    }
    sets.sort_by_key(Vec::len);
    sets
}

fn alternatives(g: &Graph, header: &str) -> Result<Vec<Alternative>, String> {
    let mut options: Vec<Alternative> = vec![];
    for predicates in templates(g) {
        let additions = predicates
            .iter()
            .map(|p| format!("ensures result {p}"))
            .collect::<Vec<_>>();
        if options
            .iter()
            .any(|a| a.additions.iter().all(|line| additions.contains(line)))
        {
            continue;
        }
        let spec = format!("{}\n{}", header.trim_end(), additions.join("\n"));
        let amended = interface(&spec)?;
        // Skip templates without a general uniqueness rule before witness search.
        let mut promises = super::Promises::default();
        for c in amended.contracts.iter().filter(|c| c.output.is_some()) {
            promises.add(c.predicate);
        }
        let mut state = State::new();
        state.assume(&amended)?;
        if promises.complete(&state, &amended).is_none() {
            continue;
        }
        let Ok(program) = synthesize(&spec) else {
            continue;
        };
        program.graph.preserve(g)?;
        options.push(Alternative {
            additions,
            spec,
            program,
        });
    }
    Ok(options)
}

fn validate(g: &Graph, xs: &[i64], ys: &[i64]) -> Result<(), String> {
    g.admit(xs)?;
    let x = Value::Vector(xs.to_vec());
    let y = Value::Vector(ys.to_vec());
    for c in g.contracts.iter().filter(|c| c.output.is_some()) {
        if !c.accepts(&x, &y) {
            return Err(format!("output violates {}", c.text));
        }
    }
    Ok(())
}

fn run(g: &Graph, xs: &[i64]) -> Result<Vec<i64>, String> {
    let values = g.execute(xs.to_vec(), true)?;
    match &values[g.outputs[0].1] {
        Value::Vector(v) => Ok(v.clone()),
        _ => Err("expected a vector implementation".into()),
    }
}

fn bank(g: &Graph) -> Result<Vec<Vec<i64>>, String> {
    let mut state = State::new();
    state.assume(g)?;
    let min = state.dims[0].min;
    let mut inputs = crate::check::inputs(&[0, 1, 2, -1], 4).collect::<Vec<_>>();
    for n in min..=min.saturating_add(2).min(LIMIT) {
        let up = (1..=n as i64).collect::<Vec<_>>();
        inputs.push(up.iter().rev().copied().collect());
        if n > 1 {
            let mut repeated = up.clone();
            repeated[n - 1] = 1;
            inputs.push(repeated);
            let mut mixed = up.clone();
            mixed[0] = 0;
            inputs.push(mixed);
        }
        inputs.push(up);
    }
    inputs.sort_by_key(Vec::len);
    let mut seen = BTreeSet::new();
    inputs.retain(|xs| g.admit(xs).is_ok() && seen.insert(xs.clone()));
    Ok(inputs)
}

/// Project record declarations onto a single result for each decision. Keep
/// the original header for synthesis so declaration order is never inferred.
pub fn fields(header: &str) -> Result<Vec<(String, String)>, String> {
    if header.contains('←') {
        return Err("expected a standalone contract header".into());
    }
    if crate::quantile::present(header) {
        crate::quantile::classify(header)?;
        return Ok(vec![("result".into(), header.into())]);
    }
    if let Some(g) = super::record_header(header)? {
        if g.outputs.len() > 32 {
            return Err("expected at most 32 fields".into());
        }
        g.outputs
            .iter()
            .map(|(name, _)| Ok((name.clone(), super::field_header(&g, name)?)))
            .collect()
    } else {
        interface(header)?;
        Ok(vec![("result".into(), header.into())])
    }
}

/// Validate an answer before storing it in a paused session.
pub fn validate_example(header: &str, xs: &[i64], ys: &[i64]) -> Result<(), String> {
    if crate::quantile::present(header) {
        return crate::quantile::validate(header, xs, ys);
    }
    validate(&interface(header)?, xs, ys)
}

pub fn refine(header: &str, examples: &[(Vec<i64>, Vec<i64>)]) -> Result<Report, String> {
    if crate::quantile::present(header) {
        return crate::quantile::refine(header, examples);
    }
    if header.contains('←') {
        return Err("refine expects a standalone contract header".into());
    }
    let g = interface(header)?;
    let mut seen = BTreeMap::new();
    for (i, (xs, ys)) in examples.iter().enumerate() {
        validate(&g, xs, ys).map_err(|e| format!("example {i}: {e}"))?;
        if seen.insert(xs, ys).is_some_and(|old| old != ys) {
            return Err(format!(
                "example {i}: conflicting outputs for the same input"
            ));
        }
    }
    let mut report = Report {
        original: classify(&g)?,
        generated: 0,
        alternatives: vec![],
        question: None,
        tested: 0,
    };
    if matches!(
        report.original,
        Specification::Complete(_) | Specification::NoOutput { .. }
    ) {
        return Ok(report);
    }
    for option in alternatives(&g, header)? {
        report.generated += 1;
        let mut matches = true;
        for (x, y) in examples {
            if run(&option.program.graph, x)? != *y {
                matches = false;
                break;
            }
        }
        if matches {
            report.alternatives.push(option);
        }
    }
    let count = report.alternatives.len();
    if count < 2 {
        return Ok(report);
    }
    // Minimize the worst remaining group, then maximize distinct answers.
    // The input bank is length ordered, so the first equally good split wins.
    let mut best = (count, count);
    for xs in bank(&g)? {
        if seen.contains_key(&xs) {
            continue;
        }
        report.tested += 1;
        let mut answers = BTreeMap::<_, Vec<usize>>::new();
        for (i, a) in report.alternatives.iter().enumerate() {
            let ys = run(&a.program.graph, &xs)?;
            validate(&g, &xs, &ys)?;
            answers.entry(ys).or_default().push(i);
        }
        if answers.len() < 2 {
            continue;
        }
        let score = (
            answers.values().map(Vec::len).max().unwrap(),
            count - answers.len(),
        );
        if score < best {
            best = score;
            report.question = Some(Question { input: xs, answers });
            if best.0 == 1 {
                break;
            }
        }
    }
    Ok(report)
}
