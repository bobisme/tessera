//! Integer contract predicates shared by the interpreter, generated stock CPU
//! Rust and the packaged native launcher. Every consumer evaluates the same
//! source, so a clause cannot hold in one implementation and fail in another.
//! Keep this file dependent on `std` only: it is compiled as a crate module,
//! embedded in standalone CPU artifacts and linked into the prebuilt launcher.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

/// A clause over an integer input vector and an integer vector or `Int` value.
/// Rank properties, real-valued targets and the distance, mean and variance
/// formulas are evaluated by the interpreter alone; builds refuse them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Length(usize),
    InputLength,
    AtLeast(usize),
    DistinctCount(usize),
    PositiveCount(usize),
    Positive,
    Nonnegative,
    Distinct,
    Asc,
    Desc,
    Permutation,
    Submultiset,
    Smallest,
    Largest,
    SmallestPositive,
    LargestPositive,
    Frequent(bool),
    FrequencyOrder(bool),
    FirstTies,
    Count,
    Sum,
    Product,
    Energy,
}

/// Observed and permitted counts reported with a failed clause.
pub type Counts = Option<(&'static str, usize, usize)>;

pub enum Verdict {
    Holds,
    Fails(Counts),
    /// The declared formula itself failed, e.g. a checked sum overflowed.
    Unevaluable,
}

/// What the clauses need of a number: an `i64`, or in the interpreter an Int
/// of any size.
pub trait Whole: Clone + Ord + std::hash::Hash + std::fmt::Debug + From<i64> {
    fn plus(&self, other: &Self) -> Option<Self>;
    fn times(&self, other: &Self) -> Option<Self>;
    fn sum(xs: &[Self]) -> Option<Self> {
        xs.iter().try_fold(Self::from(0), |s, x| s.plus(x))
    }
    fn product(xs: &[Self]) -> Option<Self> {
        xs.iter().try_fold(Self::from(1), |s, x| s.times(x))
    }
}

impl Whole for i64 {
    fn plus(&self, other: &Self) -> Option<Self> {
        self.checked_add(*other)
    }
    fn times(&self, other: &Self) -> Option<Self> {
        self.checked_mul(*other)
    }
    fn sum(xs: &[Self]) -> Option<Self> {
        super::totals::sum_of(xs)
    }
    fn product(xs: &[Self]) -> Option<Self> {
        super::totals::product_of(xs)
    }
}

#[derive(Clone, Copy)]
pub enum Output<'a, N = i64> {
    Vector(&'a [N]),
    Int(N),
}

impl<N: std::fmt::Debug> std::fmt::Display for Output<'_, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vector(xs) => write!(f, "{xs:?}"),
            Self::Int(x) => write!(f, "{x:?}"),
        }
    }
}

impl Rule {
    /// Private wire encoding for generated code and launcher metadata.
    pub fn encode(self) -> (u8, u64) {
        use Rule::*;
        match self {
            Length(n) => (1, n as u64),
            InputLength => (2, 0),
            AtLeast(n) => (3, n as u64),
            DistinctCount(n) => (4, n as u64),
            PositiveCount(n) => (5, n as u64),
            Positive => (6, 0),
            Nonnegative => (7, 0),
            Distinct => (8, 0),
            Asc => (9, 0),
            Desc => (10, 0),
            Permutation => (11, 0),
            Submultiset => (12, 0),
            Smallest => (13, 0),
            Largest => (14, 0),
            SmallestPositive => (15, 0),
            LargestPositive => (16, 0),
            Frequent(true) => (17, 0),
            Frequent(false) => (18, 0),
            FrequencyOrder(true) => (19, 0),
            FrequencyOrder(false) => (20, 0),
            FirstTies => (21, 0),
            Count => (22, 0),
            Sum => (23, 0),
            Product => (24, 0),
            Energy => (25, 0),
        }
    }

    pub fn decode(tag: u8, param: u64) -> Option<Self> {
        use Rule::*;
        let n = usize::try_from(param).ok()?;
        let rule = match tag {
            1 => Length(n),
            2 => InputLength,
            3 => AtLeast(n),
            4 => DistinctCount(n),
            5 => PositiveCount(n),
            6 => Positive,
            7 => Nonnegative,
            8 => Distinct,
            9 => Asc,
            10 => Desc,
            11 => Permutation,
            12 => Submultiset,
            13 => Smallest,
            14 => Largest,
            15 => SmallestPositive,
            16 => LargestPositive,
            17 => Frequent(true),
            18 => Frequent(false),
            19 => FrequencyOrder(true),
            20 => FrequencyOrder(false),
            21 => FirstTies,
            22 => Count,
            23 => Sum,
            24 => Product,
            25 => Energy,
            _ => return None,
        };
        // Parameterless rules carry a zero parameter; reject anything else.
        (rule.encode() == (tag, param)).then_some(rule)
    }

    /// Reduction rules compare against an independently evaluated formula.
    pub fn metric(self) -> Option<&'static str> {
        Some(match self {
            Rule::Count => "count",
            Rule::Sum => "sum",
            Rule::Product => "product",
            Rule::Energy => "energy",
            _ => return None,
        })
    }

    /// Whether the interpreter's typing admits this rule on the input
    /// (`requires`) or on an output of the given kind. Launchers check
    /// decoded metadata with this before evaluating any clause.
    pub fn admits(self, requires: bool, scalar_output: bool) -> bool {
        use Rule::*;
        let on_input = matches!(
            self,
            Length(_)
                | AtLeast(_)
                | DistinctCount(_)
                | PositiveCount(_)
                | Positive
                | Nonnegative
                | Distinct
                | Asc
                | Desc
        );
        if requires {
            on_input
        } else if scalar_output {
            matches!(self, Positive | Nonnegative) || self.metric().is_some()
        } else {
            !matches!(self, DistinctCount(_) | PositiveCount(_)) && self.metric().is_none()
        }
    }

    pub fn relational(self) -> bool {
        use Rule::*;
        matches!(
            self,
            Permutation
                | Submultiset
                | Smallest
                | Largest
                | SmallestPositive
                | LargestPositive
                | Frequent(_)
                | FrequencyOrder(_)
                | FirstTies
        )
    }

    /// Element-wise and length predicates over one integer sequence.
    pub fn integers<N: Whole>(self, xs: &[N]) -> bool {
        use Rule::*;
        let zero = &N::from(0);
        match self {
            Length(n) => xs.len() == n,
            AtLeast(n) => xs.len() >= n,
            Positive => xs.iter().all(|x| x > zero),
            Nonnegative => xs.iter().all(|x| x >= zero),
            Asc => xs.is_sorted(),
            Desc => xs.windows(2).all(|w| w[0] >= w[1]),
            Distinct => {
                let mut seen = HashSet::new();
                xs.iter().all(|x| seen.insert(x))
            }
            DistinctCount(n) => {
                let mut seen = HashSet::new();
                xs.iter().filter(|&x| seen.insert(x)).take(n).count() == n
            }
            PositiveCount(n) => xs.iter().filter(|&x| x > zero).take(n).count() == n,
            _ => unreachable!("relational or reduction contract predicate"),
        }
    }

    // Execute the declared formula independently of the program's slots.
    // A sum or product of 64-bit numbers fails only if the result does not fit.
    pub fn formula<N: Whole>(self, xs: &[N]) -> Option<N> {
        match self {
            Rule::Count => Some(N::from(xs.len() as i64)),
            Rule::Sum => N::sum(xs),
            Rule::Product => N::product(xs),
            Rule::Energy => xs.iter().try_fold(N::from(0), |s, x| s.plus(&x.times(x)?)),
            _ => unreachable!("not a reduction"),
        }
    }
}

/// `None` when the requirement on the input holds, else the failure counts.
pub fn requires<N: Whole>(rule: Rule, xs: &[N]) -> Option<Counts> {
    if rule.integers(xs) {
        return None;
    }
    Some(match rule {
        Rule::Length(n) | Rule::AtLeast(n) => Some(("elements", xs.len(), n)),
        Rule::PositiveCount(n) => Some((
            "positive_elements",
            xs.iter().filter(|&v| *v > N::from(0)).count(),
            n,
        )),
        Rule::DistinctCount(n) => Some((
            "distinct_elements",
            xs.iter().collect::<HashSet<_>>().len(),
            n,
        )),
        _ => None,
    })
}

/// Evaluate a promise about `output`, computed from `input`.
pub fn ensures<N: Whole>(rule: Rule, input: &[N], output: Output<'_, N>) -> Verdict {
    if rule.metric().is_some() {
        return match (rule.formula(input), output) {
            (None, _) => Verdict::Unevaluable,
            (Some(expected), Output::Int(actual)) if expected == actual => Verdict::Holds,
            (Some(_), _) => Verdict::Fails(None),
        };
    }
    let len = match &output {
        Output::Vector(ys) => ys.len(),
        Output::Int(_) => 1,
    };
    if accepts(rule, input, output) {
        return Verdict::Holds;
    }
    Verdict::Fails(match rule {
        Rule::Length(n) | Rule::AtLeast(n) => Some(("elements", len, n)),
        Rule::InputLength => Some(("elements", len, input.len())),
        _ => None,
    })
}

/// Whether a non-reduction clause accepts `output` for `input`.
pub fn accepts<N: Whole>(rule: Rule, input: &[N], output: Output<'_, N>) -> bool {
    if rule.relational() {
        let Output::Vector(output) = output else {
            unreachable!("integer relation")
        };
        return relation(rule, input, output);
    }
    match (rule, output) {
        (Rule::InputLength, Output::Vector(ys)) => ys.len() == input.len(),
        (Rule::InputLength, Output::Int(_)) => unreachable!("length of a scalar"),
        (_, Output::Vector(ys)) => rule.integers(ys),
        (_, Output::Int(x)) => rule.integers(&[x]),
    }
}

fn relation<N: Whole>(rule: Rule, input: &[N], output: &[N]) -> bool {
    use Rule::*;
    if matches!(rule, Frequent(_) | FrequencyOrder(_) | FirstTies) {
        return frequency_test(rule, input, output);
    }
    if rule == Permutation && input.len() != output.len() {
        return false;
    }
    let filtered = matches!(rule, SmallestPositive | LargestPositive);
    let zero = &N::from(0);
    if (filtered && output.iter().any(|x| x <= zero)) || !submultiset(input, output) {
        return false;
    }
    // Inclusion accounts for duplicates at the cutoff. Every
    // occurrence strictly better than the cutoff must be present.
    let better = |bound: &N, small: bool| {
        let count = |xs: &[N]| {
            xs.iter()
                .filter(|&v| (!filtered || v > zero) && if small { v < bound } else { v > bound })
                .count()
        };
        count(input) == count(output)
    };
    match rule {
        Smallest | SmallestPositive => output.iter().max().is_none_or(|v| better(v, true)),
        Largest | LargestPositive => output.iter().min().is_none_or(|v| better(v, false)),
        _ => true,
    }
}

// Count the requested output, so checking a short prefix uses space
// proportional to the number of distinct output elements.
pub fn submultiset<N: Whole>(input: &[N], output: &[N]) -> bool {
    if output.len() > input.len() {
        return false;
    }
    if output.is_empty() {
        return true;
    }
    let mut needed = HashMap::new();
    for v in output {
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
fn frequency_test<N: Whole>(rule: Rule, xs: &[N], ys: &[N]) -> bool {
    let mut counts = HashMap::new();
    let mut keys = Vec::new();
    for x in xs {
        let n = counts.entry(x).or_insert(0usize);
        if *n == 0 {
            keys.push(x);
        }
        *n += 1;
    }
    if ys.iter().any(|y| !counts.contains_key(y)) {
        return false;
    }
    match rule {
        Rule::Frequent(desc) => {
            let selected: HashSet<_> = ys.iter().collect();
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
        Rule::FrequencyOrder(desc) => ys.windows(2).all(|w| {
            if desc {
                counts[&w[0]] >= counts[&w[1]]
            } else {
                counts[&w[0]] <= counts[&w[1]]
            }
        }),
        Rule::FirstTies => {
            let mut buckets = HashMap::<usize, Vec<&N>>::new();
            for x in keys.into_iter().rev() {
                buckets.entry(counts[&x]).or_default().push(x);
            }
            ys.iter()
                .all(|y| buckets.get_mut(&counts[y]).unwrap().pop() == Some(y))
        }
        _ => unreachable!(),
    }
}
