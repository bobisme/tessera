// structured conflict at src/types.rs
// base blob: fbdd7db604de6eb4063361fe2c114f8da4c1ee6c
// side epoch blob: dbb3deca3cd8a09c4d701287e232ea46c145dc53
// side wide-native blob: a735ba5b8b0af091434c0aa4bf2d4134d5566da9

//! Refine the same SSA slots used by the reference and native evaluators.
//! Shapes describe successful results. Unresolved obligations stay dynamic.
use super::*;
use crate::products::Layout;
use crate::symbols::{Extents, Term};
use composite::evaluator::{Evaluator, Refusal};
use composite::stages::Stage;
use std::{collections::BTreeSet, fmt::Write};

#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Input {
    pub len: Option<usize>,
    pub range: Option<(i64, i64)>,
    /// Whether the elements are I64 instead of Int.
    pub sized: bool,
}
pub(crate) fn interval(el: &str) -> Option<(i64, i64)> {
    let (lo, hi) = el
        .strip_prefix("Int[")?
        .strip_suffix(']')?
        .split_once("..")?;
    let (lo, hi) = (source::signed_int(lo).ok()?, source::signed_int(hi).ok()?);
    (lo <= hi).then_some((lo, hi))
}
impl Input {
    /// The length that the signature gives, or the only name that it can have.
    pub fn axis(self) -> String {
        self.len.map_or_else(|| "n".into(), |len| len.to_string())
    }

    pub fn element(self) -> String {
        match self.range {
            None if self.sized => "I64".into(),
            None => "Int".into(),
            Some((lo, hi)) => format!("Int[{lo}..{hi}]"),
        }
    }
    pub fn check(self, xs: &[i64]) -> Result<(), String> {
        self.check_failure(xs).map_err(|e| e.to_string())
    }

    pub fn check_failure(self, xs: &[i64]) -> Result<(), ExecutionFailure> {
        if let Some(n) = self.len
            && xs.len() != n
        {
            return Err(ExecutionFailure::new(
                FailureClass::Precondition,
                "input",
                format!("expected length {n}, got {}", xs.len()),
            )
            .with_counts("elements", xs.len(), n));
        }
        if let Some((lo, hi)) = self.range
            && xs.iter().any(|x| !(lo..=hi).contains(x))
        {
            return Err(ExecutionFailure::new(
                FailureClass::Precondition,
                "input",
                format!("expected {} elements in {lo}..{hi}", self.element()),
            ));
        }
        Ok(())
    }
    pub fn guard(self) -> String {
        let mut guard = String::new();
        if let Some(n) = self.len {
            write!(guard, "if xs.len()!={n}{{return None}}").unwrap();
        }
        if let Some((lo, hi)) = self.range {
            write!(
                guard,
                "if xs.iter().any(|&v|!({lo}i64..={hi}i64).contains(&v)){{return None}}"
            )
            .unwrap();
        }
        guard
    }
}

pub(crate) fn signature(source: &str) -> Option<(usize, &str, &str)> {
    let (i, line) = source
        .lines()
        .enumerate()
        .find(|(_, s)| !s.trim().is_empty())?;
    if line.contains('←') {
        return None;
    }
    let (name, ty) = line.split_once(':')?;
    Some((i + 1, name.trim(), ty.trim()))
}

impl Graph {
    /// Whether arithmetic in a slot is on I64 and so must stop beyond 64 bits.
    /// A length is an Int, also beside I64 numbers, and always fits. Arithmetic
    /// on lengths is on I64 where its result is used as one.
    pub(crate) fn is_i64(&self, slot: usize) -> bool {
        self.i64_slots.get(slot).copied().unwrap_or(false)
    }

    /// Record the slots of I64, given the declared result. No later step sees
    /// the signature: the linker leaves out that of a `Vec Int n`.
    pub(crate) fn state_numbers(&mut self, input: Input, result: &str) -> Result<(), String> {
        let mut report = infer(self, input)?;
        let slots = &report.slots;
        let expected = products::parse_type(result)?;
        let mut sized: Vec<_> = slots.iter().map(|s| s.number == Number::I64).collect();
        let layout = self.result_layout();
        layout.matches(&expected, &mut |id, ty| {
            sized[*id] |= *ty == "I64";
            true
        });
        for (at, node) in self.nodes.iter().enumerate().rev() {
            match node.op {
                Op::Length => sized[at + 1] = false,
                Op::Binary(Binary::Add | Binary::Sub | Binary::Mul, rhs)
                    if sized[at + 1] && matches!(node.ty, Ty::Int | Ty::Vector) =>
                {
                    for id in [node.source, rhs] {
                        sized[id] |= slots[id].number == Number::Length;
                    }
                }
                _ => {}
            }
        }
        // As for single values, one number cannot be both an Int and an I64.
        let one_type = layout.matches(&expected, &mut |id, ty| *ty != "Int" || !sized[*id]);
        self.i64_slots = sized;
        if !one_type {
            report.state(self);
            let inferred = report.result(self);
            return Err(format!(
                "expected {result}, inferred {inferred}; write toInt(…) around the Int"
            ));
        }
        Ok(())
    }

    /// Record the slots of I64 in a test, whose graph has no declared type:
    /// everything computed from these inputs, except lengths.
    pub(crate) fn state_i64_inputs(&mut self, inputs: &[usize]) {
        let mut sized = vec![inputs.contains(&0)];
        for (at, node) in self.nodes.iter().enumerate() {
            let from = match &node.op {
                Op::Length => false,
                Op::Test(op) => match op.as_ref() {
                    testing::Node::Vector(slots) => slots.iter().any(|&slot| sized[slot]),
                    _ => false,
                },
                Op::Binary(_, rhs) => sized[node.source] || sized[*rhs],
                _ => sized[node.source],
            };
            let whole = matches!(node.ty, Ty::Vector | Ty::Int | Ty::Counts);
            sized.push(whole && from || inputs.contains(&(at + 1)));
        }
        self.i64_slots = sized;
    }
}

/// Whether the input of a program is a Vec I64.
pub fn sized_vector(source: &str) -> bool {
    parse(source).is_ok_and(|(_, input)| input.sized)
}

/// Workaround until bn-b3m90: only the scalar evaluator has U8. The other two
/// widen arithmetic on bounded items to Int, which would be wrong for U8.
pub(crate) const NO_U8: &str = "this array operation does not take U8 yet; give the items the type Int[0..255]";

pub(crate) fn parse(source: &str) -> Result<(Graph, Input), Refusal> {
    parse_calls(source, None)
}
pub(crate) fn parse_calls(
    source: &str,
    calls: Option<&mut Vec<parser::ModuleCall>>,
) -> Result<(Graph, Input), Refusal> {
    let source = &source::strip(&crate::modules::production_source(source))?;
    let Some((line, name, ty)) = signature(source) else {
        let graph = parser::lower(source, true, calls)?;
        check_conversions(&graph, Input::default())?;
        return Ok((graph, Input::default()));
    };
    let body = source.lines().skip(line).collect::<Vec<_>>().join("\n");
    let entry = body
        .lines()
        .rev()
        .find(|s| s.starts_with(source::name_start) && s.contains('←'))
        .and_then(|s| s.split(['(', '←']).next())
        .map(str::trim);
    if entry != Some(name) {
        return Err(format!("line {line}: signature must name the entry function").into());
    }
    let (arg, result) = ty
        .split_once('→')
        .ok_or_else(|| {
            format!("line {line}: expected input → output")
        })?;
    let parts = arg.split_whitespace().collect::<Vec<_>>();
    let ["Vec", elem, dim] = parts.as_slice() else {
        return Err("expected Vec ELEMENT LENGTH".into());
    };
    if *elem == "U8" {
        return Err(Refusal::missing(NO_U8));
    }
    let input = Input {
        sized: *elem == "I64",
        range: if matches!(*elem, "Int" | "I64") {
            None
        } else {
            Some(interval(elem).ok_or("expected Int, I64, U8 or Int[lo..hi] with lo ≤ hi")?)
        },
        len: match *dim {
            "n" => None,
            n => Some(
                source::natural(n).map_err(|_| Refusal::missing("expected n or a fixed length"))?,
            ),
        },
    };
    let mut graph = parser::lower(&format!("{}{body}", "\n".repeat(line)), true, calls)?;
    graph.set_source_spans(source);
    check_conversions(&graph, input)?;
    let report = infer(&graph, input)?;
    report
        .check(&graph, result.trim())
        .map_err(|e| format!("line {line}: {e}"))?;
    graph
        .state_numbers(input, result.trim())
        .map_err(|e| format!("line {line}: {e}"))?;
    Ok((graph, input))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Dim {
    Fixed(usize),
    Expr(String),
}
impl fmt::Display for Dim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(n) => write!(f, "{n}"),
            Self::Expr(s) => f.write_str(s),
        }
    }
}
impl Dim {
    fn stage(&self, s: Stage) -> Self {
        match (self, s) {
            (_, Stage::Array(_)) => unreachable!("separate array shape plan"),
            (_, Stage::Scan) => self.clone(),
            (Self::Fixed(n), Stage::Row(k)) => Self::Fixed(n / k),
            (_, Stage::Row(1)) => self.clone(),
            (_, Stage::Row(k)) => Self::Expr(format!("floor({self}/{k})")),
            (_, Stage::Window(k)) => self.stage(Stage::Lag(k - 1)),
            (_, Stage::Lag(0)) => self.clone(),
            (Self::Fixed(n), Stage::Lag(k)) => Self::Fixed(n.saturating_sub(k)),
            (_, Stage::Lag(k)) => Self::Expr(format!("max({self}-{k},0)")),
        }
    }
}

#[derive(Clone)]
struct Slot {
    ty: Ty,
    size: Option<Dim>,
    range: Option<(i64, i64)>,
    number: Number,
}
/// Which whole numbers a slot holds.
#[derive(Clone, Copy, PartialEq)]
enum Number {
    Int,
    I64,
    /// An Int made of lengths, which can stand for an I64.
    Length,
}
impl Slot {
    fn whole(&self) -> &'static str {
        if self.number == Number::I64 { "I64" } else { "Int" }
    }

    fn label(&self) -> String {
        match self.ty {
            Ty::Vector | Ty::Reals => format!(
                "Vec {} {}",
                if self.ty == Ty::Vector { self.whole() } else { "F64" },
                self.size.as_ref().unwrap()
            ),
            Ty::Int => self.whole().into(),
            _ => format!("{:?}", self.ty),
        }
    }
    fn accepts(&self, expected: &str) -> bool {
        let parts = expected.split_whitespace().collect::<Vec<_>>();
        match parts.as_slice() {
            ["Vec", el, d] if matches!(self.ty, Ty::Vector | Ty::Reals) => {
                let elem = match *el {
                    "Int" | "I64" => self.ty == Ty::Vector && self.whole() == *el,
                    "F64" => self.ty == Ty::Reals,
                    _ => {
                        self.ty == Ty::Vector
                            && self.number != Number::I64
                            && self
                                .range
                                .zip(interval(el))
                                .is_some_and(|((a, b), (lo, hi))| a >= lo && b <= hi)
                    }
                };
                elem && (*d == "_" || *d == self.size.as_ref().unwrap().to_string())
            }
            ["I64"] if self.ty == Ty::Int => self.number != Number::Int,
            [el] if self.ty == Ty::Int && self.number != Number::I64 && *el != "Int" => self
                .range
                .zip(interval(el))
                .is_some_and(|((a, b), (lo, hi))| a >= lo && b <= hi),
            _ => expected == self.label(),
        }
    }
}
struct Report {
    slots: Vec<Slot>,
    checks: Vec<String>,
}
impl Report {
    fn state(&mut self, g: &Graph) {
        for (id, slot) in self.slots.iter_mut().enumerate() {
            if g.is_i64(id) {
                slot.number = Number::I64;
            }
        }
    }

    fn result(&self, g: &Graph) -> String {
        g.result_layout().label(&|id| self.slots[*id].label())
    }

    fn accepts_dims(
        &self,
        actual: &Layout<usize>,
        expected: &Layout<&str>,
        mut dims: Option<(&mut Extents<Dim, ()>, bool)>,
    ) -> bool {
        actual.matches(expected, &mut |slot, ty| {
            let actual = &self.slots[*slot];
            if let Some((dims, bind)) = &mut dims
                && let [kind @ "Vec", el, name] =
                    ty.split_whitespace().collect::<Vec<_>>().as_slice()
                && crate::source::identifier(name)
                && let Some(dim) = &actual.size
                && actual.accepts(&format!("{kind} {el} _"))
            {
                if let Some((expected, ())) = dims.extent(name) {
                    return expected == dim;
                }
                if *bind {
                    dims.bind(name, Term::Nat(dim.clone()), ());
                }
                return *bind;
            }
            actual.accepts(ty)
        })
    }

    fn check(&self, g: &Graph, expected: &str) -> Result<(), String> {
        if self.accepts_dims(&g.result_layout(), &products::parse_type(expected)?, None) {
            Ok(())
        } else {
            let inferred = self.result(g);
            let note = match (expected, inferred.as_str()) {
                ("Int", "I64") => "; write toInt(…) around the result",
                ("I64", "Int") => "; write toI64(…) around the result",
                _ => "",
            };
            Err(format!("expected {expected}, inferred {inferred}{note}"))
        }
    }
}

pub(crate) fn check_vector_result(g: &Graph, expected: &str) -> Result<(), String> {
    infer(g, Input::default())?.check(g, expected)
}

/// Each wildcard here denotes a fresh length for this particular call.
pub(crate) struct ModuleSignature {
    pub origin: String,
    pub input: String,
    pub result: Option<String>,
}

pub(crate) fn check_module_inputs(
    g: &Graph,
    input: Input,
    calls: &[parser::ModuleCall],
    expected: &std::collections::BTreeMap<&str, ModuleSignature>,
) -> Result<(), String> {
    let report = infer(g, input)?;
    for parser::ModuleCall {
        name,
        input: actual,
        output,
        line,
        ..
    } in calls
    {
        if let Some(ModuleSignature {
            origin,
            input,
            result,
        }) = expected.get(name.as_str())
        {
            let mut dims = Extents::default();
            let label = |id: &usize| report.slots[*id].label();
            if !report.accepts_dims(
                actual,
                &products::parse_type(input)?,
                Some((&mut dims, true)),
            ) {
                return Err(format!(
                    "line {line}: {origin} expects {input}, inferred {}",
                    actual.label(&label)
                ));
            }
            if let Some(result) = result
                && !report.accepts_dims(
                    output,
                    &products::parse_type(result)?,
                    Some((&mut dims, false)),
                )
            {
                return Err(format!(
                    "line {line}: {origin} declares result {result}, inferred {}",
                    output.label(&label)
                ));
            }
        }
    }
    Ok(())
}

<<<<<<< epoch (current)
/// Refuse arithmetic that would round an Int to an F64. `÷` of two integers
/// rounds only the quotient. The scalar evaluator has the same rule in
/// `scalars::exact` (bn-264m9).
pub(crate) fn check_conversions(g: &Graph, input: Input) -> Result<(), String> {
    const EXACT: i64 = 1 << 53;
    let whole = |id: usize| matches!(g.ty(id), Ty::Int | Ty::Vector);
    let mixed = |node: &crate::Node| match node.op {
        Op::Binary(op, rhs) if whole(rhs) != whole(node.source) => Some((op, rhs)),
        _ => None,
    };
    if g.nodes.iter().all(|node| mixed(node).is_none()) {
        return Ok(());
    }
    // Without a signature there are no bounds, and other errors come later.
    let known = infer(g, input).map(|report| report.slots).unwrap_or_default();
    let small = |id: usize| {
        // An array in memory has less than 2^48 items.
        let length = id > 0 && g.nodes[id - 1].op == Op::Length;
        let range = known.get(id).and_then(|slot| slot.range);
        length || range.is_some_and(|(low, high)| -EXACT <= low && high <= EXACT)
    };
    let mut errors: Vec<String> = vec![];
    for node in &g.nodes {
        let Some((op, rhs)) = mixed(node) else {
            continue;
        };
        let (int, other) = if whole(rhs) { (rhs, node.source) } else { (node.source, rhs) };
        if small(int) {
            continue;
        }
        let name = g.names.iter().find(|(_, _, id)| *id == int);
        let value = match name {
            Some((name, ..)) => name.as_str(),
            None if int > 0 && g.nodes[int - 1].op == Op::Sum => "sum(…)",
            None => "…",
        };
        let fix = match g.ty(int) {
            Ty::Vector => format!("map(toF64, {value})"),
            _ => format!("toF64({value})"),
        };
        // As the report prints it: an I64 is not an Int.
        let kind = known.get(int).map_or("Int", Slot::whole);
        let shown = |id| match g.ty(id) {
            Ty::Vector => format!("Vec {kind}"),
            Ty::Int => kind.into(),
            Ty::Reals => "Vec F64".into(),
            _ => "F64".into(),
        };
        let error = format!(
            "line {}: {} cannot mix {} and {}, since an F64 cannot hold every whole number above 2^53, and an {kind} can be larger; write {fix}{}",
            node.line,
            op.operation(),
            shown(int),
            shown(other),
            parser::call_note(&node.call_lines, node.line),
        );
        if !errors.contains(&error) {
            errors.push(error);
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

||||||| base
=======
/// Refuse arithmetic that would round an Int to an F64. `÷` of two integers
/// rounds only the quotient. The scalar evaluator has the same rule in
/// `scalars::exact` (bn-264m9).
pub(crate) fn check_conversions(g: &Graph, input: Input) -> Result<(), String> {
    const EXACT: i64 = 1 << 53;
    let whole = |id: usize| matches!(g.ty(id), Ty::Int | Ty::Vector);
    let mixed = |node: &crate::Node| match node.op {
        Op::Binary(op, rhs) if whole(rhs) != whole(node.source) => Some((op, rhs)),
        _ => None,
    };
    if g.nodes.iter().all(|node| mixed(node).is_none()) {
        return Ok(());
    }
    // Without a signature there are no bounds, and other errors come later.
    let known = infer(g, input).map(|report| report.slots).unwrap_or_default();
    let small = |id: usize| {
        // An array in memory has less than 2^48 items.
        let length = id > 0 && g.nodes[id - 1].op == Op::Length;
        let range = known.get(id).and_then(|slot| slot.range);
        length || range.is_some_and(|(low, high)| -EXACT <= low && high <= EXACT)
    };
    let mut errors: Vec<String> = vec![];
    for node in &g.nodes {
        let Some((op, rhs)) = mixed(node) else {
            continue;
        };
        let (int, other) = if whole(rhs) { (rhs, node.source) } else { (node.source, rhs) };
        if small(int) {
            continue;
        }
        let name = g.names.iter().find(|(_, _, id)| *id == int);
        let value = match name {
            Some((name, ..)) => name.as_str(),
            None if int > 0 && g.nodes[int - 1].op == Op::Sum => "sum(…)",
            None => "…",
        };
        let fix = match g.ty(int) {
            Ty::Vector => format!("map(toF64, {value})"),
            _ => format!("toF64({value})"),
        };
        let shown = |id| match g.ty(id) {
            Ty::Vector => "Vec Int",
            Ty::Int => "Int",
            Ty::Reals => "Vec F64",
            _ => "F64",
        };
        let error = format!(
            "line {}: {} cannot mix {} and {}, since an F64 cannot hold every whole number above 2^53, and an Int can be larger; write {fix}{}",
            node.line,
            op.operation(),
            shown(int),
            shown(other),
            parser::call_note(&node.call_lines, node.line),
        );
        if !errors.contains(&error) {
            errors.push(error);
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

>>>>>>> wide-native (workspace changes)
fn infer(g: &Graph, input: Input) -> Result<Report, String> {
    let mut slots = vec![Slot {
        ty: Ty::Vector,
        size: Some(input.len.map_or_else(|| Dim::Expr("n".into()), Dim::Fixed)),
        range: input.range,
        number: if input.sized { Number::I64 } else { Number::Int },
    }];
    let mut checks = vec![];
    for (i, node) in g.nodes.iter().enumerate() {
        let id = i + 1;
        let a = node.source;
        let x = &slots[a];
        let mut size = x.size.clone();
        let mut range = x.range;
        let mut require = |s: String| checks.push(format!("%{id}: {s}"));
        match node.op {
            Op::Test(_) => return Err("test graphs are not production type inputs".into()),
            Op::Stage(s) => {
                size = Some(size.unwrap().stage(s));
                let (lo, hi) = range.unwrap_or((i64::MIN, i64::MAX));
                let (lo, hi) = (lo as i128, hi as i128);
                let bounds = match s {
                    Stage::Array(_) => return Err("array operation requires its shape plan".into()),
                    Stage::Lag(_) => (lo - hi, hi - lo),
                    Stage::Window(k) | Stage::Row(k) => (lo * k as i128, hi * k as i128),
                    Stage::Scan => {
                        let n = input.len.unwrap_or(usize::MAX) as i128;
                        (lo.min(0) * n, hi.max(0) * n)
                    }
                };
                range = match (i64::try_from(bounds.0), i64::try_from(bounds.1)) {
                    // One element of an Int without bounds has none either.
                    (Ok(i64::MIN), Ok(i64::MAX)) if range.is_none() => None,
                    (Ok(l), Ok(h)) => Some((l, h)),
                    _ => {
                        require("checked integer arithmetic".into());
                        None
                    }
                };
            }
            Op::Positive => {
                if !range.is_some_and(|(lo, _)| lo > 0) {
                    size = Some(
                        if range.is_some_and(|(_, hi)| hi <= 0) || size == Some(Dim::Fixed(0)) {
                            Dim::Fixed(0)
                        } else {
                            Dim::Expr(format!("positive(%{a})"))
                        },
                    );
                }
                range = Some((1, range.map_or(i64::MAX, |(_, h)| h.max(1))));
            }
            Op::Abs => {
                let (lo, hi) = range.unwrap_or((i64::MIN, i64::MAX));
                if lo == i64::MIN {
                    require(format!("%{a} excludes {}.min", x.whole()))
                }
                range = Some((0, lo.saturating_abs().max(hi.saturating_abs())));
            }
            Op::Sign => range = Some(range.map_or((-1, 1), |(l, h)| (l.signum(), h.signum()))),
            Op::Take(k) => {
                match size.as_ref().unwrap() {
                    Dim::Fixed(n) if *n < k => {
                        return Err(format!(
                            "line {}: cannot take {k} from length {n}",
                            node.line
                        ));
                    }
                    Dim::Expr(n) => require(format!("{n} ≥ {k}")),
                    _ => (),
                }
                size = Some(Dim::Fixed(k));
            }
            Op::Frequencies => size = Some(Dim::Expr(format!("distinct(%{a})"))),
            Op::KeysByCount { .. } | Op::Sort | Op::Reverse | Op::ToF64 => (),
            Op::Binary(op, b) => {
                let rhs = &slots[b];
                if let (Some(l), Some(r)) = (&size, &rhs.size)
                    && l != r
                {
                    if matches!((l, r), (Dim::Fixed(_), Dim::Fixed(_))) {
                        return Err(format!(
                            "line {}: incompatible lengths {l} and {r}",
                            node.line
                        ));
                    }
                    require(format!("{l} = {r}"));
                }
                size = size.or_else(|| rhs.size.clone());
                range = range.zip(rhs.range).and_then(|((l, h), (u, v))| {
                    let (l, h, u, v) = (l as i128, h as i128, u as i128, v as i128);
                    let (lo, hi) = match op {
                        Binary::Add => (l + u, h + v),
                        Binary::Sub => (l - v, h - u),
                        Binary::Mul => {
                            let ends = [l * u, l * v, h * u, h * v];
                            (*ends.iter().min()?, *ends.iter().max()?)
                        }
                        Binary::Div => return None,
                    };
                    Some((i64::try_from(lo).ok()?, i64::try_from(hi).ok()?))
                });
                if op == Binary::Div {
                    if b > 0 && g.nodes[b - 1].op == Op::Length {
                        let len = slots[g.nodes[b - 1].source].size.as_ref().unwrap();
                        if matches!(len, Dim::Fixed(0)) && size.is_none() {
                            return Err(format!("line {}: division by zero length", node.line));
                        }
                        if size.is_none() && !matches!(len,Dim::Fixed(n) if *n>0) {
                            require(format!("{len} > 0"))
                        }
                    }
                    require(format!("finite division by %{b} on evaluated lanes"));
                } else if range.is_none() {
                    require(
                        if matches!(node.ty, Ty::Real | Ty::Reals) {
                            "finite arithmetic"
                        } else {
                            "checked integer arithmetic"
                        }
                        .into(),
                    )
                }
            }
            Op::SelectRank(_) => {
                if !matches!(size,Some(Dim::Fixed(n)) if n>0) {
                    require("nonempty rank input".into());
                }
                size = None;
            }
            Op::Length => {
                range = match size {
                    Some(Dim::Fixed(n)) if n <= i64::MAX as usize => Some((n as i64, n as i64)),
                    _ => Some((0, i64::MAX)),
                };
                size = None;
            }
            Op::Sum | Op::Product | Op::Indexed(_) => {
                range = match (&node.op, range, &size) {
                    (Op::Sum, Some((lo, hi)), Some(Dim::Fixed(n))) => {
                        let n = *n as i128;
                        i64::try_from(lo as i128 * n)
                            .ok()
                            .zip(i64::try_from(hi as i128 * n).ok())
                    }
                    (Op::Sum, _, Some(Dim::Fixed(0))) if node.ty == Ty::Int => Some((0, 0)),
                    _ => None,
                };
                if range.is_none() {
                    require(
                        if node.ty == Ty::Real {
                            "finite reduction"
                        } else {
                            "checked integer reduction"
                        }
                        .into(),
                    )
                }
                size = None;
            }
        }
        let number = match node.op {
            Op::Length => Number::Length,
            Op::Binary(_, b) if slots[b].number != slots[a].number => {
                if input.sized { Number::I64 } else { Number::Int }
            }
            _ => slots[a].number,
        };
        slots.push(Slot {
            number,
            ty: node.ty,
            size,
            range,
        });
    }
    Ok(Report { slots, checks })
}

/// The report to print, where arithmetic on lengths has the type of its use.
fn stated(g: &Graph, input: Input) -> Result<Report, String> {
    let mut report = infer(g, input)?;
    report.state(g);
    Ok(report)
}

/// Specialization reads exactly the facts exposed by `type`. If the
/// unannotated graph has an impossible shape, leave it to checked execution.
pub(crate) fn domain(g: &Graph, input: Input) -> Option<(usize, i128, i128, String)> {
    let report = infer(g, input).ok()?;
    let chain = g
        .nodes
        .iter()
        .enumerate()
        .take_while(|(i, n)| n.source == *i && n.ty == Ty::Vector)
        .count();
    let slot = &report.slots[chain];
    let (lo, hi) = slot.range.unwrap_or((i64::MIN, i64::MAX));
    Some((
        chain,
        lo as i128,
        hi as i128,
        slot.size.as_ref()?.to_string(),
    ))
}

/// The inferred type of each named value: (name, one-based declaration
/// line, type). A helper inlined at calls with different types lists each.
pub fn bindings(source: &str) -> Result<Vec<(String, usize, String)>, String> {
    bindings_of(source, Evaluator::of(source), || {
        composite::Program::parse_with_failure(source)
    })
}

/// [`bindings`] of a source whose evaluator is known.
pub(crate) fn bindings_of(
    source: &str,
    evaluator: Evaluator,
    compile: impl FnOnce() -> Result<composite::Program, crate::ExecutionFailure>,
) -> Result<Vec<(String, usize, String)>, String> {
    let program;
    let parsed;
    let (labels, g): (Vec<String>, &Graph) =
        if evaluator != Evaluator::Vector {
            program = compile().map_err(|e| e.to_string())?;
            program.typed_labels().ok_or("missing typed plan")?
        } else {
            let (g, input) = if composite::Program::uses_extensions(source) {
                parse(source)?
            } else {
                (crate::parse(source)?, Input::default())
            };
            let report = stated(&g, input)?;
            let labels = report
                .slots
                .iter()
                .map(|s| {
                    // Element bounds use the language's own Int[lo..hi], leaving
                    // out a side that is the full i64 range.
                    let label = s.label();
                    if s.number == Number::I64 {
                        return label;
                    }
                    let bounds = match s.range {
                        None => return label,
                        Some((i64::MIN, i64::MAX)) => {
                            format!("Int[{}..{}]", i64::MIN, i64::MAX)
                        }
                        Some((i64::MIN, h)) => format!("Int[..{h}]"),
                        Some((l, i64::MAX)) => format!("Int[{l}..]"),
                        Some((l, h)) => format!("Int[{l}..{h}]"),
                    };
                    label.replacen("Int", &bounds, 1)
                })
                .collect();
            parsed = g;
            (labels, &parsed)
        };
    // Lengths such as `positive(%0)` refer to slots; name them where the
    // source does.
    let named = |label: &str| {
        let mut text = String::new();
        let mut rest = label;
        while let Some(at) = rest.find('%') {
            text.push_str(&rest[..at]);
            let digits = rest[at + 1..]
                .find(|c: char| !c.is_ascii_digit())
                .map_or(rest.len(), |n| at + 1 + n);
            let id: Option<usize> = rest[at + 1..digits].parse().ok();
            match id.and_then(|id| g.names.iter().find(|(_, _, s)| *s == id)) {
                Some((name, _, _)) => text.push_str(name),
                None => text.push('…'),
            }
            rest = &rest[digits..];
        }
        text + rest
    };
    let mut out: Vec<(String, usize, String)> = vec![];
    for (name, line, id) in &g.names {
        let Some(label) = labels.get(*id).map(|l| named(l)) else {
            continue;
        };
        let label = &label;
        if let Some(seen) = out.iter_mut().find(|(n, l, _)| n == name && l == line) {
            if !seen.2.split(" | ").any(|t| t == label) {
                seen.2 = format!("{} | {label}", seen.2);
            }
        } else {
            out.push((name.clone(), *line, label.clone()));
        }
    }
    Ok(out)
}

/// Spell slot references (`%2`) in `text` the way the source does: by the
/// name bound to the slot, else by the expression that computes it.
fn spell(g: &Graph, text: &str, depth: usize) -> String {
    // Operands of arithmetic need parentheses; a pipeline's source does not.
    let wrap = [" + ", " − ", " × ", " ÷ "]
        .iter()
        .any(|op| text.contains(op));
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let digits = rest[at + 1..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(rest.len(), |n| at + 1 + n);
        match rest[at + 1..digits].parse::<usize>() {
            Ok(id) => {
                let s = slot(g, id, depth);
                // `map(toF64, ys)` has a space but is one operand.
                let call = s.starts_with("map(toF64, ") && s.find(')') == Some(s.len() - 1);
                if wrap && s.contains(' ') && !call {
                    out.push_str(&format!("({s})"));
                } else {
                    out.push_str(&s);
                }
            }
            Err(_) => out.push('%'),
        }
        rest = &rest[digits..];
    }
    out + rest
}

fn slot(g: &Graph, id: usize, depth: usize) -> String {
    // A slot can have several names: a binding, the helper whose result it
    // is, and the parameters of helpers it is passed to. The latest
    // declaration is the caller's own name: `μ` in `μ ← mean ys`, not
    // `mean`, and `ys` rather than `distance`'s parameter `v`.
    if let Some((name, _, _)) = g
        .names
        .iter()
        .filter(|(_, _, s)| *s == id)
        .max_by_key(|(_, line, _)| *line)
    {
        return name.clone();
    }
    match id.checked_sub(1).and_then(|n| g.nodes.get(n)) {
        Some(node) if depth > 0 => spell(g, &node.pipeline(), depth - 1),
        Some(_) => "…".into(),
        None => "input".into(),
    }
}

/// Where a program can still fail: each check inference could not discharge,
/// with the one-based source line of the operation it guards. Slots are
/// spelled by source names or expressions, as in `division by length xs`.
/// A check inside an inlined helper stays on the helper's line; see
/// [`failure_sites_at_calls`] to report it where the helper is called.
pub fn failure_sites(source: &str) -> Result<Vec<(usize, String)>, String> {
    sites(source, Evaluator::of(source), None)
}

/// [`failure_sites`], with each check inside an inlined helper reported at
/// the outermost call that produced it, as `… (in mean)`: the caller's input
/// decides whether it fails, and each call can fail differently. `name`
/// spells a called helper, for sources whose helpers were renamed by linking.
pub fn failure_sites_at_calls(
    source: &str,
    name: &dyn Fn(&str) -> String,
) -> Result<Vec<(usize, String)>, String> {
    sites(source, Evaluator::of(source), Some(name))
}

pub(crate) fn sites(
    source: &str,
    evaluator: Evaluator,
    at_calls: Option<&dyn Fn(&str) -> String>,
) -> Result<Vec<(usize, String)>, String> {
    if evaluator != Evaluator::Vector {
        return Ok(vec![]);
    }
    let mut calls = vec![];
    let (g, input) = if composite::Program::uses_extensions(source) {
        parse_calls(source, Some(&mut calls))?
    } else {
        (crate::parse_calls(source, Some(&mut calls))?, Input::default())
    };
    let report = infer(&g, input)?;
    let mut out: Vec<(usize, String)> = vec![];
    for check in &report.checks {
        let Some((id, what)) = check
            .strip_prefix('%')
            .and_then(|c| c.split_once(": "))
            .and_then(|(id, what)| Some((id.parse::<usize>().ok()?, what)))
        else {
            continue;
        };
        let Some(node) = id.checked_sub(1).and_then(|n| g.nodes.get(n)) else {
            continue;
        };
        let mut text = format!("{}: {}", slot(&g, id, 3), spell(&g, what, 3));
        let mut line = node.line;
        let n = id - 1;
        if let Some(name) = at_calls
            && let Some(call) = calls
                .iter()
                .filter(|call| call.start <= n && n < call.end)
                .min_by_key(|call| (call.start, std::cmp::Reverse(call.end)))
        {
            write!(text, " (in {})", name(&call.name)).unwrap();
            line = call.line;
        }
        if !out.contains(&(line, text.clone())) {
            out.push((line, text));
        }
    }
    Ok(out)
}

pub fn describe(source: &str) -> Result<String, String> {
    describe_with_failure(source).map_err(|e| e.to_string())
}

pub fn describe_with_failure(source: &str) -> Result<String, crate::ExecutionFailure> {
    describe_of(source, Evaluator::of(source), || {
        composite::Program::parse_with_failure(source)
    })
}

/// [`describe_with_failure`] of a source whose evaluator is known.
pub(crate) fn describe_of(
    source: &str,
    evaluator: Evaluator,
    compile: impl FnOnce() -> Result<composite::Program, crate::ExecutionFailure>,
) -> Result<String, crate::ExecutionFailure> {
    match evaluator {
        Evaluator::Scalar => return Ok(compile()?.explain()),
        Evaluator::Array => return Ok(compile()?.array_types()?),
        Evaluator::Vector => {}
    }
    let (signature, report) = vector_type_report(source)?;
    let mut text = signature;
    for (id, s) in report.slots.iter().enumerate() {
        write!(text, "\n  %{id} : {}", s.label()).unwrap();
        if let Some((l, h)) = s.range {
            write!(text, " [{l}, {h}]").unwrap();
        }
    }
    for check in report.checks {
        write!(text, "\n  check {check}").unwrap();
    }
    Ok(text)
}

fn vector_type_report(source: &str) -> Result<(String, Report), String> {
    let (g, input) = if composite::Program::uses_extensions(source) {
        parse(source)?
    } else {
        (crate::parse(source)?, Input::default())
    };
    let report = stated(&g, input)?;
    let signature = format!(
        "Vec {} {} → {}",
        input.element(),
        report.slots[0].size.as_ref().unwrap(),
        report.result(&g)
    );
    Ok((signature, report))
}

/// Project only requirements expressible in terms of the entry input. Keep
/// intermediate slot checks in the implementation view.
pub(crate) fn interface_type(source: &str) -> Result<(String, BTreeSet<String>), String> {
    let (signature, report) = vector_type_report(source)?;
    let requirements = report
        .checks
        .iter()
        .filter_map(|line| {
            let (_, check) = line.split_once(": ")?;
            if let Some(least) = check.strip_prefix("%0 excludes ") {
                return Some(format!("input excludes {least}"));
            }
            let (op, value) = check.strip_prefix("n ")?.split_once(' ')?;
            if !matches!(op, ">" | "≥" | "=") {
                return None;
            }
            Some(format!(
                "input length {op} {}",
                value.parse::<usize>().ok()?
            ))
        })
        .collect();
    Ok((signature, requirements))
}

#[cfg(test)]
mod failure_sites_tests {
    #[test]
    fn checks_land_on_the_lines_of_their_operations() {
        let src = "mean(xs) ←\n  total ← sum xs\n  total ÷ length xs";
        assert_eq!(
            super::failure_sites(src).unwrap(),
            vec![
                (2, "total: checked integer reduction".into()),
                (3, "total ÷ (xs → length): n > 0".into()),
                (
                    3,
                    "total ÷ (xs → length): finite division by xs → length on evaluated lanes"
                        .into()
                ),
            ]
        );
        // Nothing left to check.
        assert_eq!(super::failure_sites("f(xs) ← xs → sort").unwrap(), vec![]);
    }

    #[test]
    fn helper_checks_land_on_their_calls_under_the_callers_names() {
        let src = "mean ← sum ÷ length\nanalyze(xs) ←\n  ys ← xs → positive\n  μ ← mean ys\n  ⟨ mean: μ\n    spread: mean ((map(toF64, ys) - μ)²) ⟩";
        let sites = super::failure_sites_at_calls(src, &|name| name.to_owned()).unwrap();
        // Nothing on the helper's own line; each call reports its own checks.
        assert!(sites.iter().all(|(line, _)| *line == 4 || *line == 6), "{sites:?}");
        assert!(sites.contains(&(4, "μ: positive(xs) > 0 (in mean)".into())), "{sites:?}");
        assert!(sites.contains(&(6, "map(toF64, ys) − μ: finite arithmetic".into())), "{sites:?}");
        assert!(sites.iter().any(|(line, s)| *line == 6 && s.ends_with("(in mean)")));
    }
}
