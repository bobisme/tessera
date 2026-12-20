use crate::{ExecutionFailure, FailureClass, Graph, Ty, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Predicate {
    Rank(crate::quantile::Property),
    Reduction(Metric),
    Length(usize),
    InputLength,
    Permutation,
    Submultiset,
    Smallest,
    Largest,
    SmallestPositive,
    LargestPositive,
    Frequent(bool),
    FrequencyOrder(bool),
    FirstTies,
    AtLeast(usize),
    DistinctCount(usize),
    PositiveCount(usize),
    Positive,
    Nonnegative,
    Distinct,
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Metric {
    Count,
    Sum,
    Product,
    Energy,
    Distance,
    Mean,
    Variance,
}

impl Metric {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Product => "product",
            Self::Energy => "energy",
            Self::Distance => "distance",
            Self::Mean => "mean",
            Self::Variance => "variance",
        }
    }
    pub(crate) fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "count-of" => Self::Count,
            "sum-of" => Self::Sum,
            "product-of" => Self::Product,
            "sum-of-squares-of" => Self::Energy,
            "pair-distance-of" => Self::Distance,
            "mean-of" => Self::Mean,
            "population-variance-of" => Self::Variance,
            _ => return None,
        })
    }

    // Execute the declared formula independently of the program's slots.
    // Checked integer folds are ordered, including overflow before cancellation.
    pub(crate) fn result(self, xs: &[i64]) -> Option<Value> {
        let sum = || xs.iter().copied().try_fold(0i64, i64::checked_add);
        let integer = match self {
            Self::Count => xs.len() as i64,
            Self::Sum => sum()?,
            Self::Distance => crate::indexed::distance(xs).ok()?,
            Self::Product => xs.iter().copied().try_fold(1i64, i64::checked_mul)?,
            Self::Energy => xs
                .iter()
                .try_fold(0i64, |s, &x| s.checked_add(x.checked_mul(x)?))?,
            Self::Mean | Self::Variance if !xs.is_empty() => {
                let mean = sum()? as f64 / xs.len() as f64;
                let expected = if self == Self::Mean {
                    mean
                } else {
                    xs.iter().fold(-0.0f64, |s, &x| {
                        let d = x as f64 - mean;
                        s + d * d
                    }) / xs.len() as f64
                };
                return expected.is_finite().then_some(Value::Real(expected));
            }
            _ => return None,
        };
        Some(Value::Int(integer))
    }

    fn accepts(self, xs: &[i64], value: &Value) -> Option<bool> {
        match (self.result(xs), value) {
            (Some(Value::Real(expected)), Value::Real(actual)) => {
                Some(expected.to_bits() == actual.to_bits())
            }
            (Some(expected), _) => Some(&expected == value),
            (None, _) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Clause {
    pub output: Option<String>,
    pub slot: usize,
    pub predicate: Predicate,
    pub text: String,
    pub line: usize,
}

use Predicate::*;

#[test]
fn relational_oracle() {
    let linked =
        crate::modules::Project::load(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sort.tes"))
            .unwrap()
            .link()
            .unwrap();
    let graph = crate::parse(&linked.source).unwrap();
    let extremes =
        crate::parse("ensures result smallest-of input\nensures result largest-of input\nensures result smallest-of positive-input\nensures result largest-of positive-input\nf(x) ← x")
            .unwrap();
    let bank = crate::check::inputs(&[i64::MIN, -1, 0, 1, i64::MAX], 4).collect::<Vec<_>>();
    let mut accepted = 0;
    for xs in &bank {
        let mut sorted = xs.clone();
        sorted.sort_unstable();
        let positives = &sorted[sorted.partition_point(|v| *v <= 0)..];
        let mut slots = [Value::Vector(xs.clone()), Value::Vector(vec![])];
        for ys in &bank {
            // Independent oracle: compare sorted lists or remove one
            // matching element at a time, without a frequency table.
            let mut candidate = ys.clone();
            candidate.sort_unstable();
            let mut available = xs.clone();
            let included = ys.iter().all(|y| {
                let Some(i) = available.iter().position(|x| x == y) else {
                    return false;
                };
                available.swap_remove(i);
                true
            });
            assert_eq!(submultiset(xs, ys), included);
            slots[1] = Value::Vector(ys.clone());
            assert_eq!(graph.contracts[0].holds(&slots), sorted == candidate);
            let n = ys.len();
            assert_eq!(
                extremes.contracts[0].accepts(&slots[0], &slots[1]),
                n <= xs.len() && sorted[..n] == candidate
            );
            assert_eq!(
                extremes.contracts[1].accepts(&slots[0], &slots[1]),
                n <= xs.len() && sorted[xs.len() - n..] == candidate
            );
            assert_eq!(
                extremes.contracts[2].accepts(&slots[0], &slots[1]),
                n <= positives.len() && positives[..n] == candidate
            );
            assert_eq!(
                extremes.contracts[3].accepts(&slots[0], &slots[1]),
                n <= positives.len() && positives[positives.len() - n..] == candidate
            );
            let ok = graph.contracts.iter().all(|c| c.holds(&slots));
            assert_eq!(ok, *ys == sorted, "{xs:?} → {ys:?}");
            accepted += usize::from(ok);
        }
    }
    assert_eq!(accepted, bank.len());
    println!("{} pairs, {accepted} accepted", bank.len() * bank.len());
}

impl std::fmt::Display for Predicate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Rank(r) => return write!(f, "{r}"),
            Reduction(m) => match m {
                Metric::Count => "count-of input",
                Metric::Sum => "sum-of input",
                Metric::Product => "product-of input",
                Metric::Energy => "sum-of-squares-of input",
                Metric::Distance => "pair-distance-of input",
                Metric::Mean => "mean-of input",
                Metric::Variance => "population-variance-of input",
            },
            Length(n) => return write!(f, "length = {n}"),
            InputLength => "length = input",
            Permutation => "permutation-of input",
            Submultiset => "submultiset-of input",
            Smallest => "smallest-of input",
            Largest => "largest-of input",
            SmallestPositive => "smallest-of positive-input",
            LargestPositive => "largest-of positive-input",
            Frequent(true) => "most-frequent-of input",
            Frequent(false) => "least-frequent-of input",
            FrequencyOrder(true) => "frequency-nonincreasing",
            FrequencyOrder(false) => "frequency-nondecreasing",
            FirstTies => "ties-by-first-occurrence",
            AtLeast(1) => "nonempty",
            AtLeast(n) => return write!(f, "length ≥ {n}"),
            PositiveCount(n) => return write!(f, "positive-count ≥ {n}"),
            DistinctCount(n) => return write!(f, "distinct-count ≥ {n}"),
            Positive => "positive",
            Nonnegative => "nonnegative",
            Distinct => "distinct",
            Asc => "nondecreasing",
            Desc => "nonincreasing",
        })
    }
}

// Count the requested output, so checking a short prefix uses space
// proportional to the number of distinct output elements.
fn submultiset(input: &[i64], output: &[i64]) -> bool {
    if output.len() > input.len() {
        return false;
    }
    if output.is_empty() {
        return true;
    }
    let mut needed = HashMap::new();
    for &v in output {
        *needed.entry(v).or_insert(0usize) += 1;
    }
    for v in input {
        if let Some(n) = needed.get_mut(v) {
            *n -= 1;
            if *n == 0 {
                needed.remove(v);
                if needed.is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

// Check each clause independently of the execution sort. For each count,
// the selected keys must form a prefix of its first-seen bucket for ties.
fn frequency_test(p: Predicate, xs: &[i64], ys: &[i64]) -> bool {
    let mut counts = HashMap::new();
    let mut keys = Vec::new();
    for &x in xs {
        let n = counts.entry(x).or_insert(0usize);
        if *n == 0 {
            keys.push(x);
        }
        *n += 1;
    }
    if ys.iter().any(|y| !counts.contains_key(y)) {
        return false;
    }
    match p {
        Frequent(desc) => {
            let selected: HashSet<_> = ys.iter().copied().collect();
            if selected.len() != ys.len() {
                return false;
            }
            let values = ys.iter().map(|y| counts[y]);
            let cutoff = if desc { values.min() } else { values.max() };
            cutoff.is_none_or(|c| {
                keys.iter().all(|x| {
                    selected.contains(x) || if desc { counts[x] <= c } else { counts[x] >= c }
                })
            })
        }
        FrequencyOrder(desc) => ys.windows(2).all(|w| {
            if desc {
                counts[&w[0]] >= counts[&w[1]]
            } else {
                counts[&w[0]] <= counts[&w[1]]
            }
        }),
        FirstTies => {
            let mut buckets = HashMap::<usize, Vec<i64>>::new();
            for x in keys.into_iter().rev() {
                buckets.entry(counts[&x]).or_default().push(x);
            }
            ys.iter()
                .all(|y| buckets.get_mut(&counts[y]).unwrap().pop() == Some(*y))
        }
        _ => unreachable!(),
    }
}

impl Clause {
    fn test<T: PartialOrd + Copy>(&self, xs: &[T], zero: T) -> bool {
        match self.predicate {
            Length(n) => xs.len() == n,
            Rank(_) | Reduction(_) | InputLength | Permutation | Submultiset | Smallest
            | Largest | SmallestPositive | LargestPositive | Frequent(_) | FrequencyOrder(_)
            | FirstTies => {
                unreachable!("relational output predicate")
            }
            AtLeast(n) => xs.len() >= n,
            Positive => xs.iter().all(|&x| x > zero),
            Nonnegative => xs.iter().all(|&x| x >= zero),
            Asc => xs.is_sorted(),
            Desc => xs.windows(2).all(|w| w[0] >= w[1]),
            Distinct | DistinctCount(_) | PositiveCount(_) => unreachable!("integer predicate"),
        }
    }

    fn integers(&self, xs: &[i64]) -> bool {
        match self.predicate {
            Distinct => {
                let mut seen = HashSet::new();
                xs.iter().all(|x| seen.insert(x))
            }
            DistinctCount(n) => {
                let mut seen = HashSet::new();
                xs.iter().filter(|&&x| seen.insert(x)).take(n).count() == n
            }
            PositiveCount(n) => xs.iter().filter(|&&x| x > 0).take(n).count() == n,
            _ => self.test(xs, 0),
        }
    }

    pub fn holds(&self, values: &[Value]) -> bool {
        self.accepts(&values[0], &values[self.slot])
    }

    pub fn accepts(&self, input: &Value, value: &Value) -> bool {
        if let Rank(r) = self.predicate {
            return matches!((input,value),(Value::Vector(xs),Value::Int(y)) if r.accepts(xs,*y));
        }
        if let Reduction(m) = self.predicate {
            return matches!(input,Value::Vector(xs) if m.accepts(xs,value) == Some(true));
        }
        if matches!(self.predicate, Frequent(_) | FrequencyOrder(_) | FirstTies) {
            let (Value::Vector(xs), Value::Vector(ys)) = (input, value) else {
                unreachable!()
            };
            return frequency_test(self.predicate, xs, ys);
        }
        if matches!(
            self.predicate,
            Permutation | Submultiset | Smallest | Largest | SmallestPositive | LargestPositive
        ) {
            let (Value::Vector(input), Value::Vector(output)) = (input, value) else {
                unreachable!("integer relation")
            };
            if self.predicate == Permutation && input.len() != output.len() {
                return false;
            }
            let filtered = matches!(self.predicate, SmallestPositive | LargestPositive);
            if (filtered && output.iter().any(|&x| x <= 0)) || !submultiset(input, output) {
                return false;
            }
            // Inclusion accounts for duplicates at the cutoff. Every
            // occurrence strictly better than the cutoff must be present.
            let better = |bound: i64, small: bool| {
                let count = |xs: &[i64]| {
                    xs.iter()
                        .filter(|&&v| {
                            (!filtered || v > 0) && if small { v < bound } else { v > bound }
                        })
                        .count()
                };
                count(input) == count(output)
            };
            return match self.predicate {
                Smallest | SmallestPositive => output.iter().max().is_none_or(|&v| better(v, true)),
                Largest | LargestPositive => output.iter().min().is_none_or(|&v| better(v, false)),
                _ => true,
            };
        }
        if self.predicate == InputLength {
            return value.len() == input.len();
        }
        match value {
            Value::Vector(xs) => self.integers(xs),
            Value::Reals(xs) => self.test(xs, 0.0),
            Value::Int(x) => self.test(&[*x], 0),
            Value::Real(x) => self.test(&[*x], 0.0),
            Value::Counts(_) | Value::Bool(_) | Value::Record(_) | Value::Tuple(_) => {
                unreachable!("unsupported contract target")
            }
        }
    }
}

impl Graph {
    // Evaluate the body once per admitted input, without enforcing any
    // postcondition: a false promise must never mask another counterexample.
    pub(crate) fn admitted_cases(
        &self,
    ) -> impl Iterator<Item = (Vec<i64>, Result<Vec<Value>, String>)> {
        self.admitted_cases_from(crate::check::failure_inputs())
    }

    pub(crate) fn admitted_cases_from(
        &self,
        inputs: impl Iterator<Item = Vec<i64>>,
    ) -> impl Iterator<Item = (Vec<i64>, Result<Vec<Value>, String>)> {
        inputs.filter(|xs| self.admit(xs).is_ok()).map(|xs| {
            let result = self.body(xs.clone(), false);
            (xs, result)
        })
    }

    pub(crate) fn search_promises(&self, mut pending: Vec<&Clause>, report: &mut Vec<String>) {
        let mut admitted = 0;
        let mut returned = 0;
        for (xs, result) in self.admitted_cases() {
            admitted += 1;
            let Ok(values) = result else {
                continue;
            };
            returned += 1;
            pending.retain(|c| {
                let value = &values[c.slot];
                if c.holds(&values) {
                    return true;
                }
                report.push(format!("refuted: {} on {xs:?}, got {value}", c.text));
                false
            });
            if pending.is_empty() {
                break;
            }
        }
        for c in pending {
            report.push(format!(
                "unconfirmed: {} ({returned} returns from {admitted} admitted test inputs)",
                c.text
            ));
        }
    }

    pub(crate) fn add_clause(&mut self, line: usize, text: &str) -> Result<(), String> {
        let clause = self.lower_clause(line, text, 0, &self.outputs)?;
        self.contracts.push(clause);
        Ok(())
    }

    pub(crate) fn lower_clause(
        &self,
        line: usize,
        text: &str,
        input: usize,
        outputs: &[(String, usize)],
    ) -> Result<Clause, String> {
        if let Some(property) = crate::quantile::property(text)? {
            let slot = outputs
                .iter()
                .find(|(name, _)| name == "result")
                .ok_or("rank properties require result")?
                .1;
            if self.ty(slot) != Ty::Int {
                return Err("rank properties require an integer result".into());
            }
            return Ok(Clause {
                output: Some("result".into()),
                slot,
                predicate: Rank(property),
                text: format!("line {line}: {}", text.trim()),
                line,
            });
        }
        let words = text.split_whitespace().collect::<Vec<_>>();
        let (output, slot, rest) = match words.as_slice() {
            ["requires", "input", rest @ ..] => (None, input, rest),
            ["ensures", name, rest @ ..] => {
                let (_, slot) = outputs
                    .iter()
                    .find(|(s, _)| s == name)
                    .ok_or_else(|| format!("line {line}: unknown output {name}"))?;
                (Some(name.to_string()), *slot, rest)
            }
            _ => {
                return Err(format!(
                    "line {line}: expected requires input or ensures OUTPUT"
                ));
            }
        };
        let n = |s: &str| {
            crate::source::natural(s).map_err(|_| format!("line {line}: invalid length {s}"))
        };
        let predicate = match rest {
            [word, "input"] if output.is_some() && Metric::parse(word).is_some() => {
                Reduction(Metric::parse(word).unwrap())
            }
            ["most-frequent-of", "input"] if output.is_some() => Frequent(true),
            ["least-frequent-of", "input"] if output.is_some() => Frequent(false),
            ["frequency-nonincreasing"] if output.is_some() => FrequencyOrder(true),
            ["frequency-nondecreasing"] if output.is_some() => FrequencyOrder(false),
            ["ties-by-first-occurrence"] if output.is_some() => FirstTies,
            ["permutation-of", "input"] if output.is_some() => Permutation,
            ["submultiset-of", "input"] if output.is_some() => Submultiset,
            ["smallest-of", "input"] if output.is_some() => Smallest,
            ["largest-of", "input"] if output.is_some() => Largest,
            ["smallest-of", "positive-input"] if output.is_some() => SmallestPositive,
            ["largest-of", "positive-input"] if output.is_some() => LargestPositive,
            ["length", "=", "input"] if output.is_some() => InputLength,
            ["length", "=", k] => Length(n(k)?),
            ["length", ">=" | "≥", k] => AtLeast(n(k)?),
            ["distinct-count", ">=" | "≥", k] if output.is_none() => DistinctCount(n(k)?),
            ["positive-count", ">=" | "≥", k] if output.is_none() => PositiveCount(n(k)?),
            ["nonempty"] => AtLeast(1),
            ["positive"] => Positive,
            ["nonnegative"] => Nonnegative,
            ["distinct"] => Distinct,
            ["nondecreasing"] => Asc,
            ["nonincreasing"] => Desc,
            _ => {
                return Err(format!(
                    "line {line}: invalid contract predicate: {}",
                    rest.join(" ")
                ));
            }
        };
        let ty = self.ty(slot);
        let valid = if let Reduction(m) = predicate {
            ty == if matches!(m, Metric::Mean | Metric::Variance) {
                Ty::Real
            } else {
                Ty::Int
            }
        } else {
            match ty {
                Ty::Vector => true,
                Ty::Reals => !matches!(
                    predicate,
                    Distinct
                        | Permutation
                        | Submultiset
                        | Smallest
                        | Largest
                        | SmallestPositive
                        | LargestPositive
                        | Frequent(_)
                        | FrequencyOrder(_)
                        | FirstTies
                ),
                Ty::Int | Ty::Real => matches!(predicate, Positive | Nonnegative),
                Ty::Counts | Ty::Bool | Ty::Tuple => false,
            }
        };
        if !valid {
            return Err(format!("line {line}: predicate incompatible with {ty:?}"));
        }
        Ok(Clause {
            output,
            slot,
            predicate,
            text: format!("line {line}: {}", text.trim()),
            line,
        })
    }

    pub(crate) fn admit(&self, xs: &[i64]) -> Result<(), String> {
        self.admit_checked(xs).map_err(|e| e.to_string())
    }

    pub(crate) fn admit_checked(&self, xs: &[i64]) -> Result<(), ExecutionFailure> {
        self.admit_recording::<false>(xs, |_, _| {})
    }

    pub(crate) fn admit_recording<const OBSERVE: bool>(
        &self,
        xs: &[i64],
        mut record: impl FnMut(usize, crate::observe::Progress),
    ) -> Result<(), ExecutionFailure> {
        use crate::observe::Progress::*;
        for (id, c) in self.contracts.iter().enumerate() {
            if c.output.is_none() {
                if OBSERVE {
                    record(
                        crate::observe::clause_work_id(self.nodes.len(), id),
                        Enter(None),
                    );
                }
                let failure = c.precondition_failure(xs);
                if OBSERVE {
                    record(
                        crate::observe::clause_work_id(self.nodes.len(), id),
                        Finished(failure.as_ref().map(|failure| failure.class)),
                    );
                }
                if let Some(mut failure) = failure {
                    failure.declaration = self.span(c.line).map(Box::new);
                    return Err(failure);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn check_postcondition(
        &self,
        c: &Clause,
        values: &[Value],
    ) -> Result<(), ExecutionFailure> {
        if let Some(mut failure) = c.postcondition_failure(&values[0], &values[c.slot]) {
            failure.declaration = self.span(c.line).map(Box::new);
            return Err(failure);
        }
        Ok(())
    }
}

impl Clause {
    pub(crate) fn precondition_failure(&self, xs: &[i64]) -> Option<ExecutionFailure> {
        if self.integers(xs) {
            return None;
        }
        let failure = ExecutionFailure::new(
            FailureClass::Precondition,
            "requires",
            format!("{} failed", self.text),
        );
        Some(match self.predicate {
            Length(n) | AtLeast(n) => failure.with_counts("elements", xs.len(), n),
            PositiveCount(n) => {
                let count = xs.iter().filter(|&&v| v > 0).count();
                failure.with_counts("positive_elements", count, n)
            }
            DistinctCount(n) => {
                let count = xs.iter().collect::<HashSet<_>>().len();
                failure.with_counts("distinct_elements", count, n)
            }
            _ => failure,
        })
    }

    pub(crate) fn postcondition_failure(
        &self,
        input: &Value,
        value: &Value,
    ) -> Option<ExecutionFailure> {
        let c = self;
        let failure = if let (Reduction(metric), Value::Vector(xs)) = (c.predicate, input) {
            match metric.accepts(xs, value) {
                Some(true) => return None,
                Some(false) => None,
                None => Some(ExecutionFailure::new(
                    FailureClass::PredicateEvaluation,
                    metric.tag(),
                    format!("{} could not be evaluated", c.text),
                )),
            }
        } else if c.accepts(input, value) {
            return None;
        } else {
            None
        };
        Some(failure.unwrap_or_else(|| {
            let failure = ExecutionFailure::new(
                FailureClass::Postcondition,
                "ensures",
                format!("{} failed: got {value}", c.text),
            );
            match c.predicate {
                Length(n) | AtLeast(n) => failure.with_counts("elements", value.len().unwrap(), n),
                InputLength => {
                    failure.with_counts("elements", value.len().unwrap(), input.len().unwrap())
                }
                _ => failure,
            }
        }))
    }
}

impl Graph {
    // Conservative review gate: additions to requires or deletions from
    // ensures need review even when the finite input bank cannot distinguish them.
    pub fn preserve(&self, old: &Graph) -> Result<(), String> {
        for (from, to, post) in [(self, old, false), (old, self, true)] {
            for (name, c) in &from.helper_contracts {
                if c.output.is_some() == post
                    && !to.helper_contracts.iter().any(|(n, d)| {
                        n == name && c.output == d.output && c.predicate == d.predicate
                    })
                {
                    return Err(format!(
                        "Contract review required for helper {name}: {}",
                        c.text
                    ));
                }
            }
            for c in &from.contracts {
                if c.output.is_some() == post
                    && !to
                        .contracts
                        .iter()
                        .any(|other| other.output == c.output && other.predicate == c.predicate)
                {
                    let change = if post {
                        "missing reference promise"
                    } else {
                        "new input requirement"
                    };
                    return Err(format!("Contract review required ({change}): {}", c.text));
                }
            }
        }
        Ok(())
    }
}
