//! Analyze the declared relation only. In particular, an output which
//! aliases %0 in the implementation must still be free to vary here.
use super::{Bounds, Graph, Predicate, State, Ty};
use crate::Value;
use Predicate::*;

#[derive(Debug, PartialEq, Eq)]
pub enum Specification {
    /// A deterministic checked computation, without a totality claim.
    Report,
    Complete(&'static str),
    Ambiguous {
        input: Vec<i64>,
        first: Vec<i64>,
        second: Vec<i64>,
    },
    NoOutput {
        input: Vec<i64>,
        reason: &'static str,
    },
    Inconclusive {
        tested: usize,
    },
}

pub fn specification(source: &str) -> Result<Specification, String> {
    if crate::quantile::present(source) {
        return crate::quantile::classify(source);
    }
    if report_header(source) {
        if source.contains('←') {
            crate::parse(source)?.report_goals()?;
        } else {
            report::synthesize(source)?;
        }
        return Ok(Specification::Report);
    }
    if source.contains('←') {
        let g = crate::parse(source)?;
        if g.outputs.len() > 1 {
            return record_spec(&g);
        }
        if g.outputs.len() == 1 && g.ty(g.outputs[0].1) == Ty::Vector {
            return classify(&g);
        }
        return Err("spec requires integer vector outputs".into());
    } else if let Some(g) = record_header(source)? {
        return record_spec(&g);
    }
    classify(&interface(source)?)
}

const RECORD_REASON: &str = "Every named field has a unique result on the common input domain.";

// Field order is the order of first declaration. Validate labels before
// interpolating them into source, and parse all clauses in their original scope.
fn record_header(source: &str) -> Result<Option<Graph>, String> {
    record_interface(source, false)
}

fn record_interface(source: &str, allow_single_field: bool) -> Result<Option<Graph>, String> {
    let mut g = Graph::default();
    for line in source.lines() {
        let mut words = line.split_whitespace();
        if let (Some("ensures"), Some(name)) = (words.next(), words.next())
            && !g.outputs.iter().any(|(n, _)| n == name)
        {
            if !name.starts_with(char::is_alphabetic)
                || !name
                    .chars()
                    .all(|c| c == '_' || (c.is_alphanumeric() && c != '²'))
            {
                return Err(format!("invalid output name: {name}"));
            }
            g.outputs.push((name.to_string(), 0));
        }
    }
    if g.outputs.len() < 2
        && !(allow_single_field && g.outputs.first().is_some_and(|(name, _)| name != "result"))
    {
        return Ok(None);
    }
    for (i, line) in source.lines().enumerate() {
        if !line.trim().is_empty() {
            g.add_clause(i + 1, line)?;
        }
    }
    Ok(Some(g))
}

fn field_header(g: &Graph, name: &str) -> Result<String, String> {
    let mut clauses = vec![];
    let mut declared = false;
    for c in &g.contracts {
        match &c.output {
            None => clauses.push(format!("requires input {}", c.predicate)),
            Some(n) if n == name => {
                declared = true;
                clauses.push(format!("ensures result {}", c.predicate));
            }
            _ => {}
        }
    }
    if !declared {
        return Err(format!("field {name} has no contract"));
    }
    Ok(clauses.join("\n"))
}

fn record_spec(g: &Graph) -> Result<Specification, String> {
    for (name, id) in &g.outputs {
        if g.ty(*id) != Ty::Vector {
            return Err(format!("field {name}: expected Int[]"));
        }
        let field = interface(&field_header(g, name)?)?;
        match classify(&field)? {
            Specification::Report => unreachable!("vector field"),
            Specification::Complete(_) => {}
            Specification::Ambiguous {
                input,
                first,
                second,
            } => {
                return Err(format!(
                    "field {name}: Ambiguous: {input:?} permits both {first:?} and {second:?}"
                ));
            }
            Specification::NoOutput { input, reason } => {
                return Err(format!(
                    "field {name}: No valid output for input {input:?}. {reason}"
                ));
            }
            Specification::Inconclusive { tested } => {
                return Err(format!(
                    "field {name}: inconclusive after {tested} admitted inputs"
                ));
            }
        }
    }
    Ok(Specification::Complete(RECORD_REASON))
}

fn interface(source: &str) -> Result<Graph, String> {
    let g = if source.contains('←') {
        crate::parse(source)?
    } else {
        // Bare headers use the default Int[] → Int[] signature.
        let mut g = Graph::default();
        g.outputs.push(("result".into(), 0));
        for (i, line) in source.lines().enumerate() {
            if !line.trim().is_empty() {
                g.add_clause(i + 1, line)?;
            }
        }
        if g.contracts.is_empty() {
            return Err("expected a contract header or program".into());
        }
        g
    };
    if g.outputs.len() != 1 || g.ty(g.outputs[0].1) != Ty::Vector {
        return Err("spec requires a single Int[] output".into());
    }
    Ok(g)
}

fn classify(g: &Graph) -> Result<Specification, String> {
    let mut state = State::new();
    state
        .assume(g)
        .map_err(|e| format!("Empty input domain: {e}"))?;
    let domain = state.dims[0];
    let mut post = Promises::default();
    for c in g.contracts.iter().filter(|c| c.output.is_some()) {
        post.add(c.predicate);
    }
    let mut tested = 0;
    let complete = post.complete(&state, g);
    for xs in relation_inputs(domain.min, [post.min]) {
        if g.admit(&xs).is_err() {
            continue;
        }
        tested += 1;
        // Require a domain witness before reporting a universal result.
        if let Some(reason) = complete {
            return Ok(Specification::Complete(reason));
        }
        let candidates = match post.legal_candidates(g, &xs) {
            Err(reason) => return Ok(Specification::NoOutput { input: xs, reason }),
            Ok(ys) => ys,
        };
        let mut valid = candidates.into_iter();
        if let Some(first) = valid.next()
            && let Some(second) = valid.find(|ys| ys != &first)
        {
            return Ok(Specification::Ambiguous {
                input: xs,
                first,
                second,
            });
        }
    }
    Ok(Specification::Inconclusive { tested })
}

const LIMIT: usize = 64;
const ALPHABET: &[i64] = &[0, 1, -1, 2];
const SHORT_LENGTH: u32 = 4;

fn relation_inputs(
    input_min: usize,
    output_minima: impl IntoIterator<Item = usize>,
) -> impl Iterator<Item = Vec<i64>> {
    // Small inputs give short witnesses; also try a few patterns near bounds.
    let boundary = std::iter::once(input_min)
        .chain(output_minima)
        .flat_map(|n| [n, n.saturating_add(1)])
        .filter(|&n| n <= LIMIT)
        .flat_map(|n| {
            let up = (1..=n as i64).collect::<Vec<_>>();
            let mut down = up.clone();
            down.reverse();
            [up, down, vec![1; n], vec![0; n], vec![-1; n]]
        });
    crate::check::inputs(ALPHABET, SHORT_LENGTH).chain(boundary)
}

mod claims;
pub use claims::*;
pub mod refinement;
mod repair;
pub use repair::{Kept, Repair, repair};
mod equations;
mod program;
mod report;
pub(crate) use equations::normalize as equations;
pub use program::{
    Discovery, Learned, Library, RankCost, SearchStats, Synthesis, learn, synthesize,
};
pub use report::report_header;

#[cfg(test)]
mod trial;

#[derive(Clone, Default)]
struct Promises {
    frequency: bool,
    min: usize,
    max: Option<usize>,
    same_length: bool,
    included: bool,
    smallest: bool,
    largest: bool,
    smallest_positive: bool,
    largest_positive: bool,
    asc: bool,
    desc: bool,
    distinct: bool,
    floor: Option<i64>,
}

impl Promises {
    fn legal_candidates(&self, g: &Graph, xs: &[i64]) -> Result<Vec<Vec<i64>>, &'static str> {
        let input = Value::Vector(xs.to_vec());
        let mut candidates = self.candidates(xs)?;
        candidates.retain(|ys| {
            let output = Value::Vector(ys.clone());
            g.contracts
                .iter()
                .filter(|c| c.output.is_some())
                .all(|c| c.accepts(&input, &output))
        });
        Ok(candidates)
    }

    fn add(&mut self, p: Predicate) {
        match p {
            Rank(_) | Reduction(_) => unreachable!("scalar formula on a vector"),
            Frequent(_) | FrequencyOrder(_) | FirstTies => {
                self.frequency = true;
                if !matches!(p, FrequencyOrder(_)) {
                    self.included = true;
                    self.distinct = true;
                }
            }
            Length(n) => {
                self.min = self.min.max(n);
                self.max = Some(self.max.unwrap_or(n).min(n));
            }
            AtLeast(n) => self.min = self.min.max(n),
            InputLength => self.same_length = true,
            Permutation => {
                self.same_length = true;
                self.included = true;
            }
            Submultiset => self.included = true,
            Smallest | Largest => {
                self.included = true;
                self.smallest |= p == Smallest;
                self.largest |= p == Largest;
            }
            SmallestPositive | LargestPositive => {
                self.included = true;
                self.floor = Some(1);
                self.smallest_positive |= p == SmallestPositive;
                self.largest_positive |= p == LargestPositive;
            }
            Asc => self.asc = true,
            Desc => self.desc = true,
            Distinct => self.distinct = true,
            Positive => self.floor = Some(1),
            Nonnegative => self.floor = Some(self.floor.unwrap_or(0)),
            PositiveCount(_) | DistinctCount(_) => unreachable!("input predicate"),
        }
    }

    fn complete(&self, state: &State, g: &Graph) -> Option<&'static str> {
        let Bounds { min, max } = state.dims[0];
        if self.min == 0 && self.max == Some(0) && (!self.same_length || max == 0) {
            return Some("The empty vector is the only allowed result.");
        }
        // Check every extra promise before invoking a uniqueness rule.
        if self.frequency {
            let has = |p| {
                g.contracts
                    .iter()
                    .any(|c| c.output.is_some() && c.predicate == p)
            };
            return (self.max == Some(self.min)
                && state.establishes(0, DistinctCount(self.min))
                && has(FirstTies)
                && [true, false].into_iter().any(|d| {
                    has(Frequent(d))
                        && has(FrequencyOrder(d))
                        && g.contracts.iter().filter(|c| c.output.is_some()).all(|c| {
                            matches!(
                                c.predicate,
                                Length(_) | AtLeast(_) | FirstTies | Distinct | Submultiset
                            ) || c.predicate == Frequent(d)
                                || c.predicate == FrequencyOrder(d)
                        })
                }))
            .then_some("Frequency and first occurrence give a unique ranking of distinct keys.");
        }
        if self.smallest_positive || self.largest_positive {
            return (!self.same_length
                && !self.smallest
                && !self.largest
                && self.smallest_positive != self.largest_positive
                && self.max == Some(self.min)
                && state.establishes(0, PositiveCount(self.min))
                && (!self.distinct || self.min <= 1 || state.establishes(0, Distinct))
                && (self.min <= 1 || self.asc != self.desc))
                .then_some("The positive selection has a fixed count and a unique output order.");
        }
        if !self.included
            || self.min > min
            || (self.distinct && !state.establishes(0, Distinct) && self.max != Some(1))
            || self
                .floor
                .is_some_and(|n| !state.establishes(0, if n == 1 { Positive } else { Nonnegative }))
        {
            return None;
        }
        if !self.same_length
            && self.max == Some(self.min)
            && self.smallest != self.largest
            && (self.min <= 1 || self.asc != self.desc)
        {
            return Some(if self.smallest {
                "The smallest values have a fixed count and a unique output order."
            } else {
                "The largest values have a fixed count and a unique output order."
            });
        }
        if !(self.same_length || self.min == max) || self.max.is_some_and(|n| n < max) {
            return None;
        }
        let required = |p| {
            g.contracts
                .iter()
                .any(|c| c.output.is_none() && c.predicate == p)
        };
        if max <= 1 || (required(Asc) && required(Desc)) {
            return Some("All admitted inputs have only one permutation.");
        }
        match (self.asc, self.desc) {
            (true, false) => {
                Some("Equal multiplicities and nondecreasing order specify ascending sort.")
            }
            (false, true) => {
                Some("Equal multiplicities and nonincreasing order specify descending sort.")
            }
            _ => None,
        }
    }

    fn candidates(&self, xs: &[i64]) -> Result<Vec<Vec<i64>>, &'static str> {
        let mut min = self.min;
        let mut max = self.max.unwrap_or(usize::MAX);
        if self.same_length {
            min = min.max(xs.len());
            max = max.min(xs.len());
        }
        if self.asc && self.desc && self.distinct {
            max = max.min(1);
        }
        if min > max {
            return Err("The length, order or distinctness constraints conflict.");
        }
        let mut pool = if self.included {
            xs.iter()
                .copied()
                .filter(|&v| self.floor.is_none_or(|n| v >= n))
                .collect::<Vec<_>>()
        } else {
            let start = self.floor.unwrap_or(0);
            (start..start + min.min(LIMIT) as i64 + 2).collect()
        };
        pool.sort_unstable();
        if self.distinct {
            pool.dedup();
        }
        if self.included && min > pool.len() {
            return Err("Too few eligible input occurrences for the required length.");
        }
        if min > LIMIT {
            return Ok(vec![]);
        }
        let mut results = Vec::new();
        // Prefer witnesses drawn from the input when inclusion is missing.
        // This lets a proposed relation retain one of the displayed outputs.
        if !self.included && min > 0 && min <= xs.len() {
            let mut sorted = xs.to_vec();
            sorted.sort_unstable();
            for part in [&sorted[..min], &sorted[sorted.len() - min..]] {
                let mut candidate = part.to_vec();
                if self.desc {
                    candidate.reverse();
                }
                results.push(candidate);
            }
        }
        for n in min..=max.min(min + 1).min(LIMIT).min(pool.len()) {
            if self.asc && self.desc && n > 0 {
                // Both orders force a constant vector.
                for &v in &pool {
                    if !self.included || pool.iter().filter(|&&x| x == v).count() >= n {
                        results.push(vec![v; n]);
                    }
                }
                if results.is_empty() {
                    return Err(
                        "No eligible input value occurs often enough for a constant result.",
                    );
                }
            } else {
                for part in [&pool[..n], &pool[pool.len() - n..]] {
                    if !self.desc {
                        results.push(part.to_vec());
                    }
                    if !self.asc {
                        results.push(part.iter().rev().copied().collect());
                    }
                }
            }
        }
        Ok(results)
    }
}
