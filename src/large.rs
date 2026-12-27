//! Ints beyond 64 bits in the vector graph (bn-1rkna). Its steps compute on
//! words. A step whose result does not fit is computed again here, with exact
//! numbers, and the steps after it go on from there. So a program whose values
//! fit pays nothing, and both ways give the same value or the same failure.
//!
//! An I64 has no larger form: its steps stop as before.
use crate::composite::stages::Stage;
use crate::contract::{Clause, Metric};
use crate::contract_rules::{self as rules, Output, Verdict};
use crate::integer::{self, Integer};
use crate::{ExecutionFailure, FailureClass, Graph, Node, Op, Value, numeric::Binary, testing};
use std::{collections::HashMap, fmt};

/// A value of the vector graph that holds a number beyond 64 bits.
#[derive(Clone, PartialEq)]
pub struct Large(Form);

#[derive(Clone, PartialEq)]
enum Form {
    Int(Integer),
    Vector(Vec<Integer>),
    Counts(Vec<(Integer, usize)>),
}

impl fmt::Display for Large {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Form::Int(x) => write!(f, "{x}"),
            Form::Vector(xs) => write!(f, "{xs:?}"),
            Form::Counts(xs) => write!(f, "{xs:?}"),
        }
    }
}

impl fmt::Debug for Large {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// JSON output holds an Int of at most 64 bits until diff 6 of bn-1rkna. A
/// number would lose digits on the way, and a text would be another type.
impl serde::Serialize for Large {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom(JSON))
    }
}

pub(crate) const JSON: &str = "JSON output takes an Int of at most 64 bits";

/// The JSON of a value, or why it has none.
pub fn json(value: &Value) -> Result<serde_json::Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// The same for a report about a program, which shows a large number as text.
pub(crate) fn shown(value: &Value) -> serde_json::Value {
    json(value).unwrap_or_else(|_| value.to_string().into())
}

impl Large {
    pub(crate) fn len(&self) -> Option<usize> {
        match &self.0 {
            Form::Vector(xs) => Some(xs.len()),
            _ => None,
        }
    }

    /// The type of the value in a trace, for `Int`s.
    pub(crate) fn label(&self) -> String {
        match &self.0 {
            Form::Int(_) => "Int".into(),
            Form::Vector(xs) => format!("Int[{}]", xs.len()),
            Form::Counts(xs) => format!("OrderedCounts[{}]", xs.len()),
        }
    }

    pub(crate) fn entries(&self) -> usize {
        match &self.0 {
            Form::Int(_) => 1,
            Form::Vector(xs) => xs.len(),
            Form::Counts(xs) => xs.len(),
        }
    }

    /// The nearest F64, for messages about how far numbers are apart.
    pub(crate) fn real(&self) -> Option<f64> {
        match &self.0 {
            Form::Int(x) => Some(x.to_f64().unwrap_or(f64::INFINITY * x.sign() as f64)),
            _ => None,
        }
    }

    pub(crate) fn is_int(&self) -> bool {
        matches!(self.0, Form::Int(_))
    }

    /// The items as values of their own.
    pub(crate) fn items(&self) -> Vec<Value> {
        match &self.0 {
            Form::Vector(xs) => xs.iter().cloned().map(Value::from).collect(),
            _ => vec![],
        }
    }

    /// Bytes on the heap, for the cache of previews.
    pub(crate) fn payload(&self) -> usize {
        let digits = |x: &Integer| 8 * x.extra_words();
        match &self.0 {
            Form::Int(x) => digits(x),
            Form::Vector(xs) => size_of_val(xs.as_slice()) + xs.iter().map(digits).sum::<usize>(),
            Form::Counts(xs) => {
                size_of_val(xs.as_slice()) + xs.iter().map(|(x, _)| digits(x)).sum::<usize>()
            }
        }
    }
}

/// A value has one form: words where all numbers fit.
impl From<Integer> for Value {
    fn from(x: Integer) -> Self {
        match x.word_or_error() {
            Ok(word) => Self::Int(word),
            Err(_) => Self::Large(Large(Form::Int(x))),
        }
    }
}

impl From<Vec<Integer>> for Value {
    fn from(xs: Vec<Integer>) -> Self {
        let words: Result<_, _> = xs.iter().map(Integer::word_or_error).collect();
        match words {
            Ok(words) => Self::Vector(words),
            Err(_) => Self::Large(Large(Form::Vector(xs))),
        }
    }
}

fn counts(xs: Vec<(Integer, usize)>) -> Value {
    let words = xs.iter().map(|(x, n)| Ok((x.word_or_error()?, *n)));
    match words.collect::<Result<_, integer::OutsideWord>>() {
        Ok(words) => Value::Counts(words),
        Err(_) => Value::Large(Large(Form::Counts(xs))),
    }
}

fn whole(xs: &[i64]) -> Vec<Integer> {
    xs.iter().map(|&x| x.into()).collect()
}

fn integers(value: &Value) -> Option<Vec<Integer>> {
    match value {
        Value::Vector(xs) => Some(whole(xs)),
        Value::Large(Large(Form::Vector(xs))) => Some(xs.clone()),
        _ => None,
    }
}

fn integer(value: &Value) -> Option<Integer> {
    match value {
        Value::Int(x) => Some((*x).into()),
        Value::Large(Large(Form::Int(x))) => Some(x.clone()),
        _ => None,
    }
}

/// Order two numbers of which at least one is `Large`.
pub(crate) fn order(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (integer(a), integer(b)) {
        (Some(a), Some(b)) => Some(a.cmp(&b)),
        // An F64 above 2^53 is whole, and one below lies before every
        // large number, so its whole part decides.
        (Some(a), None) => match b {
            Value::Real(b) => Some(a.cmp(&Integer::from_f64(*b))),
            _ => None,
        },
        (None, Some(_)) => order(b, a).map(std::cmp::Ordering::reverse),
        (None, None) => None,
    }
}

type Exact<T> = Result<T, String>;

impl Integer {
    pub(crate) fn plus(&self, other: &Self) -> Exact<Self> {
        integer::add(self, other)
    }
    pub(crate) fn minus(&self, other: &Self) -> Exact<Self> {
        integer::subtract(self, other)
    }
    pub(crate) fn times(&self, other: &Self) -> Exact<Self> {
        integer::multiply(self, other)
    }
}

impl rules::Whole for Integer {
    fn plus(&self, other: &Self) -> Option<Self> {
        self.plus(other).ok()
    }
    fn times(&self, other: &Self) -> Option<Self> {
        self.times(other).ok()
    }
}

fn zero() -> Integer {
    0.into()
}

fn total<'a>(xs: impl IntoIterator<Item = &'a Integer>) -> Exact<Integer> {
    xs.into_iter().try_fold(zero(), |sum, x| sum.plus(x))
}

impl Stage {
    fn exact(self, xs: &[Integer]) -> Exact<Vec<Integer>> {
        match self {
            Self::Array(_) => unreachable!("array steps belong to the array evaluator"),
            Self::Lag(k) => {
                let pairs = xs.iter().skip(k).zip(xs);
                pairs.map(|(b, a)| b.minus(a)).collect()
            }
            Self::Window(k) => {
                // One sum moves along, so a wide window costs no more.
                let mut sum = match xs.get(..k) {
                    Some(first) => total(first)?,
                    None => return Ok(vec![]),
                };
                let mut sums = vec![sum.clone()];
                for (old, new) in xs.iter().zip(&xs[k..]) {
                    sum = sum.minus(old)?.plus(new)?;
                    sums.push(sum.clone());
                }
                Ok(sums)
            }
            Self::Row(k) => xs.chunks_exact(k).map(total).collect(),
            Self::Scan => {
                let mut state = zero();
                let mut next = |x| -> Exact<_> {
                    state = state.plus(x)?;
                    Ok(state.clone())
                };
                xs.iter().map(&mut next).collect()
            }
        }
    }
}

impl Graph {
    /// Whether a step has an operand beyond 64 bits.
    pub(crate) fn reads_large(&self, node: &Node, values: &[Value]) -> bool {
        let large = |slot: usize| matches!(values[slot], Value::Large(_));
        match &node.op {
            Op::Binary(_, rhs) => large(node.source) || large(*rhs),
            Op::Test(op) => match op.as_ref() {
                testing::Node::Vector(slots) => slots.iter().any(|&slot| large(slot)),
                // The others take a value of any form.
                _ => false,
            },
            _ => large(node.source),
        }
    }

    /// Whether the numbers of a step stay in 64 bits.
    pub(crate) fn sized_step(&self, node: &Node) -> bool {
        let at = self
            .nodes
            .iter()
            .position(|other| std::ptr::eq(other, node));
        at.is_some_and(|at| self.is_i64(at + 1))
    }

    /// The step on numbers of any size.
    #[cold]
    pub(crate) fn exact_step(
        &self,
        node: &Node,
        values: &[Value],
    ) -> Result<Value, ExecutionFailure> {
        let x = &values[node.source];
        let too_large = |message: String| {
            ExecutionFailure::new(FailureClass::ResourceLimit, node.op.operation(), message)
        };
        let xs = || integers(x).expect("a vector of Ints");
        Ok(match &node.op {
            Op::Stage(stage) => stage.exact(&xs()).map_err(too_large)?.into(),
            Op::Abs => xs()
                .iter()
                .map(Integer::magnitude)
                .collect::<Vec<_>>()
                .into(),
            Op::Sign => Value::Vector(xs().iter().map(Integer::sign).collect()),
            Op::Indexed(program) => program.exact(&xs()).map_err(too_large)?.into(),
            Op::Frequencies => {
                let mut places = HashMap::new();
                let mut found: Vec<(Integer, usize)> = vec![];
                for key in xs() {
                    let at = *places.entry(key.clone()).or_insert_with(|| {
                        found.push((key, 0));
                        found.len() - 1
                    });
                    found[at].1 += 1;
                }
                counts(found)
            }
            Op::KeysByCount { descending } => {
                let mut ranked = match x {
                    Value::Large(Large(Form::Counts(rows))) => rows.clone(),
                    _ => unreachable!("counts with a large key"),
                };
                ranked.sort_by(|a, b| match descending {
                    true => b.1.cmp(&a.1),
                    false => a.1.cmp(&b.1),
                });
                let keys: Vec<_> = ranked.into_iter().map(|(key, _)| key).collect();
                keys.into()
            }
            Op::Take(n) => {
                let xs = xs();
                let part = xs.get(..*n).ok_or_else(|| Op::take_failure(*n, xs.len()))?;
                part.to_vec().into()
            }
            Op::SelectRank(rank) => match rank.index(xs().len()) {
                Some(at) => {
                    let mut sorted = xs();
                    sorted.sort();
                    sorted.swap_remove(at).into()
                }
                None => return Op::select_rank(*rank, &[], false),
            },
            Op::Product => {
                let start: Integer = 1.into();
                let product = xs().iter().try_fold(start, |all, x| all.times(x));
                product.map_err(too_large)?.into()
            }
            Op::Sum => total(&xs()).map_err(too_large)?.into(),
            Op::Length => Value::Int(xs().len() as i64),
            Op::Reverse => xs().into_iter().rev().collect::<Vec<_>>().into(),
            Op::Positive => {
                let found = xs().into_iter().filter(|x| x.sign() > 0);
                found.collect::<Vec<_>>().into()
            }
            Op::Sort => {
                let mut sorted = xs();
                sorted.sort();
                sorted.into()
            }
            Op::ToF64 => {
                let real = |x: &Integer| {
                    let near = x.to_f64();
                    near.ok_or_else(|| node.op.arithmetic_failure(integer::ABOVE_F64))
                };
                match integer(x) {
                    Some(x) => Value::Real(real(&x)?),
                    None => Value::Reals(xs().iter().map(real).collect::<Result<_, _>>()?),
                }
            }
            Op::Binary(op, rhs) => op.exact(x, &values[*rhs])?,
            Op::Test(op) => match op.as_ref() {
                testing::Node::Vector(slots) => {
                    if slots.iter().any(|&at| matches!(values[at], Value::Real(_))) {
                        return Err(node.op.arithmetic_failure(NOT_EXACT));
                    }
                    let item = |&at: &usize| integer(&values[at]).expect("a number");
                    slots.iter().map(item).collect::<Vec<_>>().into()
                }
                _ => unreachable!("takes every value"),
            },
        })
    }
}

const NOT_EXACT: &str = "no F64 is exactly this Int; write toF64 for the nearest one";

impl Binary {
    fn exact(self, a: &Value, b: &Value) -> Result<Value, ExecutionFailure> {
        let fail = |class, message: String| ExecutionFailure::new(class, self.operation(), message);
        let arithmetic = |message: String| fail(FailureClass::Arithmetic, message);
        let len = match (a.len(), b.len()) {
            (Some(m), Some(n)) if m != n => return Err(self.unequal(m, n)),
            (m, n) => m.or(n),
        };
        if matches!(a, Value::Real(_) | Value::Reals(_))
            || matches!(b, Value::Real(_) | Value::Reals(_))
        {
            // The type check allows an Int here only if an F64 holds it.
            return Err(arithmetic(NOT_EXACT.into()));
        }
        // One number stands for every item.
        let side = |value: &Value| match integer(value) {
            Some(x) => vec![x],
            None => integers(value).expect("numbers"),
        };
        let (left, right) = (side(a), side(b));
        let pair = |at: usize| {
            let item = |xs: &[Integer], value: &Value| match value.len() {
                Some(_) => xs[at].clone(),
                None => xs[0].clone(),
            };
            (item(&left, a), item(&right, b))
        };
        if self == Self::Div {
            let quotient = |at| {
                let (x, y) = pair(at);
                if y == zero() {
                    return Err(arithmetic(format!("division by zero at index {at}")));
                }
                integer::ratio(&x, &y).ok_or_else(|| arithmetic("non-finite F64 result".into()))
            };
            return Ok(match len {
                None => Value::Real(quotient(0)?),
                Some(n) => Value::Reals((0..n).map(quotient).collect::<Result<_, _>>()?),
            });
        }
        let exact = |at| {
            let (x, y) = pair(at);
            match self {
                Self::Add => x.plus(&y),
                Self::Sub => x.minus(&y),
                _ => x.times(&y),
            }
            .map_err(|message| fail(FailureClass::ResourceLimit, message))
        };
        Ok(match len {
            None => exact(0)?.into(),
            Some(n) => (0..n).map(exact).collect::<Result<Vec<_>, _>>()?.into(),
        })
    }
}

impl Metric {
    /// The declared formula, with exact sums. None if it has no value, such as
    /// the mean of nothing.
    fn exact(self, xs: &[i64]) -> Option<Value> {
        let whole = whole(xs);
        let n: Integer = (xs.len() as i64).into();
        let energy = || {
            let squares = whole.iter().map(|x| x.times(x));
            squares
                .collect::<Exact<Vec<_>>>()
                .and_then(|all| total(&all))
        };
        Some(match self {
            Self::Count => Value::from(n),
            Self::Sum => total(&whole).ok()?.into(),
            Self::Product => {
                let start: Integer = 1.into();
                let product = whole.iter().try_fold(start, |all, x| all.times(x));
                product.ok()?.into()
            }
            Self::Energy => energy().ok()?.into(),
            Self::Distance => {
                // n × ∑x² - (∑x)², twice, as every pair is counted twice.
                let sum = total(&whole).ok()?;
                let pairs = n.times(&energy().ok()?).ok()?;
                let half = pairs.minus(&sum.times(&sum).ok()?).ok()?;
                half.plus(&half).ok()?.into()
            }
            Self::Mean | Self::Variance if !xs.is_empty() => {
                let mean = integer::ratio(&total(&whole).ok()?, &n)?;
                self.around(xs, mean)?
            }
            _ => return None,
        })
    }
}

impl Clause {
    /// A promise about numbers of which one is large, or whose formula has a
    /// large step.
    pub(crate) fn exact_postcondition(
        &self,
        input: &Value,
        value: &Value,
    ) -> Option<ExecutionFailure> {
        use crate::contract::Predicate::{Rank, Reduction};
        let unmet = || Some(self.unmet(value));
        if let (Reduction(metric), Value::Vector(xs)) = (self.predicate, input) {
            return match metric.exact(xs) {
                None => Some(self.evaluation_failure(metric.tag())),
                Some(Value::Real(expected)) => match value {
                    Value::Real(found) if found.to_bits() == expected.to_bits() => None,
                    _ => unmet(),
                },
                Some(expected) if expected == *value => None,
                Some(_) => unmet(),
            };
        }
        let xs = integers(input).unwrap_or_default();
        if let (Rank(rank), Some(y)) = (self.predicate, integer(value)) {
            return if rank.accepts(&xs, &y) { None } else { unmet() };
        }
        let rule = self.predicate.rule()?;
        let (one, many) = (integer(value), integers(value));
        let output = match (&one, &many) {
            (Some(x), _) => Output::Int(x.clone()),
            (None, Some(xs)) => Output::Vector(xs),
            (None, None) => return unmet(),
        };
        match rules::ensures(rule, &xs, output) {
            Verdict::Holds => None,
            Verdict::Unevaluable => {
                Some(self.evaluation_failure(rule.metric().unwrap_or("ensures")))
            }
            Verdict::Fails(None) => unmet(),
            Verdict::Fails(Some((unit, observed, permitted))) => {
                Some(self.unmet(value).with_counts(unit, observed, permitted))
            }
        }
    }

    /// A requirement on numbers of which one is large.
    pub(crate) fn exact_precondition(&self, input: &Large) -> Option<ExecutionFailure> {
        let Form::Vector(xs) = &input.0 else {
            unreachable!("checked vector contract")
        };
        self.required(rules::requires(self.predicate.rule()?, xs)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str, xs: &[i64]) -> Result<String, ExecutionFailure> {
        let graph = crate::parse(source).unwrap();
        let output = graph.run_with_failure(xs.to_vec(), false, ToString::to_string)?;
        Ok(output.to_string())
    }

    #[test]
    fn a_large_step_does_not_stop_a_program() {
        const MAX: i64 = i64::MAX;
        for (body, xs, expected) in [
            ("sum(xs)", &[MAX, 1, -1][..], "9223372036854775807"),
            ("sum(xs)", &[MAX, 1], "9223372036854775808"),
            ("xs → product", &[MAX, MAX, 0], "0"),
            (
                "xs → sort → reverse → take 1",
                &[1, MAX],
                "[9223372036854775807]",
            ),
            (
                "xs × xs",
                &[MAX, 2],
                "[85070591730234615847396907784232501249, 4]",
            ),
            (
                "sum(xs) ÷ length(xs)",
                &[MAX, MAX, MAX, MAX],
                "9223372036854776000",
            ),
        ] {
            let found = run(&format!("main(xs) ← {body}"), xs).unwrap();
            assert_eq!(found, format!("⟨result: {expected}⟩"), "{body}");
        }
    }

    #[test]
    fn a_later_failure_is_the_one_to_report() {
        let source = "main(xs) ←\n  n ← length(xs) - length(xs)\n  sum(xs) ÷ n";
        let failure = run(source, &[i64::MAX, 1]).unwrap_err();
        assert_eq!(failure.class, FailureClass::Arithmetic);
        assert!(failure.message.contains("division by zero"), "{failure}");
    }

    #[test]
    fn too_large_is_a_limit() {
        // Each line doubles the digits, up to 62 × 2^19 bits.
        let lines: String = (0..19)
            .map(|n| format!("  x{} ← x{n} × x{n}\n", n + 1))
            .collect();
        let source = format!("main(xs) ←\n  x0 ← xs\n{lines}  sum(x19)");
        let failure = run(&source, &[1 << 62]).unwrap_err();
        assert_eq!(failure.class, FailureClass::ResourceLimit);
        assert!(failure.message.contains(integer::TOO_LARGE), "{failure}");
    }
}
