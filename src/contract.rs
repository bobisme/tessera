// structured conflict at src/contract.rs
// base blob: 03f877bec8b9d75852a926ac5e9ca2f0c10c99c6
// side epoch blob: 7525c0e390c965aa1ed5d10d7a491aa281cd7f77
// side large-ints blob: ff8edff5c383a253e95836abfbc64116d38669d6

use crate::contract_rules::{self as rules, Output, Rule, Verdict};
use crate::{ExecutionFailure, FailureClass, Graph, Ty, Value};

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
            Self::Count | Self::Sum | Self::Product | Self::Energy => {
                self.rule().expect("shared integer formula").formula(xs)?
            }
            Self::Distance => crate::indexed::distance(xs).ok()?,
            Self::Mean | Self::Variance if !xs.is_empty() => {
<<<<<<< epoch (current)
                let mean = crate::ratio::quotient(sum()?, xs.len() as i64);
                let expected = if self == Self::Mean {
                    mean
                } else {
                    xs.iter().fold(-0.0f64, |s, &x| {
                        let d = x as f64 - mean;
                        s + d * d
                    }) / xs.len() as f64
                };
                return expected.is_finite().then_some(Value::Real(expected));
||||||| base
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
=======
                let mean = crate::ratio::quotient(sum()?, xs.len() as i64);
                return self.around(xs, mean);
>>>>>>> large-ints (workspace changes)
            }
            _ => return None,
        };
        Some(Value::Int(integer))
    }

    /// The mean, or the variance around it.
    pub(crate) fn around(self, xs: &[i64], mean: f64) -> Option<Value> {
        let expected = if self == Self::Mean {
            mean
        } else {
            xs.iter().fold(-0.0f64, |s, &x| {
                let d = x as f64 - mean;
                s + d * d
            }) / xs.len() as f64
        };
        expected.is_finite().then_some(Value::Real(expected))
    }

    /// The formula shared with CPU builds, if it has one.
    pub(crate) fn rule(self) -> Option<Rule> {
        Some(match self {
            Self::Count => Rule::Count,
            Self::Sum => Rule::Sum,
            Self::Product => Rule::Product,
            Self::Energy => Rule::Energy,
            Self::Distance | Self::Mean | Self::Variance => return None,
        })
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
            assert_eq!(rules::submultiset(xs, ys), included);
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

impl Predicate {
    /// The integer rule shared with CPU builds, if this predicate has one.
    pub(crate) fn rule(self) -> Option<Rule> {
        Some(match self {
            Rank(_) => return None,
            Reduction(metric) => return metric.rule(),
            Length(n) => Rule::Length(n),
            InputLength => Rule::InputLength,
            Permutation => Rule::Permutation,
            Submultiset => Rule::Submultiset,
            Smallest => Rule::Smallest,
            Largest => Rule::Largest,
            SmallestPositive => Rule::SmallestPositive,
            LargestPositive => Rule::LargestPositive,
            Frequent(desc) => Rule::Frequent(desc),
            FrequencyOrder(desc) => Rule::FrequencyOrder(desc),
            FirstTies => Rule::FirstTies,
            AtLeast(n) => Rule::AtLeast(n),
            DistinctCount(n) => Rule::DistinctCount(n),
            PositiveCount(n) => Rule::PositiveCount(n),
            Positive => Rule::Positive,
            Nonnegative => Rule::Nonnegative,
            Distinct => Rule::Distinct,
            Asc => Rule::Asc,
            Desc => Rule::Desc,
        })
    }
}

/// An integer clause target evaluated by the shared rules.
fn integer_output(value: &Value) -> Option<Output<'_, i64>> {
    match value {
        Value::Vector(xs) => Some(Output::Vector(xs)),
        Value::Int(x) => Some(Output::Int(*x)),
        _ => None,
    }
}

impl Clause {
    fn test<T: PartialOrd + Copy>(&self, xs: &[T], zero: T) -> bool {
        match self.predicate {
            Length(n) => xs.len() == n,
            AtLeast(n) => xs.len() >= n,
            Positive => xs.iter().all(|&x| x > zero),
            Nonnegative => xs.iter().all(|&x| x >= zero),
            Asc => xs.is_sorted(),
            Desc => xs.windows(2).all(|w| w[0] >= w[1]),
            _ => unreachable!("integer or relational predicate"),
        }
    }

    pub fn holds(&self, values: &[Value]) -> bool {
        self.accepts(&values[0], &values[self.slot])
    }

    pub fn accepts(&self, input: &Value, value: &Value) -> bool {
        if matches!(value, Value::Large(_)) {
            return self.exact_postcondition(input, value).is_none();
        }
        if let Rank(r) = self.predicate {
            return matches!((input,value),(Value::Vector(xs),Value::Int(y)) if r.accepts(xs,y));
        }
        if let Reduction(m) = self.predicate {
            return matches!(input,Value::Vector(xs) if m.accepts(xs,value) == Some(true));
        }
        if let (Some(rule), Value::Vector(xs), Some(output)) =
            (self.predicate.rule(), input, integer_output(value))
        {
            return rules::accepts(rule, xs, output);
        }
        // Clauses that only inspect the target hold for any input value,
        // as before the rules were shared.
        if self.predicate == InputLength {
            return value.len() == input.len();
        }
        if let (Some(rule), Some(output)) = (self.predicate.rule(), integer_output(value)) {
            if !rule.relational() {
                return rules::accepts(rule, &[], output);
            }
        }
        match value {
            Value::Reals(xs) => self.test(xs, 0.0),
            Value::Real(x) => self.test(&[*x], 0.0),
            Value::Vector(_)
            | Value::Int(_)
            | Value::Counts(_)
            | Value::Bool(_)
            | Value::Record(_)
            | Value::Tuple(_)
            | Value::Large(_) => {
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
        if let Some(mut failure) =
            c.postcondition_failure(&values[0], &values[c.slot], self.is_i64(0))
        {
            failure.declaration = self.span(c.line).map(Box::new);
            return Err(failure);
        }
        Ok(())
    }
}

impl Clause {
    pub(crate) fn precondition_failure(&self, xs: &[i64]) -> Option<ExecutionFailure> {
        let counts = rules::requires(self.predicate.rule().expect("integer requirement"), xs)?;
        self.required(counts)
    }

    pub(crate) fn required(&self, counts: rules::Counts) -> Option<ExecutionFailure> {
        let failure = ExecutionFailure::new(
            FailureClass::Precondition,
            "requires",
            format!("{} failed", self.text),
        );
        Some(match counts {
            Some((unit, observed, permitted)) => failure.with_counts(unit, observed, permitted),
            None => failure,
        })
    }

    pub(crate) fn postcondition_failure(
        &self,
        input: &Value,
        value: &Value,
        sized: bool,
    ) -> Option<ExecutionFailure> {
        let c = self;
        if matches!(value, Value::Large(_)) || matches!(input, Value::Large(_)) {
            return c.exact_postcondition(input, value);
        }
        if let (Some(rule), Value::Vector(xs), Some(output)) =
            (c.predicate.rule(), input, integer_output(value))
        {
            return match rules::ensures(rule, xs, output) {
                Verdict::Holds => None,
                Verdict::Unevaluable if !sized => c.exact_postcondition(input, value),
                Verdict::Unevaluable => Some(c.evaluation_failure(rule.metric().unwrap())),
                Verdict::Fails(counts) => {
                    let failure = c.unmet(value);
                    Some(match counts {
                        Some((unit, observed, permitted)) => {
                            failure.with_counts(unit, observed, permitted)
                        }
                        None => failure,
                    })
                }
            };
        }
        let failure = if let (Reduction(metric), Value::Vector(xs)) = (c.predicate, input) {
            match metric.accepts(xs, value) {
                Some(true) => return None,
                Some(false) => None,
                None if !sized => return c.exact_postcondition(input, value),
                None => Some(c.evaluation_failure(metric.tag())),
            }
        } else if c.accepts(input, value) {
            return None;
        } else {
            None
        };
        Some(failure.unwrap_or_else(|| {
            let failure = c.unmet(value);
            match c.predicate {
                Length(n) | AtLeast(n) => failure.with_counts("elements", value.len().unwrap(), n),
                InputLength => {
                    failure.with_counts("elements", value.len().unwrap(), input.len().unwrap())
                }
                _ => failure,
            }
        }))
    }

    pub(crate) fn unmet(&self, value: &impl std::fmt::Display) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::Postcondition,
            "ensures",
            format!("{} failed: got {value}", self.text),
        )
    }

    pub(crate) fn evaluation_failure(&self, operation: &str) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::PredicateEvaluation,
            operation,
            format!("{} could not be evaluated", self.text),
        )
    }
}

impl Clause {
    /// Why a build cannot evaluate a formula: an Int in it needs more than 64
    /// bits, which says nothing about the promise.
    fn build_failure(&self, operation: &str, sized: bool) -> ExecutionFailure {
        if sized {
            return self.evaluation_failure(operation);
        }
        let place = self
            .text
            .split_once(": ")
            .map_or("line 1", |(line, _)| line);
        let message = format!("{place}: {}", crate::composite::beyond::INT_LIMIT);
        ExecutionFailure::new(FailureClass::ResourceLimit, operation, message)
    }
}

/// A top-level clause prepared for a CPU build. Diagnostics are complete
/// interpreter failures (before linked remapping). In a postcondition message
/// the observed value appears where the build's marker was supplied.
pub(crate) struct ClauseTemplate {
    /// The authored clause, prefixed by its line.
    pub text: String,
    pub requires: bool,
    pub rule: Rule,
    pub slot: usize,
    pub failure: ExecutionFailure,
    /// The reduction formula itself failed, e.g. a checked sum overflowed.
    pub evaluation: Option<ExecutionFailure>,
}

impl Graph {
    /// Prepare every top-level clause, in declaration order, for a CPU build.
    /// Clauses outside the shared integer rules are refused, never skipped.
    pub(crate) fn contract_templates(&self, marker: &str) -> Result<Vec<ClauseTemplate>, String> {
        if !self.helper_contracts.is_empty() {
            return Err("contracts are not supported for composite programs".into());
        }
        let declared = |mut failure: ExecutionFailure, c: &Clause| {
            failure.declaration = self.span(c.line).map(Box::new);
            failure
        };
        self.contracts
            .iter()
            .map(|c| {
                let rule = c
                    .predicate
                    .rule()
                    .filter(|_| matches!(self.ty(c.slot), Ty::Vector | Ty::Int))
                    .ok_or_else(|| {
                        format!("{}: contract is not supported by CPU builds", c.text)
                    })?;
                let requires = c.output.is_none();
                let failure = if requires {
                    ExecutionFailure::new(
                        FailureClass::Precondition,
                        "requires",
                        format!("{} failed", c.text),
                    )
                } else {
                    c.unmet(&marker)
                };
                Ok(ClauseTemplate {
                    text: c.text.clone(),
                    requires,
                    rule,
                    slot: c.slot,
                    failure: declared(failure, c),
                    evaluation: rule
                        .metric()
                        .map(|metric| declared(c.build_failure(metric, self.is_i64(0)), c)),
                })
            })
            .collect()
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

#[test]
fn shared_rules_round_trip_and_agree_with_clause_typing() {
    let predicates = [
        "length = 3",
        "length = input",
        "length ≥ 2",
        "nonempty",
        "distinct-count ≥ 2",
        "positive-count ≥ 1",
        "positive",
        "nonnegative",
        "distinct",
        "nondecreasing",
        "nonincreasing",
        "permutation-of input",
        "submultiset-of input",
        "smallest-of input",
        "largest-of input",
        "smallest-of positive-input",
        "largest-of positive-input",
        "most-frequent-of input",
        "least-frequent-of input",
        "frequency-nonincreasing",
        "frequency-nondecreasing",
        "ties-by-first-occurrence",
        "count-of input",
        "sum-of input",
        "product-of input",
        "sum-of-squares-of input",
    ];
    let mut admitted = 0;
    for predicate in predicates {
        for (body, scalar) in [("xs → sort", false), ("xs → sum", true)] {
            for target in ["requires input", "ensures result"] {
                let Ok(graph) = crate::parse(&format!("{target} {predicate}\nf(xs) ← {body}"))
                else {
                    continue;
                };
                let clause = &graph.contracts[0];
                let rule = clause
                    .predicate
                    .rule()
                    .expect("every listed predicate is shared");
                let (tag, param) = rule.encode();
                assert_eq!(Rule::decode(tag, param), Some(rule), "{predicate}");
                // The launcher refuses metadata outside interpreter typing.
                assert!(
                    rule.admits(clause.output.is_none(), scalar && clause.output.is_some()),
                    "{target} {predicate} on {body}"
                );
                admitted += 1;
            }
        }
    }
    assert!(admitted >= predicates.len(), "{admitted}");
    for (tag, param) in [(0, 0), (26, 0), (255, 0), (6, 1), (22, 7)] {
        assert_eq!(Rule::decode(tag, param), None, "{tag} {param}");
    }
    assert!(!Rule::Permutation.admits(true, false));
    assert!(!Rule::Distinct.admits(false, true));
    assert!(!Rule::Sum.admits(false, false));
}
