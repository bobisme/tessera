// `runtime/evaluator` compiles this source too, without what makes native programs
// (bn-ox7c5). It uses only a part of what is left.
#![cfg_attr(feature = "evaluator", allow(dead_code, unused_imports))]
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
pub mod abi;
#[cfg(feature = "durable-sqlite")]
pub mod activity_audit;
pub mod array_view;
#[cfg(not(feature = "evaluator"))]
pub mod authoring;
#[cfg(not(feature = "evaluator"))]
pub mod bounds;
pub mod cases;
pub mod catalogue;
mod check;
mod task;
#[doc(hidden)]
pub mod vector_input;
pub use check::{ComparisonFailure, FailureSearch};
pub mod composite;
mod contract;
pub(crate) mod contract_rules;
pub mod crypto;
pub mod durable;
mod failure;
pub use failure::{ExecutionFailure, FailureClass, FailureCounts, SourceSpan};
mod execution_limits;
pub use execution_limits::ExecutionLimits;
pub mod indexed;
mod inference;
#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
pub mod journal;
pub mod memory;
pub use inference::spec::{
    Claim, ClaimStatus, Discovery, EvidenceScope, ImplementationClaims, Kept, Learned, Library,
    RankCost, Repair, SearchBounds, SearchStats, SelectionSearch, Specification,
    SpecificationClaims, Synthesis, learn, refinement, repair, report_header, specification,
    synthesize,
};
pub use inference::{Analysis, Safety, Suggestions};
pub mod format;
#[cfg(not(feature = "evaluator"))]
pub mod lint;
pub mod modules;
pub mod names;
#[doc(hidden)]
#[cfg(not(feature = "evaluator"))]
pub mod native_build;
#[cfg(not(feature = "evaluator"))]
pub mod native_link;
#[cfg(not(feature = "evaluator"))]
mod native_ssa;
mod large;
pub use large::Large;
#[doc(hidden)]
pub use large::json as value_json;
mod numeric;
pub(crate) use composite::scalars::integer;
pub mod observe;
mod os;
mod parallel;
mod parser;
mod plan;
pub use plan::Explanation;
#[cfg(not(feature = "evaluator"))]
pub mod preview;
mod products;
mod quantile;
pub mod random;
mod ratio;
/// The reference count for language values. Native builds without tasks define
/// it as `Rc`: their values never leave one thread, and atomic counts were a
/// third of the run time of a real program (bn-2yuy).
mod shared {
    pub(crate) use std::sync::Arc;
}
pub mod replay;
#[doc(hidden)]
#[cfg(not(feature = "evaluator"))]
pub mod rewrite;
mod roles;
pub mod simulation;
pub mod source;
#[cfg(feature = "evaluator")]
pub mod second_run;
mod symbols;
pub mod syntax_tree;
mod type_syntax;
pub mod testing;
pub mod types;
pub mod verification;
#[cfg(feature = "durable-sqlite")]
pub mod workflow_activities;
#[cfg(feature = "durable-sqlite")]
pub mod workflow_audit;
#[cfg(feature = "durable-sqlite")]
pub mod workflow_events;
use numeric::Binary;
pub fn parse(source: &str) -> Result<Graph, String> {
    Ok(parse_calls(source, None)?)
}

fn parse_calls(
    source: &str,
    calls: Option<&mut Vec<parser::ModuleCall>>,
) -> Result<Graph, composite::evaluator::Refusal> {
    parse_graph(source, calls, None)
}

fn parse_graph(
    source: &str,
    calls: Option<&mut Vec<parser::ModuleCall>>,
    origins: Option<observe::Origins>,
) -> Result<Graph, composite::evaluator::Refusal> {
    let source = &source::strip(&modules::production_source(source))?;
    // General indexed programs still belong to the composite frontend.
    if source.contains('∑')
        && !report_header(source)
        && source::scan(source)
            .tokens
            .iter()
            .any(|t| &source[t.span.clone()] == "∑")
    {
        return Err("indexed operations require a composite plan or scalar report".into());
    }
    if let Some(normalized) = inference::spec::equations(source)? {
        let mut graph = parser::lower_integer(&normalized, calls, origins)?;
        graph.report_goals()?;
        // Keep diagnostics and re-emitted candidates in the author's notation.
        for (clause, (i, line)) in graph.contracts.iter_mut().zip(
            source
                .lines()
                .enumerate()
                .filter(|(_, s)| !s.trim().is_empty()),
        ) {
            clause.text = format!("line {}: {}", i + 1, line.trim());
        }
        // Equation reports are generated programs. Their synthetic spans do
        // not identify locations in the authored snapshot.
        if let Some(origins) = &mut graph.observation_origins {
            origins.synthetic = true;
        }
        Ok(graph)
    } else {
        parser::lower_integer(source, calls, origins)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ty {
    Vector,
    Counts,
    Int,
    Real,
    Reals,
    Bool,
    Tuple,
}

// Messages print types and values with `{:?}`, so F64 has its public name there.
impl fmt::Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Vector => "Vector",
            Self::Counts => "Counts",
            Self::Int => "Int",
            Self::Real => "F64",
            Self::Reals => "F64s",
            Self::Bool => "Bool",
            Self::Tuple => "Tuple",
        })
    }
}

#[derive(Clone, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub enum Value {
    Vector(Vec<i64>),
    Counts(Vec<(i64, usize)>),
    Int(i64),
    Real(f64),
    Reals(Vec<f64>),
    Bool(bool),
    Record(Vec<(String, Value)>),
    Tuple(#[serde(serialize_with = "serialize_tuple")] Arc<[Value]>),
    /// Ints of which one does not fit in 64 bits.
    Large(Large),
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, value): (_, &dyn fmt::Debug) = match self {
            Self::Vector(xs) => ("Vector", xs),
            Self::Counts(xs) => ("Counts", xs),
            Self::Int(x) => ("Int", x),
            Self::Real(x) => ("F64", x),
            Self::Reals(xs) => ("F64s", xs),
            Self::Bool(x) => ("Bool", x),
            Self::Record(fields) => ("Record", fields),
            Self::Tuple(xs) => ("Tuple", xs),
            Self::Large(x) => ("Large", x),
        };
        f.debug_tuple(name).field(value).finish()
    }
}

fn serialize_tuple<S: serde::Serializer>(
    values: &[Value],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serde::Serialize::serialize(values, serializer)
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vector(xs) => write!(f, "{xs:?}"),
            Self::Counts(cs) => write!(f, "{cs:?}"),
            Self::Int(n) => write!(f, "{n}"),
            Self::Real(n) => write!(f, "{n}"),
            Self::Reals(xs) => write!(f, "{xs:?}"),
            Self::Bool(value) => write!(f, "{value}"),
            Self::Record(fields) => {
                write!(f, "⟨")?;
                for (i, (name, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ∥ ")?;
                    }
                    write!(f, "{name}: {value}")?;
                }
                write!(f, "⟩")
            }
            Self::Tuple(values) => {
                f.write_str(&products::tuple(values.iter().map(ToString::to_string)))
            }
            Self::Large(value) => value.fmt(f),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Test(Box<testing::Node>),
    Stage(composite::stages::Stage),
    Abs,
    Sign,
    Indexed(Box<indexed::Program>),
    Frequencies,
    KeysByCount { descending: bool },
    Take(usize),
    SelectRank(quantile::Rank),
    Product,
    Sum,
    Length,
    Reverse,
    Positive,
    Sort,
    /// `toF64` of an Int, or of every item.
    ToF64,
    Binary(Binary, usize),
}

impl Op {
    pub(crate) fn operation(&self) -> &'static str {
        match self {
            Self::Test(_) => "test",
            Self::Stage(s) => s.law().name,
            Self::Abs => "abs",
            Self::Sign => "sign",
            Self::Indexed(_) => "indexed_sum",
            Self::Frequencies => "frequencies",
            Self::KeysByCount { .. } => "keys_by_count",
            Self::Take(_) => "take",
            Self::SelectRank(_) => "select_rank",
            Self::Product => "product",
            Self::Sum => "sum",
            Self::Length => "length",
            Self::Reverse => "reverse",
            Self::Positive => "positive",
            Self::Sort => "sort",
            Self::ToF64 => "to_f64",
            Self::Binary(op, _) => op.operation(),
        }
    }

    /// The unlocated failure of `take n` on a vector of `len < n` elements.
    /// Native launchers reproduce this message and its counts exactly.
    fn take_failure(n: usize, len: usize) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::Bounds,
            "take",
            format!("take {n} requires length ≥ {n}, got {len}"),
        )
        .with_counts("elements", len, n)
    }

    fn arithmetic_failure(&self, message: impl Into<String>) -> ExecutionFailure {
        ExecutionFailure::new(FailureClass::Arithmetic, self.operation(), message)
    }

    fn output(&self, actual: Ty, graph: &Graph) -> Result<Ty, String> {
        let (expected, result) = match self {
            Self::Test(node) => return Ok(node.ty(graph)),
            // Rank-aware numeric types and shapes are validated by the array plan.
            Self::Stage(composite::stages::Stage::Array(_)) => return Ok(Ty::Vector),
            Self::Stage(_) => (Ty::Vector, Ty::Vector),
            Self::Indexed(_) => (Ty::Vector, Ty::Int),
            Self::Frequencies => (Ty::Vector, Ty::Counts),
            Self::KeysByCount { .. } => (Ty::Counts, Ty::Vector),
            Self::Take(_) => (Ty::Vector, Ty::Vector),
            Self::Product | Self::SelectRank(_) => (Ty::Vector, Ty::Int),
            Self::Sum | Self::Length if actual == Ty::Reals => (
                Ty::Reals,
                if matches!(self, Self::Sum) {
                    Ty::Real
                } else {
                    Ty::Int
                },
            ),
            Self::Sum | Self::Length => (Ty::Vector, Ty::Int),
            Self::Reverse | Self::Positive | Self::Sort | Self::Abs | Self::Sign => {
                (Ty::Vector, Ty::Vector)
            }
            Self::ToF64 if actual == Ty::Int => (Ty::Int, Ty::Real),
            Self::ToF64 => (Ty::Vector, Ty::Reals),
            Self::Binary(op, rhs) => return op.output(actual, graph.ty(*rhs)),
        };
        if actual != expected {
            return Err(format!("{self:?} expects {expected:?}, got {actual:?}"));
        }
        Ok(result)
    }

    fn apply(&self, x: &Value) -> Result<Value, ExecutionFailure> {
        Ok(match (self, x) {
            (Self::Stage(s), Value::Vector(xs)) => {
                Value::Vector(s.direct(xs).map_err(|e| self.arithmetic_failure(e))?)
            }
            (Self::Abs, Value::Vector(xs)) => Value::Vector(
                xs.iter()
                    .map(|x| x.checked_abs())
                    .collect::<Option<_>>()
                    .ok_or_else(|| self.arithmetic_failure("absolute value overflow"))?,
            ),
            (Self::Sign, Value::Vector(xs)) => {
                Value::Vector(xs.iter().map(|x| x.signum()).collect())
            }
            (Self::Indexed(p), Value::Vector(xs)) => {
                Value::Int(p.run(xs).map_err(|e| self.arithmetic_failure(e))?[0])
            }
            (Self::Frequencies, Value::Vector(xs)) => {
                let mut indices = HashMap::new();
                let mut counts = Vec::new();
                for &key in xs {
                    let i = *indices.entry(key).or_insert_with(|| {
                        counts.push((key, 0usize));
                        counts.len() - 1
                    });
                    counts[i].1 += 1;
                }
                Value::Counts(counts)
            }
            (Self::KeysByCount { descending }, Value::Counts(cs)) => {
                let mut ranked = cs.clone();
                ranked.sort_by(|a, b| {
                    if *descending {
                        b.1.cmp(&a.1)
                    } else {
                        a.1.cmp(&b.1)
                    }
                });
                Value::Vector(ranked.into_iter().map(|(key, _)| key).collect())
            }
            (Self::Take(n), Value::Vector(xs)) => {
                let prefix = xs
                    .get(..*n)
                    .ok_or_else(|| Self::take_failure(*n, xs.len()))?;
                Value::Vector(prefix.to_vec())
            }
            (Self::SelectRank(rank), Value::Vector(xs)) => Self::select_rank(*rank, xs, false)?,
            (Self::Product, Value::Vector(xs)) => Value::Int(
                xs.iter()
                    .copied()
                    .try_fold(1i64, i64::checked_mul)
                    .ok_or_else(|| self.arithmetic_failure("product overflow (i64)"))?,
            ),
            (Self::Length, Value::Vector(xs)) => Value::Int(xs.len() as i64),
            (Self::Length, Value::Reals(xs)) => Value::Int(xs.len() as i64),
            (Self::Sum, Value::Vector(xs)) => Value::Int(
                xs.iter()
                    .copied()
                    .try_fold(0i64, i64::checked_add)
                    .ok_or_else(|| self.arithmetic_failure("sum overflow (i64)"))?,
            ),
            (Self::Sum, Value::Reals(xs)) => Value::Real(
                numeric::finite(xs.iter().sum()).map_err(|e| self.arithmetic_failure(e))?,
            ),
            (Self::Reverse, Value::Vector(xs)) => Value::Vector(xs.iter().rev().copied().collect()),
            (Self::Positive, Value::Vector(xs)) => {
                Value::Vector(xs.iter().copied().filter(|x| *x > 0).collect())
            }
            (Self::ToF64, Value::Int(x)) => Value::Real(*x as f64),
            (Self::ToF64, Value::Vector(xs)) => {
                Value::Reals(xs.iter().map(|&x| x as f64).collect())
            }
            (Self::Sort, Value::Vector(xs)) => {
                let mut sorted = xs.clone();
                sorted.sort();
                Value::Vector(sorted)
            }
            _ => unreachable!("graph edges checked on insertion"),
        })
    }

    fn select_rank(
        rank: quantile::Rank,
        xs: &[i64],
        fast: bool,
    ) -> Result<Value, ExecutionFailure> {
        rank.select(xs, fast).map(Value::Int).map_err(|message| {
            ExecutionFailure::new(FailureClass::Bounds, "select_rank", message).with_counts(
                "elements",
                xs.len(),
                1,
            )
        })
    }
}

#[derive(PartialEq)]
struct Computation {
    ty: Ty,
    op: Op,
    source: usize,
}

// A revision owns the location of each use, even when the operation is shared.
struct Node {
    computation: Arc<Computation>,
    line: usize,
    operation_span: Option<SourceSpan>,
    call_span: Option<SourceSpan>,
    // Lines of the calls being expanded, innermost first.
    call_lines: Vec<usize>,
    helper_depth: usize,
}

impl std::ops::Deref for Node {
    type Target = Computation;
    fn deref(&self) -> &Computation {
        &self.computation
    }
}

#[derive(Default)]
pub struct Graph {
    contracts: Vec<contract::Clause>,
    helper_contracts: Vec<(String, contract::Clause)>,
    helper_selections: Vec<verification::ContractSite>,
    // %0 is the input. Each node reads a previously computed slot.
    nodes: Vec<Node>,
    outputs: Vec<(String, usize)>,
    // Present for non-flat results; outputs still register every leaf use.
    output_layout: Option<products::Layout<usize>>,
    /// Which slots are I64; see [`Graph::is_i64`]. Empty if none is.
    i64_slots: Vec<bool>,
    record_result: bool,
    // Source names and the slots they denote: (name, one-based line of the
    // declaration, slot). A helper inlined at several calls has several.
    names: Vec<(String, usize, usize)>,
    source_spans: Vec<SourceSpan>,
    call_span: Option<SourceSpan>,
    observation_origins: Option<observe::Origins>,
    // Named helpers whose bodies were expanded, and so checked, at a call.
    expanded: std::collections::BTreeSet<String>,
}

#[derive(Clone, Copy)]
enum GraphPlan {
    Reference,
    Selected,
    Only(usize),
}

impl From<bool> for GraphPlan {
    fn from(optimize: bool) -> Self {
        if optimize {
            Self::Selected
        } else {
            Self::Reference
        }
    }
}

pub struct TraceRow {
    pub expression: String,
    pub pipeline: String,
    pub ty: String,
    pub value: String,
}

pub struct RunOutput<T = String> {
    pub trace: Vec<TraceRow>,
    pub fields: Vec<(String, T)>,
}

impl fmt::Display for RunOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (id, row) in self.trace.iter().enumerate() {
            writeln!(f, "%{id} = {} : {} = {}", row.expression, row.ty, row.value)?;
        }
        write!(f, "⟨")?;
        for (i, (name, value)) in self.fields.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{name}: {value}")?;
        }
        write!(f, "⟩")
    }
}

impl Graph {
    fn result_layout(&self) -> products::Layout<usize> {
        use products::Layout;
        if let Some(layout) = &self.output_layout {
            return layout.clone();
        }
        if !self.record_result
            && let [(name, id)] = self.outputs.as_slice()
            && name == "result"
        {
            return Layout::Leaf(*id);
        }
        Layout::Record(
            self.outputs
                .iter()
                .map(|(name, slot)| (name.clone(), Layout::Leaf(*slot)))
                .collect(),
        )
    }

    /// Return other slots in the place of these.
    fn move_outputs(&mut self, moved: &std::collections::BTreeMap<usize, usize>) {
        let to = |id: usize| moved.get(&id).copied().unwrap_or(id);
        for (_, id) in &mut self.outputs {
            *id = to(*id);
        }
        if let Some(layout) = self.output_layout.take() {
            let layout = layout.try_map(&mut |&id| Ok::<_, std::convert::Infallible>(to(id)));
            self.output_layout = layout.ok();
        }
    }

    /// Share only identical slots with unchanged dependencies. Contracts and
    /// proof eligibility always belong to the newly parsed revision.
    pub fn share_unchanged(&mut self, old: &Graph) -> usize {
        let mut same = vec![true];
        let mut shared = 0;
        for (node, previous) in self.nodes.iter_mut().zip(&old.nodes) {
            let reuse = node.computation == previous.computation
                && same[node.source]
                && !matches!(node.op, Op::Binary(_, rhs) if !same[rhs]);
            if reuse {
                node.computation = Arc::clone(&previous.computation);
                shared += 1;
            }
            same.push(reuse);
        }
        shared
    }

    pub fn run(&self, input: Vec<i64>, inspect: bool) -> Result<String, String> {
        Ok(self.run_output(input, inspect)?.to_string())
    }

    pub fn run_output(&self, input: Vec<i64>, inspect: bool) -> Result<RunOutput, String> {
        self.run_with(input, inspect, ToString::to_string)
    }

    /// Encode typed output fields without re-executing or parsing display text.
    pub fn run_with<T>(
        &self,
        input: Vec<i64>,
        inspect: bool,
        encode: impl Fn(&Value) -> T,
    ) -> Result<RunOutput<T>, String> {
        self.run_with_failure(input, inspect, encode)
            .map_err(|e| e.to_string())
    }

    /// Run the checked graph and return a typed failure if execution stops.
    pub fn run_with_failure<T>(
        &self,
        input: Vec<i64>,
        inspect: bool,
        encode: impl Fn(&Value) -> T,
    ) -> Result<RunOutput<T>, ExecutionFailure> {
        let values = self.execute_checked(input, !inspect)?;
        let mut trace = Vec::new();
        if inspect {
            for (id, value) in values.iter().enumerate() {
                let expr = if id == 0 {
                    "input".to_string()
                } else {
                    let n = &self.nodes[id - 1];
                    match &n.op {
                        Op::Binary(op, rhs) => format!("{op:?} %{} %{rhs}", n.source),
                        Op::Indexed(p) => format!("Indexed %{} {}", n.source, p.inspect().trim()),
                        op => format!("{op:?} %{}", n.source),
                    }
                };
                let whole = if self.is_i64(id) { "I64" } else { "Int" };
                let ty = match value {
                    Value::Vector(xs) => format!("{whole}[{}]", xs.len()),
                    Value::Counts(cs) => format!("OrderedCounts[{}]", cs.len()),
                    Value::Int(_) => whole.into(),
                    Value::Real(_) => "F64".into(),
                    Value::Reals(xs) => format!("F64[{}]", xs.len()),
                    Value::Bool(_) => "Bool".into(),
                    Value::Tuple(xs) => format!("Tuple[{}]", xs.len()),
                    Value::Large(value) => value.label(),
                    Value::Record(_) => unreachable!("slots hold product leaves"),
                };
                trace.push(TraceRow {
                    expression: expr,
                    pipeline: if id == 0 {
                        "input".into()
                    } else {
                        self.nodes[id - 1].pipeline()
                    },
                    ty,
                    value: value.to_string(),
                });
            }
        }
        let fields = self.encode_fields(&values, encode);
        Ok(RunOutput { trace, fields })
    }

    fn encode_fields<T>(&self, slots: &[Value], encode: impl Fn(&Value) -> T) -> Vec<(String, T)> {
        match &self.output_layout {
            Some(products::Layout::Record(fields)) => fields
                .iter()
                .map(|(name, layout)| (name.clone(), encode(&layout.value(slots))))
                .collect(),
            Some(layout) => vec![("result".into(), encode(&layout.value(slots)))],
            None => self
                .outputs
                .iter()
                .map(|(name, id)| (name.clone(), encode(&slots[*id])))
                .collect(),
        }
    }
    fn ty(&self, source: usize) -> Ty {
        if source == 0 {
            Ty::Vector
        } else {
            self.nodes[source - 1].ty
        }
    }

    fn push(&mut self, source: usize, op: Op, line: usize) -> Result<usize, String> {
        self.push_at(source, op, line, None)
    }

    fn push_at(
        &mut self,
        source: usize,
        op: Op,
        line: usize,
        operation_span: Option<SourceSpan>,
    ) -> Result<usize, String> {
        let ty = op
            .output(self.ty(source), self)
            .map_err(|e| format!("line {line}: {e} from %{source}"))?;
        self.nodes.push(Node {
            computation: Arc::new(Computation { op, source, ty }),
            line,
            operation_span,
            call_span: self.call_span.clone(),
            call_lines: vec![],
            helper_depth: 0,
        });
        if let Some(origins) = &mut self.observation_origins
            && !origins.bindings_only
        {
            origins.slots.push(origins.parent);
        }
        Ok(self.nodes.len())
    }

    #[cfg(test)]
    fn evaluate(&self, input: Vec<i64>) -> Result<Vec<Value>, String> {
        self.execute(input, false)
    }

    fn execute(&self, input: Vec<i64>, optimize: bool) -> Result<Vec<Value>, String> {
        self.execute_checked(input, optimize)
            .map_err(|e| e.to_string())
    }

    fn execute_checked(
        &self,
        input: Vec<i64>,
        optimize: bool,
    ) -> Result<Vec<Value>, ExecutionFailure> {
        self.execute_observed::<false, false>(input, optimize, |_, _| {}, |_, _| {})
    }

    fn execute_recording(
        &self,
        input: Vec<i64>,
        optimize: bool,
        record: impl FnMut(usize, observe::Progress),
    ) -> Result<Vec<Value>, ExecutionFailure> {
        self.execute_observed::<true, false>(input, optimize, record, |_, _| {})
    }

    fn execute_with_values(
        &self,
        input: Vec<i64>,
        optimize: bool,
        visit: impl FnMut(usize, Option<&Value>),
    ) -> Result<Vec<Value>, ExecutionFailure> {
        self.execute_observed::<false, true>(input, optimize, |_, _| {}, visit)
    }

    // Work 0 represents admission as a whole and never denotes a node.
    fn execute_observed<const OBSERVE: bool, const VALUES: bool>(
        &self,
        input: Vec<i64>,
        optimize: bool,
        mut record: impl FnMut(usize, observe::Progress),
        visit: impl FnMut(usize, Option<&Value>),
    ) -> Result<Vec<Value>, ExecutionFailure> {
        use observe::Progress::*;
        if OBSERVE {
            record(0, Enter(None));
        }
        let admission = self.admit_recording::<OBSERVE>(&input, &mut record);
        if OBSERVE {
            record(
                0,
                Finished(admission.as_ref().err().map(|failure| failure.class)),
            );
        }
        admission?;
        if OBSERVE {
            record(0, BodyEnter);
        }
        let body =
            self.body_recording::<OBSERVE, VALUES>(input, optimize.into(), &mut record, visit);
        if OBSERVE {
            record(
                0,
                BodyFinished(body.as_ref().err().map(|failure| failure.class)),
            );
        }
        let values = body?;
        for (id, c) in self.contracts.iter().enumerate() {
            if c.output.is_some() {
                if OBSERVE {
                    record(observe::clause_work_id(self.nodes.len(), id), Enter(None));
                }
                let result = self.check_postcondition(c, &values);
                if OBSERVE {
                    record(
                        observe::clause_work_id(self.nodes.len(), id),
                        Finished(result.as_ref().err().map(|failure| failure.class)),
                    );
                }
                result?;
            }
        }
        Ok(values)
    }

    fn body(&self, input: Vec<i64>, optimize: bool) -> Result<Vec<Value>, String> {
        self.body_checked(input, optimize)
            .map_err(|e| e.to_string())
    }

    fn body_checked(
        &self,
        input: Vec<i64>,
        optimize: bool,
    ) -> Result<Vec<Value>, ExecutionFailure> {
        self.body_recording::<false, false>(input, optimize.into(), |_, _| {}, |_, _| {})
    }

    fn body_recording<const OBSERVE: bool, const VALUES: bool>(
        &self,
        input: Vec<i64>,
        plan: GraphPlan,
        mut record: impl FnMut(usize, observe::Progress),
        mut visit: impl FnMut(usize, Option<&Value>),
    ) -> Result<Vec<Value>, ExecutionFailure> {
        let choices = match plan {
            GraphPlan::Reference => None,
            GraphPlan::Selected => Some(self.prefix_choices()),
            GraphPlan::Only(slot) => Some(self.prefix_choices_for(Some(slot))),
        };
        let mut values = vec![Value::Vector(input)];
        if VALUES {
            visit(0, Some(&values[0]));
        }
        for (i, node) in self.nodes.iter().enumerate() {
            let choice = choices.as_ref().and_then(|all| all[i]);
            let direct = match plan {
                GraphPlan::Reference => false,
                GraphPlan::Selected => true,
                GraphPlan::Only(slot) => slot == i + 1,
            };
            let optimized = choice.is_some() || (direct && node.optimized_work().is_some());
            if OBSERVE {
                // Optimized producers may have truncated the actual input already.
                let boundary = match (&node.op, plan) {
                    (Op::Take(k), GraphPlan::Reference) => match &values[node.source] {
                        Value::Vector(xs) => Some(xs.len().cmp(k)),
                        _ => None,
                    },
                    _ => None,
                };
                record(
                    observe::node_work_id(i + 1, optimized),
                    observe::Progress::Enter(boundary),
                );
            }
            let result = self.execute_choice(node, &values, choice, optimized);
            if OBSERVE {
                record(
                    observe::node_work_id(i + 1, optimized),
                    observe::Progress::Finished(result.as_ref().err().map(|failure| failure.class)),
                );
            }
            let value = result?;
            if VALUES {
                // A selected prefix producer holds a substitute for its
                // consumer; it is not the value of the authored binding.
                visit(i + 1, choice.is_none().then_some(&value));
            }
            values.push(value);
        }
        Ok(values)
    }

    fn prefix_choices(&self) -> Vec<Option<verification::Claim>> {
        self.prefix_choices_for(None)
    }

    fn prefix_choices_for(&self, only: Option<usize>) -> Vec<Option<verification::Claim>> {
        let mut slots = vec![None; self.nodes.len()];
        for site in self.obligations() {
            if only.is_none_or(|slot| slot == site.producer) {
                slots[site.producer - 1] = Some(site.claim);
            }
        }
        slots
    }

    fn execute_choice(
        &self,
        node: &Node,
        values: &[Value],
        choice: Option<verification::Claim>,
        optimized: bool,
    ) -> Result<Value, ExecutionFailure> {
        match choice {
            // A substitute for the consumer is only faster, and reads words.
            Some(choice) if !self.reads_large(node, values) => {
                Ok(choice.apply(&values[node.source]))
            }
            _ => self.execute_node(node, values, optimized),
        }
    }

    fn execute_node(
        &self,
        node: &Node,
        values: &[Value],
        optimized_variant: bool,
    ) -> Result<Value, ExecutionFailure> {
        let result = if self.reads_large(node, values) {
            self.exact_step(node, values)
        } else {
            self.word_step(node, values, optimized_variant)
        };
        self.or_exact(result, node, values)
            .map_err(|e| self.operation_failure(node, e))
    }

    /// The result of a step on words, or the exact one if only its size is
    /// why it stopped.
    fn or_exact(
        &self,
        result: Result<Value, ExecutionFailure>,
        node: &Node,
        values: &[Value],
    ) -> Result<Value, ExecutionFailure> {
        match result {
            Err(failure)
                if failure.class == FailureClass::Arithmetic
                    && !matches!(node.op, Op::Test(_))
                    && !self.reads_large(node, values)
                    && node.whole()
                    && !self.sized_step(node) =>
            {
                self.exact_step(node, values)
            }
            result => result,
        }
    }

    fn word_step(
        &self,
        node: &Node,
        values: &[Value],
        optimized_variant: bool,
    ) -> Result<Value, ExecutionFailure> {
        match &node.op {
            Op::Test(op) => op.apply(values, self.is_i64(0)),
            Op::SelectRank(rank) if optimized_variant => {
                let Value::Vector(xs) = &values[node.source] else {
                    unreachable!("integer rank input")
                };
                Op::select_rank(*rank, xs, true)
            }
            Op::Indexed(_) if optimized_variant => {
                let Value::Vector(xs) = &values[node.source] else {
                    unreachable!("typed indexed input")
                };
                indexed::distance(xs)
                    .map(Value::Int)
                    .map_err(|e| node.op.arithmetic_failure(e))
            }
            Op::Binary(op, rhs) => op
                .apply(&values[node.source], &values[*rhs], node.ty)
                .map_err(|mut e| {
                    e.message = format!("{op:?} %{} %{rhs}: {e}", node.source);
                    e
                }),
            op => op.apply(&values[node.source]),
        }
    }

    fn span(&self, line: usize) -> Option<SourceSpan> {
        self.source_spans.get(line.checked_sub(1)?).cloned()
    }

    /// Why the program refuses its input.
    #[doc(hidden)]
    pub fn input_refusal(&self, why: String) -> ExecutionFailure {
        let mut failure = ExecutionFailure::new(FailureClass::Precondition, "input", why);
        failure.declaration = self.span(1).map(Box::new);
        failure
    }

    fn set_source_spans(&mut self, source: &str) {
        self.source_spans = source
            .lines()
            .enumerate()
            .map(|(line, text)| SourceSpan::line(line + 1, text))
            .collect();
    }

    fn operation_failure(&self, node: &Node, mut failure: ExecutionFailure) -> ExecutionFailure {
        failure.message = format!("line {}: {failure} (from %{})", node.line, node.source);
        failure.declaration = node
            .operation_span
            .clone()
            .or_else(|| self.span(node.line))
            .map(Box::new);
        failure.call = node.call_span.clone().map(Box::new);
        failure
    }
}

impl Node {
    /// Whether the result is made of Ints, which have a larger form.
    fn whole(&self) -> bool {
        matches!(self.ty, Ty::Int | Ty::Vector)
    }

    fn optimized_work(&self) -> Option<observe::WorkKind> {
        match &self.op {
            Op::SelectRank(_) => Some(observe::WorkKind::PartitionRank),
            Op::Indexed(p) if p.is_distance() => Some(observe::WorkKind::LinearDistance),
            _ => None,
        }
    }

    fn pipeline(&self) -> String {
        let src = self.source;
        let stage = match self.op {
            Op::Test(_) => "test expression",
            Op::Stage(s) => return format!("%{src} → {}", s.label()),
            Op::Abs => "abs",
            Op::Sign => "sign",
            Op::Indexed(ref p) if p.is_distance() => {
                return format!("∑i,j (%{src}[i] - %{src}[j])²");
            }
            Op::Indexed(_) => "indexed sum",
            Op::KeysByCount { descending } => {
                if descending {
                    "keysByCount(desc)"
                } else {
                    "keysByCount(asc)"
                }
            }
            Op::Take(k) => return format!("%{src} → take {k}"),
            Op::SelectRank(rank) => return format!("%{src} → {rank}"),
            Op::Binary(op, rhs) => {
                let symbol = match op {
                    Binary::Add => "+",
                    Binary::Sub => "−",
                    Binary::Mul => "×",
                    Binary::Div => "÷",
                };
                return format!("%{src} {symbol} %{rhs}");
            }
            Op::Frequencies => "frequencies",
            Op::Product => "product",
            Op::Sum => "sum",
            Op::Length => "length",
            Op::Reverse => "reverse",
            Op::ToF64 if self.ty == Ty::Reals => return format!("map(toF64, %{src})"),
            Op::ToF64 => return format!("toF64(%{src})"),
            Op::Positive => "positive",
            Op::Sort => "sort",
        };
        format!("%{src} → {stage}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_in_both_directions() {
        let mut g = Graph::default();
        let c = g.push(0, Op::Frequencies, 1).unwrap();
        for descending in [true, false] {
            g.push(c, Op::KeysByCount { descending }, 2).unwrap();
        }
        let v = g.evaluate(vec![5, 5, 2, 3, 3, 3, 1, 7]).unwrap();
        assert_eq!(v[2], Value::Vector(vec![3, 5, 2, 1, 7]));
        assert_eq!(v[3], Value::Vector(vec![2, 1, 7, 5, 3]));
    }

    #[test]
    fn invalid_edges_and_bounds() {
        let mut g = Graph::default();
        let n = g.push(0, Op::Take(2), 2).unwrap();
        let p = g.push(n, Op::Product, 3).unwrap();
        assert!(g.push(p, Op::Product, 4).is_err());
        assert!(g.evaluate(vec![1]).unwrap_err().contains("line 2"));
        let large = g.evaluate(vec![i64::MAX, 2]).unwrap();
        assert_eq!(large[p].to_string(), "18446744073709551614");
    }
}
