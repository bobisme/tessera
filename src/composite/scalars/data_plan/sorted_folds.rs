//! Repeated integer folds over one unchanged sequence.
//!
//! In `map(x ↦ fold((s, y) ↦ s + cost(x, y), 0, ys), xs)`, x is a known
//! number each time the fold runs. Over sorted ys, every comparison that is
//! linear in y holds on consecutive ranges. On each range the step adds one
//! polynomial in y, so prefix sums of the powers of y give its total.
//!
//! The source loop checks every operation and stops at the first overflow.
//! Its result does not depend on the order of ys unless it overflows, so
//! this path first bounds every intermediate value on every range. If any
//! bound leaves Int, the caller runs the source loop instead.
use super::super::items::Items;
use super::super::{
    Binary, Block, Kind, Plan, Repeat, Repetition, Scalar, ScalarOp, runtime::Unary, sums,
};
use std::collections::BTreeMap;

const DEGREE: usize = 4;
const RANGES: usize = 32;
/// Stop trying a sequence after this many declines in a row.
const ATTEMPTS: usize = 4;
const LIMIT: u128 = i64::MAX as u128;
/// Numbers of a long range that are summed at a time.
const PART: usize = 1 << 16;
/// A longer range is always summed in parts, which needs no memory.
const INDEXED: usize = 1 << 24;

#[derive(Clone, Copy, Debug)]
enum Input {
    Register(usize),
    Capture(usize),
}

#[derive(Debug)]
enum Node {
    Constant(i64),
    Item,
    State,
    Copy(Input),
    Neg(Input),
    Not(Input),
    Binary(Binary, Input, Input),
    /// Lazy arms hold their own nodes. Eager arms were already evaluated.
    Select(Input, [(Vec<(usize, Node)>, Input); 2]),
    Logical(Input, bool, Vec<(usize, Node)>, Input),
}

#[derive(Debug)]
pub(in super::super) struct Kernel {
    nodes: Vec<(usize, Node)>,
    result: Input,
    registers: usize,
    /// Highest power of y the step can add.
    degree: usize,
}

/// Sorted copy of a sequence. Holding it keeps its address from being reused.
pub(in super::super) struct Index {
    source: Items<Scalar>,
    sorted: Vec<i64>,
    /// powers[j][n] is the sum of y^(j+1) over the first n values, mod 2^64.
    powers: Vec<Vec<i64>>,
    registers: Vec<Value>,
    /// Consecutive attempts that needed the source loop.
    declined: usize,
    /// Whether a long range was summed in parts. A second fold over the same
    /// one makes the lists that answer every later one at once.
    parts: bool,
}

pub(in super::super) type Indexes = BTreeMap<usize, Index>;

#[derive(Clone, Copy, Debug)]
struct Number {
    /// Coefficients of 1, y, y^2, ...
    c: [i128; DEGREE + 1],
    degree: usize,
    /// Copies of the fold state in this value.
    state: i128,
    /// Bound on the magnitude of the part without the state.
    bound: u128,
}

#[derive(Clone, Copy, Debug)]
enum Value {
    Number(Number),
    Bool(bool),
}

/// Nodes with their registers, the result, and its degree in y.
type Region = (Vec<(usize, Node)>, Input, usize);

struct Compiler<'a> {
    plan: &'a Plan,
    repeat: &'a Repeat,
    degrees: Vec<usize>,
}

impl Compiler<'_> {
    fn input(&self, slot: usize) -> Option<(Input, usize)> {
        let start = self.repeat.body.steps.start;
        if slot > start {
            let register = slot - start - 1;
            return Some((Input::Register(register), *self.degrees.get(register)?));
        }
        matches!(self.plan.slots[slot], Kind::INT | Kind::I64 | Kind::Bool).then_some((Input::Capture(slot), 0))
    }

    fn block(&mut self, block: &Block) -> Option<Region> {
        let mut nodes = Vec::new();
        for i in self.plan.block_steps(block.steps.clone()) {
            let (node, degree) = self.step(i)?;
            let register = i - self.repeat.body.steps.start;
            self.degrees[register] = degree;
            nodes.push((register, node));
        }
        let (result, degree) = self.input(block.result)?;
        Some((nodes, result, degree))
    }

    fn step(&mut self, i: usize) -> Option<(Node, usize)> {
        let step = &self.plan.steps[i];
        let slot = i + 1;
        if !matches!(self.plan.slots[slot], Kind::INT | Kind::I64 | Kind::Bool) {
            return None;
        }
        Some(match &step.op {
            ScalarOp::LoopInput { .. } if self.repeat.state == Some(slot) => (Node::State, 0),
            ScalarOp::LoopInput { .. } if self.repeat.item == Some(slot) => (Node::Item, 1),
            ScalarOp::Constant(Scalar::Int(n), _) => {
                (Node::Constant(n.word_or_error().ok()?), 0)
            }
            // Only identity ascriptions between exact Int or Bool kinds.
            ScalarOp::Ascribe(..) if self.plan.slots[step.src] == self.plan.slots[slot] => {
                let (a, degree) = self.input(step.src)?;
                (Node::Copy(a), degree)
            }
            ScalarOp::Unary(Unary::Neg) => {
                let (a, degree) = self.input(step.src)?;
                (Node::Neg(a), degree)
            }
            ScalarOp::Unary(Unary::Not) => (Node::Not(self.input(step.src)?.0), 0),
            ScalarOp::Binary(op, rhs) => {
                if !self.plan.slots[step.src].unbounded() || !self.plan.slots[*rhs].unbounded() {
                    return None;
                }
                let ((a, left), (b, right)) = (self.input(step.src)?, self.input(*rhs)?);
                let degree = match op {
                    Binary::Add | Binary::Sub => left.max(right),
                    Binary::Mul => left + right,
                    Binary::Equal
                    | Binary::Unequal
                    | Binary::Less
                    | Binary::LessEqual
                    | Binary::Greater
                    | Binary::GreaterEqual => {
                        if left.max(right) > 1 {
                            return None;
                        }
                        0
                    }
                    _ => return None,
                };
                if degree > DEGREE {
                    return None;
                }
                (Node::Binary(*op, a, b), degree)
            }
            ScalarOp::Select { arms, lazy } => {
                let condition = self.input(step.src)?.0;
                let mut degree = 0;
                let mut arm = |block: &Block| {
                    let (nodes, result, d) = if *lazy {
                        self.block(block)?
                    } else {
                        let (result, d) = self.input(block.result)?;
                        (vec![], result, d)
                    };
                    degree = degree.max(d);
                    Some((nodes, result))
                };
                let arms = [arm(&arms[0])?, arm(&arms[1])?];
                (Node::Select(condition, arms), degree)
            }
            ScalarOp::Logical { rhs, and } => {
                let left = self.input(step.src)?.0;
                let (nodes, result, _) = self.block(rhs)?;
                (Node::Logical(left, *and, nodes, result), 0)
            }
            _ => return None,
        })
    }
}

/// Folds in a repeating callback that read a sequence from outside it.
pub(super) fn recognize(plan: &Plan) -> BTreeMap<usize, Kernel> {
    let mut kernels = BTreeMap::new();
    for step in &plan.steps {
        let body = match &step.op {
            ScalarOp::Map {
                body,
                parallel: false,
                ..
            } => body,
            ScalarOp::Repeat(repeat) => &repeat.body,
            _ => continue,
        };
        for i in body.steps.clone() {
            let fold = &plan.steps[i];
            let ScalarOp::Repeat(repeat) = &fold.op else {
                continue;
            };
            let Some(seed) = repeat.seed else { continue };
            if repeat.kind != Repetition::Fold
                || fold.src > body.steps.start
                || !plan.slots[fold.src].element().is_some_and(|item| item.unbounded())
                || !matches!(plan.slots[fold.src], Kind::Seq(_))
                || !plan.slots[i + 1].unbounded()
                || !plan.slots[seed].unbounded()
                || !plan.slots[repeat.body.result].unbounded()
            {
                continue;
            }
            let mut compiler = Compiler {
                plan,
                repeat,
                degrees: vec![0; repeat.body.steps.len()],
            };
            if let Some((nodes, result, degree)) = compiler.block(&repeat.body) {
                let registers = compiler.degrees.len();
                kernels.insert(
                    i,
                    Kernel {
                        nodes,
                        result,
                        registers,
                        degree,
                    },
                );
            }
        }
    }
    kernels
}

impl Index {
    /// None if an item needs more than one word.
    fn new(source: Items<Scalar>, kernel: &Kernel) -> Option<Self> {
        let mut sorted: Vec<_> = source
            .values()
            .map(|value| match value {
                Scalar::Int(y) => y.word_or_error().ok(),
                _ => unreachable!("checked Int sequence"),
            })
            .collect::<Option<_>>()?;
        sorted.sort_unstable();
        let powers = (1..=kernel.degree as u32)
            .map(|j| {
                let mut total = 0i64;
                std::iter::once(0)
                    .chain(sorted.iter().map(|y| {
                        total = total.wrapping_add(y.wrapping_pow(j));
                        total
                    }))
                    .collect()
            })
            .collect();
        Some(Self {
            source,
            sorted,
            powers,
            registers: vec![Value::Bool(false); kernel.registers],
            declined: 0,
            parts: false,
        })
    }
}

struct Walk<'a> {
    values: &'a [Scalar],
    sorted: &'a [i64],
    registers: &'a mut [Value],
    start: usize,
    /// Shrinks so that every comparison so far agrees on start..end.
    end: usize,
    /// Largest state coefficient and accompanying bound seen.
    state: (u128, u128),
}

impl Number {
    fn constant(n: i64) -> Self {
        let mut c = [0; DEGREE + 1];
        c[0] = n.into();
        Self {
            c,
            degree: 0,
            state: 0,
            bound: n.unsigned_abs().into(),
        }
    }

    fn at(&self, y: i64) -> Option<i128> {
        self.c[1].checked_mul(y.into())?.checked_add(self.c[0])
    }
}

impl Walk<'_> {
    /// None if a captured Int needs more than one word.
    fn get(&self, input: Input) -> Option<Value> {
        Some(match input {
            Input::Register(i) => self.registers[i],
            Input::Capture(slot) => match &self.values[slot] {
                Scalar::Int(n) => Value::Number(Number::constant(n.word_or_error().ok()?)),
                Scalar::Bool(b) => Value::Bool(*b),
                _ => unreachable!("checked fold capture"),
            },
        })
    }

    fn number(&self, input: Input) -> Option<Number> {
        let Value::Number(n) = self.get(input)? else {
            unreachable!("checked Int operand")
        };
        Some(n)
    }

    fn boolean(&self, input: Input) -> Option<bool> {
        let Value::Bool(b) = self.get(input)? else {
            unreachable!("checked Bool operand")
        };
        Some(b)
    }

    /// Tighten a line's bound from its ends, then require it to fit in Int.
    fn bounded(&mut self, mut n: Number) -> Option<Number> {
        while n.degree > 0 && n.c[n.degree] == 0 {
            n.degree -= 1;
        }
        if n.degree <= 1 {
            let (low, high) = (self.sorted[self.start], self.sorted[self.end - 1]);
            let ends = n.at(low)?.unsigned_abs().max(n.at(high)?.unsigned_abs());
            n.bound = n.bound.min(ends);
        }
        if n.bound > LIMIT {
            return None;
        }
        if n.state != 0 {
            self.state.0 = self.state.0.max(n.state.unsigned_abs());
            self.state.1 = self.state.1.max(n.bound);
        }
        Some(n)
    }

    fn arithmetic(&mut self, op: Binary, a: Number, b: Number) -> Option<Number> {
        let mut c = [0i128; DEGREE + 1];
        let (degree, state, bound);
        if matches!(op, Binary::Mul) {
            let scale = |n: Number, by: Number| n.state.checked_mul(by.c[0]);
            state = match (a.state, b.state) {
                (0, 0) => 0,
                (_, 0) if b.degree == 0 => scale(a, b)?,
                (0, _) if a.degree == 0 => scale(b, a)?,
                _ => return None,
            };
            degree = a.degree + b.degree;
            for (i, x) in a.c[..=a.degree].iter().enumerate() {
                for (j, y) in b.c[..=b.degree].iter().enumerate() {
                    c[i + j] = x.checked_mul(*y)?.checked_add(c[i + j])?;
                }
            }
            bound = a.bound.checked_mul(b.bound)?;
        } else {
            let sign = if matches!(op, Binary::Add) { 1 } else { -1 };
            degree = a.degree.max(b.degree);
            for (j, sum) in c[..=degree].iter_mut().enumerate() {
                *sum = a.c[j].checked_add(b.c[j].checked_mul(sign)?)?;
            }
            state = a.state.checked_add(b.state.checked_mul(sign)?)?;
            bound = a.bound.checked_add(b.bound)?;
        }
        self.bounded(Number {
            c,
            degree,
            state,
            bound,
        })
    }

    /// Decide at the first value, then keep the values that agree with it.
    fn compare(&mut self, op: Binary, a: Number, b: Number) -> Option<bool> {
        if a.state != b.state || a.degree.max(b.degree) > 1 {
            return None;
        }
        let slope = a.c[1].checked_sub(b.c[1])?;
        let offset = a.c[0].checked_sub(b.c[0])?;
        let sign = |y: i64| Some(slope.checked_mul(y.into())?.checked_add(offset)?.cmp(&0));
        let test = |order: std::cmp::Ordering| match op {
            Binary::Equal => order.is_eq(),
            Binary::Unequal => order.is_ne(),
            _ => op.test_order(order),
        };
        let range = &self.sorted[self.start..self.end];
        let first = sign(range[0])?;
        let last = sign(range[range.len() - 1])?;
        // The sign is monotone in y. Equal signs at the ends cover the range.
        if first != last {
            // Both ends fit, so every value between them does too.
            let same = range.partition_point(|&y| sign(y).unwrap() == first);
            self.end = self.start + same;
        }
        Some(test(first))
    }

    fn run(&mut self, nodes: &[(usize, Node)]) -> Option<()> {
        for (register, node) in nodes {
            let value = match node {
                Node::Constant(n) => Value::Number(Number::constant(*n)),
                Node::Item => {
                    let mut c = [0; DEGREE + 1];
                    c[1] = 1;
                    let item = Number {
                        c,
                        degree: 1,
                        state: 0,
                        bound: u128::MAX,
                    };
                    Value::Number(self.bounded(item)?)
                }
                Node::State => Value::Number(Number {
                    state: 1,
                    ..Number::constant(0)
                }),
                Node::Copy(a) => self.get(*a)?,
                Node::Neg(a) => {
                    let a = self.number(*a)?;
                    Value::Number(self.arithmetic(Binary::Sub, Number::constant(0), a)?)
                }
                Node::Not(a) => Value::Bool(!self.boolean(*a)?),
                Node::Binary(op, a, b) => {
                    let (a, b) = (self.number(*a)?, self.number(*b)?);
                    if matches!(op, Binary::Add | Binary::Sub | Binary::Mul) {
                        Value::Number(self.arithmetic(*op, a, b)?)
                    } else {
                        Value::Bool(self.compare(*op, a, b)?)
                    }
                }
                Node::Select(condition, arms) => {
                    let (nodes, result) = &arms[usize::from(!self.boolean(*condition)?)];
                    self.run(nodes)?;
                    self.get(*result)?
                }
                Node::Logical(left, and, nodes, result) => {
                    let left = self.boolean(*left)?;
                    if left == *and {
                        self.run(nodes)?;
                        self.get(*result)?
                    } else {
                        Value::Bool(left)
                    }
                }
            };
            self.registers[*register] = value;
        }
        Some(())
    }
}

impl Kernel {
    /// The fold's result, or None if the source loop has to run.
    pub(in super::super) fn evaluate(
        &self,
        site: usize,
        source: &Scalar,
        seed: &Scalar,
        values: &[Scalar],
        indexes: &mut Indexes,
    ) -> Option<i64> {
        let Scalar::Int(seed) = seed else {
            unreachable!("checked Int seed")
        };
        let seed = seed.word_or_error().ok()?;
        let items = sums::snapshot(source);
        if items.len() < 8 {
            return None;
        }
        if items.len() > PART && items.as_range().is_some() {
            let again = (indexes.get(&site)).is_some_and(|index| index.source.same(&items));
            if !again || items.len() > INDEXED {
                return self.sum_parts(site, seed, items, values, indexes);
            }
        }
        let index = match indexes.entry(site) {
            std::collections::btree_map::Entry::Occupied(entry) => {
                let index = entry.into_mut();
                if !index.source.same(&items) || std::mem::take(&mut index.parts) {
                    let declined = if index.source.same(&items) {
                        index.declined
                    } else {
                        0
                    };
                    *index = Index::new(items, self)?;
                    index.declined = declined;
                }
                index
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Index::new(items, self)?)
            }
        };
        if index.declined == ATTEMPTS {
            return None;
        }
        index.declined += 1;
        let total = self.sum(seed, values, index)?;
        index.declined = 0;
        Some(total)
    }

    /// The same for a long range, without a list of its numbers.
    fn sum_parts(
        &self,
        site: usize,
        seed: i64,
        items: Items<Scalar>,
        values: &[Scalar],
        indexes: &mut Indexes,
    ) -> Option<i64> {
        let known = indexes.get(&site).filter(|index| index.source.same(&items));
        let mut declined = known.map_or(0, |index| index.declined);
        let mut total = Some(seed);
        if declined < ATTEMPTS {
            let mut start = 0;
            while let Some(state) = total
                && start < items.len()
            {
                let end = items.len().min(start + PART);
                let part = items.part(start..end).expect("part of the range");
                total = self.sum(state, values, &mut Index::new(part, self)?);
                start = end;
            }
            declined = if total.is_some() { 0 } else { declined + 1 };
        } else {
            total = None;
        }
        let empty = Items::from(Vec::new());
        let index = Index {
            source: items,
            declined,
            parts: true,
            ..Index::new(empty, self)?
        };
        indexes.insert(site, index);
        total
    }

    fn sum(&self, seed: i64, values: &[Scalar], index: &mut Index) -> Option<i64> {
        let mut walk = Walk {
            values,
            sorted: &index.sorted,
            registers: &mut index.registers,
            start: 0,
            end: 0,
            state: (1, 0),
        };
        let mut total = seed;
        // Bounds the state after any number of steps in any order.
        let mut reach = u128::from(seed.unsigned_abs());
        for _ in 0..RANGES {
            walk.end = walk.sorted.len();
            walk.run(&self.nodes)?;
            let added = walk.number(self.result)?;
            if added.state != 1 {
                return None;
            }
            let (start, end) = (walk.start, walk.end);
            let count = (end - start) as u128;
            reach = reach.checked_add(added.bound.checked_mul(count)?)?;
            // Every true total fits in Int, so arithmetic mod 2^64 is exact.
            total = total.wrapping_add((added.c[0] as i64).wrapping_mul((end - start) as i64));
            for (c, prefix) in added.c[1..=added.degree].iter().zip(&index.powers) {
                let sum = prefix[end].wrapping_sub(prefix[start]);
                total = total.wrapping_add((*c as i64).wrapping_mul(sum));
            }
            if end == walk.sorted.len() {
                let (copies, offset) = walk.state;
                let largest = reach.checked_mul(copies)?.checked_add(offset)?;
                #[cfg(test)]
                tests::TAKEN.with(|n| n.set(n.get() + usize::from(largest <= LIMIT)));
                return (largest <= LIMIT).then_some(total);
            }
            walk.start = end;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
    use std::cell::Cell;

    thread_local! {
        /// Folds answered from sorted prefix sums.
        pub(super) static TAKEN: Cell<usize> = const { Cell::new(0) };
    }

    struct Pure;
    impl EffectProvider for Pure {
        fn supports(&self, _: Capability) -> bool {
            false
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            // splitmix64
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) % n
        }

        fn int(&mut self, depth: u32) -> String {
            if depth == 0 || self.below(4) == 0 {
                return match self.below(8) {
                    0..3 => "y".into(),
                    3..5 => "x".into(),
                    5 => "k".into(),
                    6 if self.below(6) == 0 => "s".into(),
                    _ => self.below(5).to_string(),
                };
            }
            let (a, b) = (self.int(depth - 1), self.int(depth - 1));
            match self.below(5) {
                0 => format!("({a} + {b})"),
                1 | 2 => format!("({a} - {b})"),
                3 => format!("({a} × {b})"),
                _ => format!("(if {} then {a} else {b})", self.test(depth - 1)),
            }
        }

        fn test(&mut self, depth: u32) -> String {
            if depth > 0 && self.below(3) == 0 {
                let (a, b) = (self.test(depth - 1), self.test(depth - 1));
                let op = ["∧", "∨"][self.below(2) as usize];
                return format!("(({a}) {op} ({b}))");
            }
            let op = ["<", "≤", ">", "≥", "=", "≠"][self.below(6) as usize];
            format!("{} {op} {}", self.int(depth), self.int(depth))
        }

        fn step(&mut self) -> String {
            let (a, b) = (self.int(2), self.int(2));
            match self.below(5) {
                0 | 1 => format!("s + {a}"),
                2 => format!("{a} + s"),
                3 => format!("if {} then s + {a} else s - {b}", self.test(1)),
                _ => self.int(3),
            }
        }

        fn values(&mut self, scale: u32) -> Vec<i64> {
            let n = [0, 1, 7, 8, 9, 13, 20][self.below(7) as usize];
            (0..n)
                .map(|_| match self.below(12) {
                    0 if scale == 3 => i64::MIN,
                    1 if scale == 3 => i64::MAX,
                    _ => {
                        let width = [5, 1 << 20, 1 << 31, 1 << 62][scale as usize];
                        self.below(2 * width + 1) as i64 - width as i64
                    }
                })
                .collect()
        }
    }

    #[test]
    fn random_folds_keep_results_and_failures() {
        compare(0..600);
    }

    #[test]
    #[ignore = "longer run of the same comparison"]
    fn many_random_folds_keep_results_and_failures() {
        compare(1_000..31_000);
    }

    fn compare(seeds: std::ops::Range<u64>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        let grants = EffectGrants::default();
        let (mut planned, mut failures, mut both, mut sized) = (0, 0, 0, 0);
        TAKEN.with(|n| n.set(0));
        for seed in seeds {
            let mut rng = Rng(seed);
            // An I64 keeps its overflow when Int has none (bn-1rkna).
            let number = ["Int", "I64"][seed as usize % 2];
            let source = format!(
                "main(xs, ys, k) : Seq {number} × Seq {number} × {number} → Seq {number} ←\n  \
                 map(x ↦ fold((s, y) ↦ {}, {}, ys), xs)\n",
                rng.step(),
                ["0", "k", "x"][rng.below(3) as usize]
            );
            std::fs::write(&file, &source).unwrap();
            let linked = Project::load(&file)
                .unwrap()
                .link_entry(Some("main"), false)
                .unwrap();
            let plan = linked.scalar_plan().unwrap();
            planned += usize::from(plan.explain().contains("sorted prefix sums"));
            for round in 0..12 {
                let scale = round % 4;
                let (xs, ys) = (rng.values(scale), rng.values(scale));
                let k = rng.values(scale).first().copied().unwrap_or(3);
                let raw = serde_json::to_string(&(xs, ys, k)).unwrap();
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                let before = TAKEN.with(Cell::get);
                let fast = plan.run(&raw, false, &mut bindings);
                let taken = TAKEN.with(Cell::get) - before;
                let slow = plan.reference(&raw, false, &mut bindings);
                failures += usize::from(slow.is_err());
                sized += usize::from(slow.is_err() && number == "I64");
                both += usize::from(slow.is_err() && taken > 0);
                assert_eq!(format!("{fast:?}"), format!("{slow:?}"), "{source}{raw}");
            }
        }
        let taken = TAKEN.with(Cell::get);
        println!(
            "{planned} planned, {taken} fast folds, {failures} failures, {both} after a fast fold"
        );
        // Guard against passing only because everything fell back.
        assert!(planned > 300 && taken > 10_000 && sized > 250 && both > 8);
    }
}
