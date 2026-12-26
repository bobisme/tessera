//! Abstract interpretation of the eager logical graph. Facts hold only if
//! execution reaches the next node. No runtime check is removed by this pass.
use crate::{
    Binary, Graph, Op, Ty,
    contract::{Clause, Predicate},
};
mod helpers;
pub(crate) mod spec;
mod synthesis;
pub use synthesis::Suggestions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    Safe,
    Conditional,
    Impossible,
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: usize,
    max: usize,
}

impl Bounds {
    fn exact(n: usize) -> Self {
        Self { min: n, max: n }
    }
    fn fixed(self) -> bool {
        self.min == self.max
    }
    fn intersect(self, b: Self) -> Self {
        Self {
            min: self.min.max(b.min),
            max: self.max.min(b.max),
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Order {
    #[default]
    Unknown,
    Asc,
    Desc,
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Sign {
    #[default]
    Any,
    Nonnegative,
    Positive,
    Zero,
}

#[derive(Default, Clone, Copy, Debug)]
struct Facts {
    // Each value occurs at most as often as in the entry input.
    input_submultiset: bool,
    // Which end of the sorted input this multiset came from. Reordering
    // changes `order` but preserves `selection`.
    selection: Order,
    positive_selection: Order,
    // Only a table built directly from input retains first-seen provenance.
    input_counts: bool,
    ranked: Option<bool>,
    // Shared dimensions express equality even when the length is unknown.
    dim: Option<usize>,
    length_of: Option<usize>,
    order: Order,
    unique: bool,
    sign: Sign,
}

pub struct Analysis {
    pub safety: Safety,
    pub guards: Vec<String>,
    pub guarantees: Vec<String>,
    pub contracts: Vec<String>,
    pub unresolved: usize,
}

#[derive(serde::Serialize)]
pub(crate) struct TakeLength {
    pub slot: usize,
    pub input: usize,
    pub minimum: usize,
    pub status: LengthStatus,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LengthStatus {
    RuntimeCheck,
    EstablishedOnReach,
    Impossible,
}

#[derive(Default)]
pub(crate) struct ViewChecks {
    pub takes: Vec<TakeLength>,
    pub guard_slots: Vec<Option<usize>>,
}

// The first dimensions measure the input, its distinct keys and its positives.
const DISTINCT: usize = 1;
const POSITIVE: usize = 2;

struct State {
    dims: Vec<Bounds>,
    slots: Vec<Facts>,
    guards: Vec<String>,
    view_checks: Option<ViewChecks>,
}

impl State {
    fn assume(&mut self, g: &Graph) -> Result<(), String> {
        self.assume_with(g, &[])
    }

    fn assume_with(&mut self, g: &Graph, extra: &[Clause]) -> Result<(), String> {
        use Predicate::*;
        let [b, distinct, positive, ..] = self.dims.as_mut_slice() else {
            unreachable!()
        };
        let x = &mut self.slots[0];
        let (mut asc, mut desc) = (false, false);
        for c in g
            .contracts
            .iter()
            .chain(extra)
            .filter(|c| c.output.is_none())
        {
            match c.predicate {
                Rank(_) | Reduction(_) | InputLength | Permutation | Submultiset | Smallest
                | Largest | SmallestPositive | LargestPositive | Frequent(_)
                | FrequencyOrder(_) | FirstTies => {
                    unreachable!("output-only promise")
                }
                Length(n) => *b = b.intersect(Bounds::exact(n)),
                AtLeast(n) => b.min = b.min.max(n),
                DistinctCount(n) => distinct.min = distinct.min.max(n),
                PositiveCount(n) => positive.min = positive.min.max(n),
                Positive => x.sign = Sign::Positive,
                Nonnegative if x.sign == Sign::Any => x.sign = Sign::Nonnegative,
                Nonnegative => {}
                Distinct => x.unique = true,
                Asc => asc = true,
                Desc => desc = true,
            }
            if asc && desc && x.unique {
                b.max = b.max.min(1);
            }
            b.min = b.min.max(distinct.min).max(positive.min);
            if b.min > b.max {
                return Err(format!(
                    "{} conflicts with earlier input requirements",
                    c.text
                ));
            }
        }
        distinct.max = b.max;
        positive.max = b.max;
        if b.min > 0 {
            distinct.min = distinct.min.max(1);
        }
        x.order = if asc {
            Order::Asc
        } else if desc {
            Order::Desc
        } else {
            Order::Unknown
        };
        Ok(())
    }

    fn implies(&self, c: &Clause) -> bool {
        self.establishes(c.slot, c.predicate)
    }

    fn permutation(&self, x: Facts) -> bool {
        x.input_submultiset
            && (x.dim == Some(0)
                || (self.dims[0].fixed()
                    && self.length(x).fixed()
                    && self.length(x).min == self.dims[0].min))
    }

    fn establishes(&self, slot: usize, predicate: Predicate) -> bool {
        use Predicate::*;
        let x = self.slots[slot];
        let b = x.dim.map_or(Bounds::exact(1), |d| self.dims[d]);
        match predicate {
            Rank(_) | Reduction(_) => false, // handled using the exact expression tree in Graph::analyze
            Frequent(d) | FrequencyOrder(d) => b.max == 0 || x.ranked == Some(d),
            FirstTies => b.max == 0 || x.ranked.is_some(),
            Permutation => self.permutation(x),
            Submultiset => x.input_submultiset,
            Smallest => b.max == 0 || self.permutation(x) || x.selection == Order::Asc,
            Largest => b.max == 0 || self.permutation(x) || x.selection == Order::Desc,
            SmallestPositive | LargestPositive => {
                let small = predicate == SmallestPositive;
                b.max == 0
                    || x.positive_selection == if small { Order::Asc } else { Order::Desc }
                    || (self.slots[0].sign == Sign::Positive
                        && self.establishes(slot, if small { Smallest } else { Largest }))
            }
            DistinctCount(n) => {
                (self.permutation(x) && self.dims[DISTINCT].min >= n)
                    || (b.min >= n && (n <= 1 || x.unique))
            }
            PositiveCount(n) => {
                (self.permutation(x) && self.dims[POSITIVE].min >= n)
                    || n == 0
                    || (b.min >= n && x.sign == Sign::Positive)
            }
            Length(n) => b.fixed() && b.min == n,
            InputLength => {
                x.dim == Some(0) || (b.fixed() && self.dims[0].fixed() && b.min == self.dims[0].min)
            }
            AtLeast(n) => b.min >= n,
            Positive => {
                b.max == 0
                    || x.sign == Sign::Positive
                    || x.length_of.is_some_and(|d| self.dims[d].min > 0)
            }
            Nonnegative => b.max == 0 || x.sign != Sign::Any,
            Distinct => b.max <= 1 || x.unique,
            Asc => b.max <= 1 || x.order == Order::Asc || x.sign == Sign::Zero,
            Desc => b.max <= 1 || x.order == Order::Desc || x.sign == Sign::Zero,
        }
    }

    fn new() -> Self {
        Self {
            dims: vec![
                Bounds {
                    min: 0,
                    max: usize::MAX,
                };
                3
            ],
            slots: vec![Facts {
                input_submultiset: true,
                dim: Some(0),
                ..Facts::default()
            }],
            guards: vec![],
            view_checks: None,
        }
    }

    fn dim(&mut self, b: Bounds) -> usize {
        self.dims.push(b);
        self.dims.len() - 1
    }

    fn length(&self, x: Facts) -> Bounds {
        self.dims[x.dim.expect("collection")]
    }

    fn propagate(&mut self, g: &Graph) -> Result<(), String> {
        (0..g.nodes.len()).try_for_each(|i| {
            let step = self.step(g, i);
            if let Some(checks) = &mut self.view_checks {
                if step.is_err() {
                    // Impossible analysis reports only the terminal guard.
                    checks.guard_slots = vec![Some(i + 1)];
                } else {
                    checks.guard_slots.resize(self.guards.len(), Some(i + 1));
                }
            }
            step
        })
    }

    fn step(&mut self, g: &Graph, i: usize) -> Result<(), String> {
        let node = &g.nodes[i];
        let src = node.source;
        let x = self.slots[src];
        let at = |s: String| format!("line {}, %{}: {s}", node.line, i + 1);
        let mut out = Facts::default();
        match node.op {
            Op::Test(_) => return Err("test graphs are not inference inputs".into()),
            Op::SelectRank(_) => {
                let b = self.length(x);
                if b.max == 0 {
                    return Err(at("rank selection on empty input".into()));
                }
                if b.min == 0 {
                    self.guards.push(at(format!("length(%{src}) ≥ 1")));
                }
                out.sign = x.sign;
            }
            Op::Indexed(ref p) if p.is_distance() => {
                out.sign = Sign::Nonnegative;
                if self.length(x).max > 1 {
                    self.guards.push(at(format!(
                        "pair distance of %{src} must stay within 64 bits in an executable"
                    )));
                }
            }
            Op::Stage(_) | Op::Indexed(_) | Op::Abs | Op::Sign => {
                return Err(at("indexed operations require a composite plan".into()));
            }
            Op::Take(k) => {
                let b = self.length(x);
                if let Some(checks) = &mut self.view_checks {
                    checks.takes.push(TakeLength {
                        slot: i + 1,
                        input: src,
                        minimum: k,
                        status: if b.max < k {
                            LengthStatus::Impossible
                        } else if b.min < k {
                            LengthStatus::RuntimeCheck
                        } else {
                            LengthStatus::EstablishedOnReach
                        },
                    });
                }
                if b.max < k {
                    return Err(at(format!(
                        "take {k} needs {k} elements, but %{src} has at most {}",
                        b.max
                    )));
                }
                if b.min < k {
                    let what = if src > 0 && matches!(g.nodes[src - 1].op, Op::KeysByCount { .. }) {
                        "distinct keys"
                    } else {
                        "elements"
                    };
                    self.guards
                        .push(at(format!("length(%{src}) ≥ {k} ({what})")));
                    self.dims[x.dim.unwrap()].min = k;
                    // No operation in this vocabulary increases vector length.
                    self.dims[0].min = self.dims[0].min.max(k);
                }
                out = Facts {
                    positive_selection: if (x.dim == Some(POSITIVE)
                        && x.input_submultiset
                        && x.sign == Sign::Positive)
                        || x.positive_selection == x.order
                    {
                        x.order
                    } else if b.max == k {
                        x.positive_selection
                    } else {
                        Order::Unknown
                    },
                    selection: if self.permutation(x) || x.selection == x.order {
                        x.order
                    } else if b.max == k {
                        x.selection
                    } else {
                        Order::Unknown
                    },
                    dim: Some(self.dim(Bounds::exact(k))),
                    ..x
                };
            }
            Op::Sort => {
                out = Facts {
                    ranked: None,
                    order: Order::Asc,
                    ..x
                }
            }
            Op::Reverse => {
                out = Facts {
                    ranked: None,
                    order: match x.order {
                        Order::Asc => Order::Desc,
                        Order::Desc => Order::Asc,
                        Order::Unknown => Order::Unknown,
                    },
                    ..x
                }
            }
            Op::ToF64 => {
                out.dim = x.dim;
                out.sign = x.sign;
            }
            Op::ToF64 => {
                out.dim = x.dim;
                out.sign = x.sign;
            }
            Op::Positive => {
                out = x;
                out.ranked = None;
                if x.sign != Sign::Positive {
                    out.selection = Order::Unknown;
                    out.positive_selection = Order::Unknown;
                    let max = if x.sign == Sign::Zero {
                        0
                    } else {
                        self.length(x).max
                    };
                    out.dim = Some(if self.permutation(x) {
                        POSITIVE
                    } else {
                        self.dim(Bounds { min: 0, max })
                    });
                }
                out.sign = Sign::Positive;
            }
            Op::Frequencies => {
                out.input_counts = src == 0;
                let b = self.length(x);
                out.dim = if x.unique {
                    x.dim
                } else if self.permutation(x) {
                    let d = &mut self.dims[DISTINCT];
                    d.min = d.min.max(usize::from(b.min > 0));
                    Some(DISTINCT)
                } else {
                    Some(self.dim(Bounds {
                        min: usize::from(b.min > 0),
                        max: b.max,
                    }))
                };
                out.sign = x.sign; // sign of the keys
                out.input_submultiset = x.input_submultiset;
                out.unique = true;
            }
            Op::KeysByCount { descending } => {
                out = x;
                out.ranked = x.input_counts.then_some(descending);
                out.input_counts = false;
            }
            Op::Length => {
                out.length_of = x.dim;
                out.sign = match self.length(x) {
                    Bounds { max: 0, .. } => Sign::Zero,
                    Bounds { min: 0, .. } => Sign::Nonnegative,
                    _ => Sign::Positive,
                };
            }
            Op::Sum | Op::Product => {
                let b = self.length(x);
                let product = matches!(node.op, Op::Product);
                if b.max > 1 && x.sign != Sign::Zero {
                    self.guards.push(at(format!(
                        "{:?} of %{src} must stay within {}",
                        node.op,
                        numeric_range(node.ty)
                    )));
                }
                out.sign = match (product, x.sign) {
                    (true, _) if b.max == 0 => Sign::Positive,
                    (false, _) if b.max == 0 => Sign::Zero,
                    (true, Sign::Zero) if b.min == 0 => Sign::Nonnegative,
                    (false, Sign::Positive) if b.min == 0 => Sign::Nonnegative,
                    (_, s) => s,
                };
            }
            Op::Binary(op, rhs) => {
                let y = self.slots[rhs];
                out.dim = x.dim.or(y.dim);
                if let (Some(a), Some(b)) = (x.dim, y.dim)
                    && a != b
                {
                    let (left, right) = (self.dims[a], self.dims[b]);
                    let common = left.intersect(right);
                    if common.min > common.max {
                        return Err(at(format!(
                            "incompatible lengths: %{} and %{} have disjoint bounds ({}..{} and {}..{})",
                            src, rhs, left.min, left.max, right.min, right.max
                        )));
                    }
                    if !left.fixed() || !right.fixed() {
                        self.guards
                            .push(at(format!("length(%{src}) = length(%{rhs})")));
                    }
                    self.dims[a] = common;
                    self.dims[b] = common;
                }
                let count = out.dim.map_or(Bounds::exact(1), |d| self.dims[d]);
                if op == Binary::Div && count.max > 0 {
                    let safe_length = y
                        .length_of
                        .is_some_and(|d| self.dims[d].min > 0 || Some(d) == out.dim);
                    if !safe_length && y.sign != Sign::Positive {
                        let zero = y.sign == Sign::Zero
                            || y.length_of.is_some_and(|d| self.dims[d].max == 0);
                        if zero && count.min > 0 {
                            return Err(at(format!(
                                "division by zero: %{rhs} is zero and at least one division is required"
                            )));
                        }
                        if let Some(d) = y.length_of
                            && count.min > 0
                        {
                            let vector = g.nodes[rhs - 1].source;
                            self.guards
                                .push(at(format!("length(%{vector}) > 0 (division by length)")));
                            self.dims[d].min = 1;
                        } else {
                            self.guards
                                .push(at(format!("each divisor used from %{rhs} must be nonzero")));
                        }
                    }
                }
                let cancels = src == rhs && op == Binary::Sub;
                let integer_division = op == Binary::Div
                    && [src, rhs]
                        .iter()
                        .all(|&id| matches!(g.ty(id), Ty::Int | Ty::Vector));
                if count.max > 0 && !cancels && !integer_division {
                    self.guards.push(at(format!(
                        "{op:?} must stay within {}",
                        numeric_range(node.ty)
                    )));
                }
                out.sign = if cancels {
                    Sign::Zero
                } else if matches!(node.ty, Ty::Int | Ty::Vector)
                    && matches!(op, Binary::Add | Binary::Mul)
                    && x.sign == Sign::Positive
                    && y.sign == Sign::Positive
                {
                    // Checked integers cannot round a positive result to zero.
                    Sign::Positive
                } else if (src == rhs && op == Binary::Mul)
                    || (op != Binary::Sub && x.sign != Sign::Any && y.sign != Sign::Any)
                {
                    Sign::Nonnegative
                } else {
                    Sign::Any
                };
            }
        }
        for d in [DISTINCT, POSITIVE] {
            self.dims[0].min = self.dims[0].min.max(self.dims[d].min);
            self.dims[d].max = self.dims[d].max.min(self.dims[0].max);
        }
        if self.dims[0].min > self.dims[0].max {
            return Err(at("incompatible requirements on input length".into()));
        }
        self.slots.push(out);
        Ok(())
    }

    fn describe(&self, x: Facts, ty: Ty) -> Vec<String> {
        let mut facts = Vec::new();
        if let Some(d) = x.dim.or(x.length_of) {
            let b = self.dims[d];
            let label = if x.length_of.is_some() {
                "value"
            } else {
                "length"
            };
            if b.fixed() {
                facts.push(format!("{label} = {}", b.min));
            } else {
                if d == 0 {
                    facts.push(format!("{label} = input length"));
                } else {
                    facts.push(format!("{label} ≤ input length"));
                }
                if b.min > 0 {
                    facts.push(format!("{label} ≥ {}", b.min));
                }
                if b.max < usize::MAX {
                    facts.push(format!("{label} ≤ {}", b.max));
                }
            }
            if b.min > 0 && x.dim.is_some() {
                facts.push("nonempty".into());
            }
        }
        if ty == Ty::Counts {
            facts.push("distinct keys in first-seen order".into());
            return facts;
        }
        if x.unique {
            facts.push("distinct".into());
        }
        match x.order {
            Order::Asc => facts.push("nondecreasing".into()),
            Order::Desc => facts.push("nonincreasing".into()),
            Order::Unknown => {}
        }
        let label = if x.dim.is_some() { "elements" } else { "value" };
        if x.length_of.is_none() {
            match x.sign {
                Sign::Zero => facts.push(format!("{label} = 0")),
                Sign::Positive => facts.push(format!("{label} > 0")),
                Sign::Nonnegative => facts.push(format!("{label} ≥ 0")),
                Sign::Any => {}
            }
        }
        if x.input_submultiset && self.length(x).max > 0 {
            facts.push(
                if self.permutation(x) {
                    "permutation of input"
                } else {
                    match x.selection {
                        Order::Asc => "smallest values of input",
                        Order::Desc => "largest values of input",
                        Order::Unknown => match x.positive_selection {
                            Order::Asc => "smallest positive values of input",
                            Order::Desc => "largest positive values of input",
                            Order::Unknown => "submultiset of input",
                        },
                    }
                }
                .into(),
            );
        }
        facts
    }
}

fn numeric_range(ty: Ty) -> &'static str {
    if matches!(ty, Ty::Real | Ty::Reals) {
        "finite f64"
    } else {
        "64 bits in an executable"
    }
}

impl Graph {
    pub fn analyze(&self) -> Analysis {
        self.analyze_with(&mut State::new(), true)
    }

    /// Infer facts without sampling this program.
    pub fn analyze_static(&self) -> Analysis {
        self.analyze_with(&mut State::new(), false)
    }

    pub(crate) fn view_analysis(&self) -> (Analysis, ViewChecks) {
        let mut state = State::new();
        state.view_checks = Some(ViewChecks::default());
        let analysis = self.analyze_with(&mut state, false);
        (analysis, state.view_checks.unwrap())
    }

    fn analyze_with(&self, state: &mut State, search: bool) -> Analysis {
        let mut contracts = self
            .contracts
            .iter()
            .filter(|c| c.output.is_none())
            .map(|c| format!("assumed: {}", c.text))
            .collect::<Vec<_>>();
        contracts.extend(
            self.helper_contracts
                .iter()
                .map(|(name, c)| format!("helper {name}: {}", c.text)),
        );
        if let Err(reason) = state.assume(self).and_then(|()| state.propagate(self)) {
            return Analysis {
                safety: Safety::Impossible,
                guards: vec![reason],
                guarantees: vec![],
                contracts,
                unresolved: 0,
            };
        }
        let mut guarantees = Vec::new();
        for (name, id) in &self.outputs {
            let properties = state.describe(state.slots[*id], self.ty(*id));
            if !properties.is_empty() {
                guarantees.push(format!("{name}: {}", properties.join(", ")));
            }
        }
        let mut pending = Vec::new();
        for c in self.contracts.iter().filter(|c| c.output.is_some()) {
            if state.implies(c) || self.matches_reduction(c) || self.matches_rank(c) {
                contracts.push(format!("inferred on return: {}", c.text));
            } else {
                pending.push(c);
            }
        }
        let unresolved = pending.len();
        if search && unresolved > 0 {
            self.search_promises(pending, &mut contracts);
        } else {
            contracts.extend(
                pending
                    .into_iter()
                    .map(|c| format!("unconfirmed: {}", c.text)),
            );
        }
        Analysis {
            contracts,
            unresolved,
            safety: if state.guards.is_empty() && unresolved == 0 {
                Safety::Safe
            } else {
                Safety::Conditional
            },
            guards: std::mem::take(&mut state.guards),
            guarantees,
        }
    }
}

#[cfg(test)]
mod trial;

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(body: &str) -> Analysis {
        crate::parse(&format!("f(x) ← {body}")).unwrap().analyze()
    }

    #[test]
    fn propagates_properties_and_eliminates_redundant_checks() {
        let report = analyze("x → positive → sort → reverse → take 3 → take 2");
        assert_eq!(report.safety, Safety::Conditional);
        assert_eq!(report.guards.len(), 1);
        assert_eq!(
            report.guarantees,
            [
                "result: length = 2, nonempty, nonincreasing, elements > 0, largest positive values of input"
            ]
        );
        let day = crate::parse(include_str!("../examples/day1.tes"))
            .unwrap()
            .analyze();
        assert_eq!(
            day.guards
                .iter()
                .filter(|s| s.contains("distinct keys"))
                .count(),
            1
        );
        let stats = crate::parse(include_str!("../examples/stats.tes"))
            .unwrap()
            .analyze();
        assert!(stats.guarantees.iter().any(|s| s == "variance: value ≥ 0"));
        assert_eq!(
            stats
                .guards
                .iter()
                .filter(|s| s.contains("division by length"))
                .count(),
            1
        );
    }

    #[test]
    fn distinguishes_zero_work_from_impossible_division() {
        for body in [
            "x → take 2 → take 3",
            "(x → take 2) + (x → take 3)",
            "n ← length(x) sum(x) / (n - n)",
            "sum(x) / length(x → take 0)",
            "(x - x) → positive → take 1",
        ] {
            assert_eq!(analyze(body).safety, Safety::Impossible, "{body}");
        }
        for body in [
            "x / length(x)",
            "(x → take 0) / length(x → take 0)",
            "x - x",
            "x → sort → reverse",
        ] {
            assert_eq!(analyze(body).safety, Safety::Safe, "{body}");
        }
        assert_eq!(analyze("x / (x - x)").safety, Safety::Conditional);
    }
}
