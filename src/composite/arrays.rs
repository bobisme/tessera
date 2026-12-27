//! Rank-aware elaboration of the pipeline graph. A symbol names one extent
//! everywhere in a signature, including separate operands and helper calls.
use super::*;
#[cfg(feature = "native-ir-trial")]
#[path = "../../performance/native-ir/src/arrays.rs"]
mod trial_arrays;
use crate::array_view::{self, LIMIT};
use crate::observe::arrays::{
    ArrayBoundary, ArrayFallback, ArrayGuard, ArrayInput, ArrayPath, ArrayPrecision, ArrayRecorder,
    ArraySite, RecordArray, SelectPath,
};
use crate::observe::coverage::{ArrayInventory, BoundaryCase};
use crate::{ExecutionFailure, FailureClass, SourceSpan, parser::ArrayCallEvent, vector_input};
use stages::Stage;
include!("arrays/runtime.rs");
include!("arrays/failure.rs");
const PATH_RUNTIME: &str = include_str!("../observe/array_paths.rs");

pub(super) fn checked_volume(shape: &[usize]) -> Result<usize, String> {
    volume(shape)
}

impl TensorFailure {
    fn execution(self, operation: &str) -> ExecutionFailure {
        let failure = ExecutionFailure::new(self.class(), operation, self.to_string());
        match self.counts() {
            Some((observed, permitted)) => failure.with_counts("elements", observed, permitted),
            None => failure,
        }
    }
}
include!("arrays/reverse.rs");
mod budget;
mod calls;
mod gpu;
mod exact;
mod groups;
mod integers;
pub(crate) mod native_ssa;
mod products;
mod specializations;
pub use groups::{
    AdamWCheckpoint, AdamWOptions, ArrayRecord, GradientSlot, GroupGradient, GroupedAdamW,
    GroupedGradient, GroupedProgram, InputGroup, ParameterTie, TensorLeaf,
};
type Shape = Vec<String>;

#[derive(Clone, Debug)]
pub(crate) enum ArrayOp {
    Argument(usize),
    MapInput { rows: bool, end: usize },
    Map { input: usize, result: usize },
    Grad(usize),
    Embedding(usize),
    CrossEntropy(usize),
    Causal,
    Literal(f64),
    IntLiteral((i64, bool)),
    Normalize(usize, bool),
    Attention(usize, usize),
    Transpose,
    Swap(usize, usize),
    Slice(usize, usize, usize),
    Compact,
    Reduce(usize),
    Flatten,
    Reshape(Shape),
    Matmul(usize),
    Contract(Vec<String>, String, Option<usize>),
    Binary(&'static str, usize),
    Unary(&'static str),
    Sum,
    Length,
}
use ArrayOp::*;
impl ArrayOp {
    fn initial_path(&self) -> ArrayPath {
        match self {
            Swap(..)
            | Slice(..)
            | Compact
            | Reduce(_)
            | Matmul(_)
            | Contract(..)
            | Attention(..)
            | Normalize(..)
            | MapInput { .. } => ArrayPath::NotEntered,
            _ => ArrayPath::Direct,
        }
    }
}
struct Input {
    real: bool,
    single: bool,
    /// Whether whole numbers are I64 instead of Int.
    sized: bool,
    shape: Shape,
    range: Option<(i64, i64)>,
}
impl Input {
    fn label(&self) -> String {
        self.label_shape(&self.shape)
    }

    fn label_shape(&self, shape: &Shape) -> String {
        label(shape).replacen(
            "Int",
            self.element(),
            1,
        )
    }

    fn element(&self) -> &'static str {
        match self {
            Self { single: true, .. } => "F32",
            Self { real: true, .. } => "F64",
            Self { sized: true, .. } => "I64",
            _ => "Int",
        }
    }

    /// Whether both hold numbers of one type.
    fn same_numbers(&self, other: &Self) -> bool {
        self.element() == other.element()
    }
}
struct Step {
    src: usize,
    op: ArrayOp,
    line: usize,
    origin: Option<crate::SourceSpan>,
    call: Option<crate::SourceSpan>,
    reshape_axes: Vec<(String, calls::Extent)>,
    reshape_fact: Option<products::ReshapeFact>,
    map_axes: Option<Vec<MapExtent>>,
    broadcast_check: Option<usize>,
    shared_forward: Option<usize>,
}

enum MapExtent {
    Witness(calls::Extent),
    Entry(String),
}

impl Step {
    // Shared by the inline emitter and small reusable CPU helpers.
    fn native_expr(
        &self,
        mut slot: impl FnMut(usize) -> String,
        fast: bool,
        path: &str,
    ) -> Option<String> {
        let method = match &self.op {
            Grad(_) | Argument(_) | Reshape(_) | Transpose | MapInput { .. } | Map { .. } => {
                return None;
            }
            Literal(x) => return Some(format!("Tensor::new(vec![],vec![{x:?}f64 as Scalar])")),
            IntLiteral((x, _)) => return Some(format!("Tensor::new(vec![],vec![{x}i64])")),
            Embedding(i) => format!("embedding(&{})", slot(*i)),
            CrossEntropy(i) => format!("row_loss(Some(&{}))", slot(*i)),
            Causal => "row_loss(None)".into(),
            Normalize(axis, layer) => format!("normalize_path({axis},{layer},{path})"),
            Attention(k, v) => format!("attention_path(&{},&{},{fast},{path})", slot(*k), slot(*v)),
            Contract(labels, out, b) => format!(
                "contract_path({},&{labels:?},{out:?},{fast},{path})",
                b.map_or("None".into(), |id| format!("Some(&{})", slot(id)))
            ),
            Swap(a, b) => format!("swap_path({a},{b},{fast},{path})"),
            Slice(axis, start, end) => format!("slice_path({axis},{start},{end},{path})"),
            Compact => format!("compact_path({path})"),
            Reduce(k) => format!("reduce_path({k},{fast},{path})"),
            Matmul(b) => format!("matmul_path(&{},{fast},{path})", slot(*b)),
            Binary(op, b) => format!("binary_checked(&{},{op:?})", slot(*b)),
            Unary(op) => format!("unary_checked({op:?})"),
            Sum => format!("sum_checked_path({path})"),
            Length => "length()".into(),
            Flatten => {
                let input = slot(self.src);
                return Some(format!("{input}.reshape(vec![{input}.len()])"));
            }
        };
        Some(format!("{}.{method}", slot(self.src)))
    }

    fn reshape_shape<T: Element>(
        &self,
        x: &Tensor<T>,
        axes: &Shape,
        env: &Bindings,
        extent: &impl Fn(usize, usize) -> usize,
    ) -> TensorResult<Vec<usize>> {
        let axes = axes.iter().map(String::as_str).collect::<Vec<_>>();
        if self.reshape_axes.is_empty() {
            x.reshape_dimensions(&axes, env)
        } else {
            let local = calls::runtime_bindings(&self.reshape_axes, extent, env);
            x.reshape_dimensions(&axes, &local)
        }
    }

    fn operation(&self) -> &'static str {
        match self.op {
            Argument(_) => "input",
            Literal(_) | IntLiteral(_) => "literal",
            MapInput { rows: true, .. } => "mapRows",
            MapInput { .. } => "map",
            Map { .. } => "map result",
            Binary("+", _) => "add",
            Binary("-", _) => "subtract",
            Binary("*", _) => "multiply",
            Binary("/", _) => "divide",
            _ => self.primitive().expect("array step has a primitive").name,
        }
    }

    fn failure(&self, error: TensorFailure) -> ExecutionFailure {
        let mut failure = error.execution(self.operation());
        failure.message = format!("line {}: {failure}", self.line);
        failure.declaration = self.origin.clone().map(Box::new);
        failure.call = self.call.clone().map(Box::new);
        failure
    }

    fn primitive(&self) -> Option<&'static crate::catalogue::Primitive> {
        let name = match &self.op {
            Argument(_) | Literal(_) | IntLiteral(_) | Map { .. } => return None,
            MapInput { rows: true, .. } => "mapRows",
            MapInput { .. } => {
                return crate::catalogue::find("map").find(|p| p.targets.contains(&"cpu"));
            }
            Grad(_) => "grad",
            Embedding(_) => "embedding",
            CrossEntropy(_) => "crossEntropy",
            Causal => "causalSoftmax",
            Normalize(_, true) => "layerNorm",
            Normalize(_, false) => "softmax",
            Attention(..) => "attention",
            Transpose => "transpose",
            Swap(..) => "swapAxes",
            Slice(..) => "sliceAxis",
            Compact => "compact",
            Reduce(_) => "sumAxis",
            Flatten => "flatten",
            Reshape(_) => "reshape",
            Matmul(_) => "matmul",
            Contract(_, _, rhs) => {
                return crate::catalogue::find("einsum")
                    .find(|p| p.arity == 1 + usize::from(rhs.is_some()));
            }
            Binary(op, _) => return crate::catalogue::find(op).find(|p| p.arity == 2),
            Unary(op) => op,
            Sum => "sum",
            Length => "length",
        };
        crate::catalogue::find(name).next()
    }

    fn rule(&self) -> Rule<'_> {
        match &self.op {
            Argument(_) => Rule::Input,
            Literal(_) | IntLiteral(_) | MapInput { .. } | Map { .. } => Rule::Constant,
            Grad(_) => Rule::Gradient,
            Embedding(i) => Rule::Embedding(*i),
            CrossEntropy(i) => Rule::CrossEntropy(*i),
            Causal => Rule::Causal,
            Unary(s) => Rule::Unary(s),
            Binary(s, b) => Rule::Binary(s, *b),
            Reduce(i) => Rule::Reduce(*i),
            Normalize(i, l) => Rule::Normalize(*i, *l),
            Swap(i, j) => Rule::Swap(*i, *j),
            Slice(axis, start, _) => Rule::Slice(*axis, *start),
            Reshape(_) | Flatten | Compact => Rule::Reshape,
            Matmul(b) => Rule::Product(*b),
            Contract(names, out, b) => {
                Rule::Contract(&names[0], b.map(|id| (id, names[1].as_str())), out)
            }
            Attention(k, v) => Rule::Attention(*k, *v),
            Sum => Rule::Sum,
            Length => Rule::Constant,
            Transpose => unreachable!(),
        }
    }
}
mod bridge;
pub(crate) use bridge::ArrayCall;

pub(super) struct Plan {
    source_id: blake3::Hash,
    inputs: Vec<Input>,
    input_names: Vec<String>,
    steps: Vec<Step>,
    slots: Vec<Shape>,
    outputs: Vec<(String, usize)>,
    result_layout: crate::products::Layout<usize>,
    structured: bool,
    signature: Option<crate::SourceSpan>,
    guards: BTreeMap<usize, Vec<calls::Guard>>,
    calls: Vec<calls::Invocation>,
    specializations: specializations::Plan,
    /// Floats get Int arithmetic wrong in this plan: see [`integers::Ints`].
    pub inexact: bool,
}
pub(crate) fn recognized(source: &str) -> bool {
    types::signature(source).is_some_and(|(line, _, sig)| {
        let lhs = sig.split('→').next().unwrap();
        lhs.contains('×')
            || lhs.split_whitespace().next() == Some("Vec") && lhs.contains('*')
            || matches!(lhs.split_whitespace().nth(1), Some("F64" | "F32"))
            || source
                .split_once("einsum")
                .is_some_and(|(_, tail)| tail.trim_start().starts_with('['))
            || matches!(lhs.split_whitespace().next(), Some("Array" | "Matrix"))
            || array_inputs(lhs)
                && source
                    .lines()
                    .skip(line)
                    .find(|line| !line.trim().is_empty())
                    .is_some_and(|line| {
                        !line.contains('←')
                            && line
                                .split_once(':')
                                .and_then(|(_, ty)| ty.split_once('→'))
                                .is_some_and(|(args, _)| helper_inputs(args))
                    })
            || source.split('→').skip(1).any(|s| {
                let s = s.trim_start();
                matches!(
                    &s[..crate::source::name_len(s)],
                    "reshape"
                        | "sumAxis"
                        | "swapAxes"
                        | "transpose"
                        | "flatten"
                        | "sliceAxis"
                        | "compact"
                )
            })
            || array_inputs(lhs)
                && (super::evaluator::maps(source)
                    || crate::source::scan(source)
                        .tokens
                        .iter()
                        .any(|token| &source[token.span.clone()] == "mapRows"))
    })
}
pub(crate) fn helper_inputs(input: &str) -> bool {
    input
        .split('×')
        .all(|ty| matches!(ty.trim(), "Int" | "I64" | "F64" | "F32") || array_inputs(ty))
}
pub(crate) fn array_inputs(input: &str) -> bool {
    input.split('×').all(|ty| {
        matches!(
            ty.split_whitespace().next(),
            Some("Vec" | "Matrix" | "Array")
        )
    })
}

// A ranked numeric result selects the dense map rather than the interpreted
// overload, whose result is a sequence. mapRows is only a ranked operation.
pub(super) fn prefers_ranked_map(source: &str, signature: &str) -> bool {
    let Some((args, result)) = signature.split_once('→') else {
        return false;
    };
    if !array_inputs(args) || !args.split('×').all(|arg| shape(arg, false).is_ok()) {
        return false;
    }
    let mut dense_result = false;
    let numeric_result = crate::products::parse_type(result).is_ok_and(|layout| {
        layout.matches(&layout, &mut |ty, _| {
            shape(ty, true).is_ok_and(|ty| {
                dense_result |= !ty.shape.is_empty();
                true
            })
        })
    });
    crate::source::scan(source)
        .tokens
        .iter()
        .skip_while(|token| &source[token.span.clone()] != "←")
        .any(|token| match &source[token.span.clone()] {
            "mapRows" => numeric_result,
            "map" => numeric_result && dense_result,
            _ => false,
        })
}
fn axis_factor(s: &str) -> Result<String, String> {
    if let Ok(n) = crate::source::natural(s) {
        volume(&[n])?;
        return Ok(n.to_string());
    }
    if s != "_" && crate::source::identifier(s) {
        return Ok(s.to_owned());
    }
    Err(format!("invalid extent '{s}'"))
}
fn axis(s: &str) -> Result<String, String> {
    let factors = s
        .split('*')
        .map(|part| axis_factor(part.trim()))
        .collect::<Result<Vec<_>, _>>()?;
    volume(
        &factors
            .iter()
            .filter_map(|s| s.parse().ok())
            .collect::<Vec<_>>(),
    )?;
    Ok(products::product(factors.iter().map(String::as_str)))
}
fn shape(s: &str, output: bool) -> Result<Input, String> {
    if matches!(s.trim(), "Int" | "I64" | "F64" | "F32") {
        return Ok(Input {
            sized: s.trim() == "I64",
            real: matches!(s.trim(), "F64" | "F32"),
            single: s.trim() == "F32",
            shape: vec![],
            range: None,
        });
    }
    let (kind, rest) = s
        .trim()
        .split_once(char::is_whitespace)
        .ok_or("expected array type")?;
    let (el, d) = rest
        .trim()
        .split_once(char::is_whitespace)
        .ok_or("expected array dimensions")?;
    let range = if matches!(el, "Int" | "I64" | "F64" | "F32") {
        None
    } else if output {
        return Err("array outputs require Int, I64 or F64 elements".into());
    } else {
        Some(types::interval(el).ok_or("expected integer element type")?)
    };
    let compact;
    let dims: Vec<_> = match kind {
        "Vec" | "Matrix" => {
            compact = d.split('*').map(str::trim).collect::<Vec<_>>().join("*");
            compact.split_whitespace().collect()
        }
        "Array" => d
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or("expected Array Int [d,...]")?
            .split(',')
            .map(str::trim)
            .collect(),
        _ => return Err(format!("unknown array type {kind}")),
    };
    if (kind == "Vec" && dims.len() != 1) || (kind == "Matrix" && dims.len() != 2) || dims.len() > 8
    {
        return Err(format!("invalid rank for {kind}"));
    }
    let shape = dims
        .into_iter()
        .map(|s| {
            if output && s == "_" {
                Ok("_".into())
            } else {
                axis(s)
            }
        })
        .collect::<Result<Shape, _>>()?;
    validate(&shape)?;
    Ok(Input {
        shape,
        range,
        real: matches!(el, "F64" | "F32"),
        sized: el == "I64",
        single: el == "F32",
    })
}
fn validate(d: &Shape) -> Result<(), String> {
    if d.len() > 8 {
        return Err("maximum rank is 8".into());
    }
    volume(&d.iter().filter_map(|s| s.parse().ok()).collect::<Vec<_>>())?;
    Ok(())
}
fn fixed_volume(axes: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Option<usize>, String> {
    axes.into_iter()
        .map(|axis| axis.as_ref().parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()
        .map(|shape| volume(&shape))
        .transpose()
}
fn label(d: &Shape) -> String {
    match d.as_slice() {
        [] => "Int".into(),
        [n] => format!("Vec Int {n}"),
        [m, n] => format!("Matrix Int {m} {n}"),
        _ => format!("Array Int [{}]", d.join(",")),
    }
}
fn broadcast(a: &Shape, b: &Shape, dynamic: bool) -> Result<Shape, String> {
    let mut d = vec!["1".to_owned(); a.len().max(b.len())];
    for s in [a, b] {
        for (slot, k) in d.iter_mut().rev().zip(s.iter().rev()) {
            if k == "1" {
                continue;
            }
            if slot != "1" && slot != k {
                let fixed = (slot.parse::<usize>().is_ok(), k.parse::<usize>().is_ok());
                if !dynamic || fixed == (true, true) {
                    return Err(format!("cannot broadcast {a:?} with {b:?}"));
                }
                match fixed {
                    (true, false) => {}
                    (false, true) => slot.clone_from(k),
                    _ => {
                        let [first, second] = if slot.as_str() < k.as_str() {
                            [slot.as_str(), k]
                        } else {
                            [k, slot.as_str()]
                        };
                        *slot = format!("broadcast({first},{second})");
                    }
                }
            } else {
                slot.clone_from(k);
            }
        }
    }
    Ok(d)
}
fn infer(
    op: &mut ArrayOp,
    a: &Shape,
    slots: &[Shape],
    inputs: &[Input],
    local_reshape: bool,
) -> Result<Shape, String> {
    let mut d = a.clone();
    let rank = d.len();
    if inputs[0].single {
        match op {
            Literal(v) if !(*v as f32).is_finite() => {
                return Err("literal outside F32 range".into());
            }
            Normalize(1, _) if rank == 2 => (),
            Normalize(..) | Attention(..) | Unary("exp") => {
                return Err("this operation requires F64".into());
            }
            _ => (),
        }
    }
    if !inputs[0].real
        && matches!(
            op,
            Literal(_) | Normalize(..) | Attention(..) | Unary("exp" | "sqrt") | Binary("/", _)
        )
    {
        return Err("operation requires F64 arrays".into());
    }
    match op {
        Causal if inputs[0].single && rank == 3 && a[1] == a[2] => (),
        Embedding(_) | CrossEntropy(_) | Causal if !inputs[0].single || rank != 2 => {
            return Err("expected an F32 matrix".into());
        }
        Embedding(i) | CrossEntropy(i) if *i >= inputs.len() || slots[*i].len() != 1 => {
            return Err("token IDs must be a vector input".into());
        }
        Embedding(i) => d[0] = slots[*i][0].clone(),
        CrossEntropy(i) => {
            if slots[*i][0] != a[0] {
                return Err("expected one label per row".into());
            }
            d.pop();
        }
        Causal => {
            if a[0] != a[1] {
                return Err("causalSoftmax requires a square matrix".into());
            }
        }
        Grad(loss) => {
            if !inputs[0].real || !slots[*loss].is_empty() {
                return Err("grad requires a scalar F64 objective".into());
            }
        }
        Argument(i) => d = inputs[*i].shape.clone(),
        Literal(_) | IntLiteral(_) => d.clear(),
        MapInput { rows, .. } => {
            if (*rows && rank != 2) || (!*rows && rank != 1) {
                return Err(if *rows {
                    "mapRows requires a matrix".into()
                } else {
                    "map requires a vector".into()
                });
            }
            d.remove(0);
        }
        Map { .. } => unreachable!("map result is inferred at its scope boundary"),
        Normalize(i, _) => {
            if *i >= rank || d[*i] == "0" {
                return Err(format!("normalization needs a nonempty axis {i}"));
            }
        }
        Attention(k, v) => {
            let (key, value) = (&slots[*k], &slots[*v]);
            if rank < 2
                || key.len() != rank
                || value.len() != rank
                || a[..rank - 2] != key[..rank - 2]
                || key[..rank - 1] != value[..rank - 1]
                || a[rank - 1] != key[rank - 1]
            {
                return Err("attention requires matching batch axes, query/key depths and key/value lengths".into());
            }
            if a[rank - 1] == "0" || key[rank - 2] == "0" {
                return Err("attention needs nonempty depth and keys".into());
            }
            d[rank - 1].clone_from(&value[rank - 1]);
        }
        Contract(labels, out, b) => {
            let mut shapes = vec![a.as_slice()];
            if let Some(id) = *b {
                shapes.push(&slots[id]);
            }
            let names = labels.iter().map(String::as_str).collect::<Vec<_>>();
            let (keys, axes) = layout(&names, &shapes, out)?;
            d = axes[..out.len()].to_vec();
            // Bijective renamings of a batched matrix product.
            if let Some(id) = *b
                && rank >= 2
                && labels[1].len() == rank
                && out.len() == rank
                && keys.len() == rank + 1
            {
                let (l, r, o) = (labels[0].as_bytes(), labels[1].as_bytes(), out.as_bytes());
                let h = rank - 2;
                if l[..h] == r[..h]
                    && l[..=h] == o[..=h]
                    && l[h + 1] == r[h]
                    && r[h + 1] == o[h + 1]
                {
                    *op = Matmul(id);
                }
            }
        }
        Transpose => {
            if rank < 2 {
                return Err("transpose needs at least two axes".into());
            }
            d.swap(rank - 2, rank - 1);
            *op = Swap(rank - 2, rank - 1);
        }
        Swap(i, j) => {
            if (*i).max(*j) >= rank {
                return Err(format!("invalid axes ({i},{j}) for rank {rank}"));
            }
            d.swap(*i, *j)
        }
        Slice(axis, start, end) => {
            let extent = a
                .get(*axis)
                .ok_or_else(|| format!("axis {axis} outside rank {rank}"))?;
            if start > end || extent.parse::<usize>().is_ok_and(|n| *end > n) {
                return Err("slice range outside axis extent".into());
            }
            d[*axis] = (*end - *start).to_string();
        }
        Compact => (),
        Reduce(i) => {
            if *i >= rank {
                return Err(format!("axis {i} outside rank {rank}"));
            }
            d.remove(*i);
        }
        Matmul(b) => {
            let r = &slots[*b];
            if rank < 2
                || r.len() != rank
                || a[..rank - 2] != r[..rank - 2]
                || a[rank - 1] != r[rank - 2]
            {
                return Err(format!(
                    "matmul requires equal batch and inner dimensions: {a:?} @ {r:?}"
                ));
            }
            d[rank - 1].clone_from(&r[rank - 1]);
        }
        Binary(_, b) => d = broadcast(a, &slots[*b], true)?,
        Unary(_) => (),
        Sum => d.clear(),
        Length => {
            if rank != 1 {
                return Err("length requires a vector".into());
            }
            d.clear();
        }
        Flatten => {
            d = vec![products::product(a.iter().map(String::as_str))];
        }
        Reshape(new) => {
            for k in new.iter_mut() {
                if k == "_" || local_reshape {
                    continue;
                }
                *k = axis(k)?;
                for factor in k.split('*').filter(|s| s.parse::<usize>().is_err()) {
                    if !inputs
                        .iter()
                        .flat_map(|v| &v.shape)
                        .any(|axis| axis.split('*').any(|s| s == factor))
                    {
                        return Err(format!("unknown reshape dimension {factor}"));
                    }
                }
            }
            validate(new)?;
            let holes = new.iter().filter(|k| *k == "_").count();
            if holes > 1 {
                return Err("reshape allows only one inferred axis".into());
            }
            if holes == 1 {
                let pos = new.iter().position(|s| s == "_").unwrap();
                let divisor = new.iter().filter(|s| *s != "_").map(String::as_str);
                let quotient = products::quotient(a, divisor)?;
                d.clone_from(new);
                d[pos] = quotient;
                // A symbolic divisor must still be checked at runtime even
                // when cancellation determines the resulting extent.
                if fixed_volume(a)?.is_some()
                    && fixed_volume(new.iter().filter(|s| *s != "_"))?.is_some()
                {
                    new.clone_from(&d);
                }
                validate(&d)?;
                return Ok(d);
            }
            if let (Some(m), Some(n)) = (fixed_volume(a)?, fixed_volume(new.iter())?)
                && m != n
            {
                return Err(format!("reshape changes element count {m} to {n}"));
            }
            d.clone_from(new);
        }
    }
    validate(&d)?;
    Ok(d)
}
impl Plan {
    fn input_failure(&self, operation: &str, error: TensorFailure) -> ExecutionFailure {
        let mut failure = error.execution(operation);
        failure.declaration = self.signature.clone().map(Box::new);
        failure
    }

    pub(crate) fn parse(source: &str) -> Result<(Graph, Self), Refusal> {
        let (line, name, sig) = types::signature(source).ok_or("missing array signature")?;
        let words = crate::source::scan(sig).tokens;
        if words.iter().any(|word| &sig[word.span.clone()] == "U8") {
            return Err(Refusal::missing(types::NO_U8));
        }
        let mut signatures = BTreeMap::new();
        let mut prefix = line;
        let entry_site = SourceSpan::line(line, source.lines().nth(line - 1).unwrap());
        signatures.insert(name, calls::Signature::parse(sig, entry_site.clone())?);
        for (i, text) in source.lines().enumerate().skip(line) {
            if text.trim().is_empty() {
                continue;
            }
            if text.contains('←') {
                break;
            }
            let Some((helper, ty)) = text.split_once(':') else {
                break;
            };
            let helper = helper.trim();
            if !crate::source::identifier(helper) {
                break;
            }
            let decl = calls::Signature::parse(ty, SourceSpan::line(i + 1, text))
                .map_err(|e| e.map_message(|e| format!("line {}: {e}", i + 1)))?;
            decl.check_helper_products()
                .map_err(|e| format!("line {}: {e}", i + 1))?;
            if signatures.insert(helper, decl).is_some() {
                return Err(format!("line {}: duplicate signature for {helper}", i + 1).into());
            }
            prefix = i + 1;
        }
        let entry = &signatures[name];
        let inputs = &entry.inputs;
        let real = inputs[0].real;
        let single = inputs[0].single;
        if inputs.iter().any(|i| i.real != real || i.single != single) {
            return Err("array inputs must share a numeric type and precision".into());
        }
        if inputs.iter().any(|input| !input.same_numbers(&inputs[0])) {
            return Err("array inputs cannot mix Int and I64; give them one type and convert with toI64 or toInt before the call".into());
        }
        let body = source.lines().skip(prefix).collect::<Vec<_>>().join("\n");
        if body
            .lines()
            .rev()
            .find(|s| s.starts_with(crate::source::name_start) && s.contains('←'))
            .and_then(|s| s.split(['(', '←']).next())
            .map(str::trim)
            != Some(name)
        {
            return Err("signature must name the entry function".into());
        }
        let padded = format!("{}{body}", "\n".repeat(prefix));
        let parser::ArrayLowering {
            mut graph,
            ops,
            calls,
            parameters,
            reshape_owners,
            vector_uses,
            expansions,
        } = parser::lower_arrays(
            &padded,
            inputs.len(),
            !real,
            signatures
                .iter()
                .map(|(&name, sig)| (name, (sig.inputs.len(), &sig.site)))
                .collect(),
        )?;
        for (name, signature) in &signatures {
            let params = parameters
                .get(name)
                .ok_or_else(|| format!("signature has no definition: {name}"))?;
            signature.check_parameters(params)?;
        }
        graph.set_source_spans(source);
        let mut slots = vec![inputs[0].shape.clone()];
        let mut steps = vec![];
        let mut differentiated = vec![false];
        let mut guards = BTreeMap::<usize, Vec<calls::Guard>>::new();
        let mut refined = BTreeMap::new();
        let mut invocations: Vec<calls::Invocation> = vec![];
        let mut completed = BTreeMap::new();
        let mut guard_count = 0;
        let mut frames = vec![];
        let mut active_calls = vec![];
        let mut mapped = vec![];
        let mut hidden = vec![false];
        let mut ints = real.then(|| integers::Ints::new(single));
        let mut events = calls.into_iter().peekable();
        for (index, node) in graph.nodes.iter().map(Some).chain([None]).enumerate() {
            while events.peek().is_some_and(|(at, _)| *at == index) {
                let mut facts = calls::Facts {
                    slots: &mut slots,
                    guards: guards.entry(index).or_default(),
                    refined: &mut refined,
                };
                let previous_guards = facts.guards.len();
                match events.next().unwrap().1 {
                    ArrayCallEvent::Enter { name, site, args } => {
                        if let Some(ints) = &mut ints {
                            ints.enter(args.iter().map(|(slot, _)| *slot), site.line);
                        }
                        let operands = args
                            .iter()
                            .map(|(slot, _)| (*slot, facts.slots[*slot].clone()))
                            .collect();
                        let frame = calls::Frame::enter(
                            (name, &signatures[name]),
                            site.clone(),
                            &frames,
                            args,
                            &parameters[name],
                            &inputs[0],
                            &mut facts,
                        )?;
                        let parent = active_calls.last().copied();
                        active_calls.push(invocations.len());
                        invocations.push(calls::Invocation {
                            name: name.into(),
                            declaration: signatures[name].site.clone(),
                            site,
                            parent,
                            operands,
                            bindings: frame.bindings(facts.slots),
                            start: index,
                            guard_count,
                            result: None,
                            shared: None,
                        });
                        frames.push(frame);
                    }
                    ArrayCallEvent::Return(result) => {
                        if let Some(ints) = &mut ints {
                            let mut slots = vec![];
                            result.try_map(&mut |&slot| {
                                slots.push(slot);
                                Ok::<_, Refusal>(())
                            })?;
                            ints.leave(&slots);
                        }
                        frames
                            .pop()
                            .unwrap()
                            .finish(&result, &inputs[0], &mut facts)?;
                        let current = active_calls.pop().unwrap();
                        calls::Invocation::finish(
                            &mut invocations,
                            current,
                            result,
                            &mut steps,
                            &mut completed,
                            guard_count + facts.guards.len() - previous_guards,
                        );
                    }
                }
                guard_count += facts.guards.len() - previous_guards;
            }
            let Some(node) = node else { break };
            for site in vector_uses.iter().filter(|site| site.node == index) {
                let shape = &slots[site.slot];
                let axes = shape.join(" × ");
                let actual = match shape.len() {
                    1 => continue,
                    0 => "a number".into(),
                    2 => format!("a matrix with axes {axes}"),
                    _ => format!("an array with axes {axes}"),
                };
                let error = super::needs_vector(actual);
                return Err(format!("line {}: {error}", site.line).into());
            }
            let mut op = match node.op {
                Op::Stage(Stage::Array(i)) => ops[i].clone(),
                Op::Sum => Sum,
                Op::Length => Length,
                Op::Binary(crate::Binary::Add, b) => Binary("+", b),
                Op::Binary(crate::Binary::Sub, b) => Binary("-", b),
                Op::Binary(crate::Binary::Mul, b) => Binary("*", b),
                Op::Abs => Unary("abs"),
                Op::Sign => Unary("sign"),
                // Such as `sort`, which the scalar evaluator has.
                _ => {
                    return Err(Refusal::missing(format!(
                        "line {}: unsupported array operation {}",
                        node.line,
                        node.pipeline()
                    )));
                }
            };
            if let Grad(loss) = op {
                if node.source >= inputs.len() {
                    return Err(
                        format!("line {}: grad target must be an entry input", node.line).into(),
                    );
                }
                if differentiated[loss] {
                    return Err(format!(
                        "line {}: higher-order differentiation is unsupported",
                        node.line
                    )
                    .into());
                }
            }
            let reshape_axes = if let Reshape(axes) = &mut op
                && let Op::Stage(Stage::Array(op_id)) = node.op
                && let Some(owner) = reshape_owners.get(&op_id)
            {
                if let Some(frame) = frames.last().filter(|frame| frame.name == *owner) {
                    frame
                        .reshape_axes(axes, &slots)
                        .map_err(|e| format!("line {}: {e}", node.line))?
                } else {
                    vec![]
                }
            } else {
                vec![]
            };
            let mut map_axes = None;
            let map_shape = match op {
                MapInput { .. } => {
                    mapped.push((
                        slots.clone(),
                        refined.clone(),
                        std::mem::take(&mut completed),
                    ));
                    None
                }
                Map { input, result } => {
                    let (outside, prior_refinements, prior_calls) = mapped.pop().unwrap();
                    map_axes = slots[result]
                        .iter()
                        .map(|dim| {
                            if let Ok(value) = dim.parse() {
                                return Some(MapExtent::Witness(calls::Extent::Fixed(value)));
                            }
                            let witness =
                                outside.iter().enumerate().rev().find_map(|(slot, shape)| {
                                    if hidden[slot] {
                                        return None;
                                    }
                                    let axis = shape.iter().position(|axis| axis == dim)?;
                                    Some(MapExtent::Witness(calls::Extent::Axis(slot, axis)))
                                });
                            witness.or_else(|| {
                                let bound = dim.split('*').all(|factor| {
                                    factor.parse::<usize>().is_ok()
                                        || inputs
                                            .iter()
                                            .flat_map(|input| &input.shape)
                                            .any(|axis| axis.split('*').any(|axis| axis == factor))
                                });
                                bound.then(|| MapExtent::Entry(dim.clone()))
                            })
                        })
                        .collect::<Option<Vec<_>>>();
                    let mut shape = vec![outside[node.source][0].clone()];
                    shape.extend_from_slice(&slots[result]);
                    debug_assert_eq!(input, outside.len());
                    slots[..input].clone_from_slice(&outside);
                    refined = prior_refinements;
                    completed = prior_calls;
                    hidden[input..].fill(true);
                    validate(&shape)?;
                    Some(shape)
                }
                _ => None,
            };
            let broadcast_check = match op {
                Binary(_, b)
                    if slots[node.source]
                        .iter()
                        .rev()
                        .zip(slots[b].iter().rev())
                        .any(|(a, b)| a != b && a != "1" && b != "1") =>
                {
                    Some(b)
                }
                _ => None,
            };
            let requested = if let Reshape(axes) = &op {
                Some(axes.clone())
            } else {
                None
            };
            let mut d = match map_shape {
                Some(shape) => shape,
                None => {
                    // Scalars count the rows of an array of a higher rank.
                    let rows = matches!(op, Length) && slots[node.source].len() > 1;
                    infer(
                        &mut op,
                        &slots[node.source],
                        &slots,
                        inputs,
                        !reshape_axes.is_empty(),
                    )
                    .map_err(|e| {
                        let message = format!("line {}: {e}", node.line);
                        if rows {
                            Refusal::missing(message)
                        } else {
                            message.into()
                        }
                    })?
                }
            };
            for axis in &mut d {
                if let Some(known) = refined.get(axis) {
                    axis.clone_from(known);
                }
            }
            let reshape_fact = requested
                .as_ref()
                .map(|axes| products::ReshapeFact::new(&slots[node.source], axes, &d));
            if let Some(ints) = &mut ints {
                ints.step(&mut op, node.source, &slots, node.line);
            }
            steps.push(Step {
                src: node.source,
                op,
                line: node.line,
                origin: node
                    .operation_span
                    .clone()
                    .or_else(|| graph.span(node.line)),
                call: node.call_span.clone(),
                reshape_axes,
                reshape_fact,
                map_axes,
                broadcast_check,
                shared_forward: None,
            });
            let rule = steps.last().unwrap().rule();
            differentiated.push(
                matches!(rule, Rule::Gradient)
                    || rule
                        .sources(node.source)
                        .into_iter()
                        .flatten()
                        .any(|id| differentiated[id]),
            );
            slots.push(d);
            hidden.push(false);
        }
        if steps.iter().any(|s| matches!(s.op, MapInput { .. }))
            && steps.iter().any(|s| matches!(s.op, Grad(_)))
        {
            return Err("grad is not supported in programs using map or mapRows".into());
        }
        let outputs = graph.outputs.clone();
        for s in &steps {
            if let Grad(loss) = s.op
                && uses_as_id(&steps[..loss], s.src)
            {
                return Err("token IDs are discrete and cannot be differentiated".into());
            }
        }
        let result_layout = graph.result_layout();
        let structured = graph.output_layout.is_some();
        if !result_layout.matches(&entry.result, &mut |id, annotation| {
            let actual = &slots[*id];
            // A length is an Int beside any numbers, and always fits an I64.
            let length = id
                .checked_sub(entry.inputs.len())
                .is_some_and(|step| matches!(steps[step].op, Length));
            annotation.real == real
                && annotation.single == single
                && (length || annotation.sized == entry.inputs[0].sized)
                && annotation.shape.len() == actual.len()
                && annotation
                    .shape
                    .iter()
                    .zip(actual)
                    .all(|(l, r)| l == "_" || refined.get(l).unwrap_or(l) == r)
        }) {
            let kind = entry.inputs[0].element();
            let inferred = result_layout.label(&|id| label(&slots[*id]).replacen("Int", kind, 1));
            return Err(format!(
                "expected {}, inferred {inferred}",
                entry.result.label(&Input::label)
            )
            .into());
        }
        // After every type error, which no other evaluator should hide.
        let mut inexact = false;
        if let Some(ints) = ints {
            if let Some(refusal) = ints.overflow {
                return Err(refusal);
            }
            if !ints.rounded.is_empty() {
                return Err(Refusal::missing(ints.rounded.join("\n")));
            }
            inexact = ints.inexact;
        }
        guards.retain(|_, checks| !checks.is_empty());
        let input_names = parameters[name].iter().map(ToString::to_string).collect();
        let specializations = specializations::Plan::new(expansions, &steps, &slots, &guards)?;
        Ok((
            graph,
            Self {
                source_id: blake3::hash(source.as_bytes()),
                inputs: signatures.remove(name).unwrap().inputs,
                input_names,
                steps,
                slots,
                outputs,
                result_layout,
                structured,
                signature: Some(entry_site),
                guards,
                calls: invocations,
                specializations,
                inexact,
            },
        ))
    }
    fn targets(&self, loss: usize) -> Vec<usize> {
        let mut targets = vec![];
        for s in &self.steps {
            if matches!(s.op,Grad(i) if i==loss) && !targets.contains(&s.src) {
                targets.push(s.src)
            }
        }
        targets
    }
    fn rules(&self, loss: usize) -> Vec<(usize, usize, Rule<'_>)> {
        self.steps[..loss]
            .iter()
            .map(|s| (s.src, s.line, s.rule()))
            .collect()
    }
    /// The type of every slot, as `describe` prints it.
    pub(crate) fn labels(&self) -> Vec<String> {
        let ty = self.inputs[0].element();
        self.slots
            .iter()
            .map(|d| label(d).replacen("Int", ty, 1))
            .collect()
    }
    fn inferred_signature(&self) -> String {
        let args = self
            .inputs
            .iter()
            .map(|x| {
                let ty = types::Input {
                    range: x.range,
                    len: None,
                    sized: x.sized,
                }
                .element();
                if x.real {
                    x.label()
                } else {
                    label(&x.shape).replacen("Int", &ty, 1)
                }
            })
            .collect::<Vec<_>>()
            .join(" × ");
        let result = self
            .result_layout
            .label(&|id| self.inputs[0].label_shape(&self.slots[*id]));
        format!("{args} → {result}")
    }

    pub fn describe(&self, plan: bool) -> String {
        self.describe_linked(plan, None)
    }

    pub(super) fn describe_linked(
        &self,
        plan: bool,
        linked: Option<&crate::modules::Linked>,
    ) -> String {
        let real = self.inputs[0].real;
        let label = |d: &Shape| self.inputs[0].label_shape(d);
        let mut text = format!(
            "{}\n  %0 : {}",
            self.inferred_signature(),
            label(&self.slots[0])
        );
        for (i, s) in self.steps.iter().enumerate() {
            let note = match s.op {
                Swap(..) | Slice(..) if plan => " (stride view)",
                Compact if plan => " (copy logical elements)",
                Matmul(_) if plan && self.inputs[0].single => " (ordered f32 dot products)",
                Matmul(_) if plan && real => " (ordered f64 row updates or dot products)",
                Contract(..) if plan => " (ordered strided contraction)",
                Matmul(_) if plan => {
                    " (guarded AVX-512 4×16 tiles, row updates or checked dot products)"
                }
                Reduce(_) if plan => " (ordered axis sum)",
                _ => "",
            };
            let op = match &s.op {
                Grad(loss) => format!(
                    "grad(%{loss}, %{}){}",
                    s.src,
                    if plan {
                        format!(
                            " (reverse seed 1; shared targets {:?})",
                            self.targets(*loss)
                        )
                    } else {
                        String::new()
                    }
                ),
                Argument(i) => format!("input {}", i + 1),
                Embedding(i) => format!("embedding(%{}, %{i})", s.src),
                CrossEntropy(i) => format!("crossEntropy(%{}, %{i})", s.src),
                Causal => format!("causalSoftmax(%{})", s.src),
                Literal(x) => format!("{x:?}"),
                Normalize(i, layer) => format!(
                    "%{} → {} {i}",
                    s.src,
                    if *layer { "layerNorm" } else { "softmax" }
                ),
                Attention(k, v) => format!(
                    "attention(%{}, %{k}, %{v}){}",
                    s.src,
                    if plan {
                        " (fused QKᵀ / √depth → stable softmax → weighted sum; one score row)"
                    } else {
                        ""
                    }
                ),
                Contract(labels, out, b) => format!(
                    "einsum[{}→{out}](%{}{})",
                    labels.join(","),
                    s.src,
                    b.map_or(String::new(), |i| format!(", %{i}"))
                ),
                Matmul(b) => format!("%{} @ %{b}", s.src),
                Slice(axis, start, end) => format!("%{} → sliceAxis {axis} {start} {end}", s.src),
                Binary(op, b) => format!("%{} {op} %{b}", s.src),
                MapInput { end, .. } => {
                    format!("{}(%{}); map body ends at %{end}", s.operation(), s.src)
                }
                Map { input, result } => format!("stack %{result} for each slice at %{input}"),
                other => format!("{other:?} %{}", s.src),
            };
            write!(
                text,
                "\n  %{} : {} = {op}{note}",
                i + 1,
                label(&self.slots[i + 1])
            )
            .unwrap();
            if plan && let Some(slot) = s.shared_forward {
                write!(text, " (CPU forward reuses %{slot})").unwrap();
            }
            if let Some(b) = s.broadcast_check {
                write!(
                    text,
                    " (check trailing axes of %{} and %{b}: equal or one is 1)",
                    s.src
                )
                .unwrap();
            }
            if plan && let Some(fact) = &s.reshape_fact {
                write!(text, "\n    {fact}").unwrap();
            }
        }
        for (index, checks) in &self.guards {
            for check in checks {
                write!(
                    text,
                    "\n  check before %{}: {}",
                    index + 1,
                    check.describe(&self.slots)
                )
                .unwrap();
            }
        }
        for binding in self.inferred_call_bindings() {
            write!(text, "\n  {binding}").unwrap();
        }
        if plan {
            for (index, call) in self.calls.iter().enumerate() {
                call.describe(&mut text, index, linked);
            }
            self.specializations.describe(&mut text);
        }
        text
    }

    fn inferred_call_bindings(&self) -> impl Iterator<Item = String> {
        self.calls
            .iter()
            .enumerate()
            .map(|(index, call)| (index, &call.bindings))
            .filter(|(_, dims)| !dims.is_empty())
            .map(|(index, dims)| format!("call {}: {}", index + 1, dims.join(", ")))
    }

    fn broadcast_conditions(&self) -> impl Iterator<Item = String> {
        self.steps.iter().filter_map(|step| {
            let b = step.broadcast_check?;
            Some(format!(
                "trailing axes of %{} and %{b} must be equal or one must be 1",
                step.src
            ))
        })
    }
    pub(super) fn eval(&self, xs: &[i64], dims: &str, fast: bool, trace: bool) -> ResultOf<String> {
        self.eval_checked(xs, dims, fast, trace)
            .map_err(|e| e.to_string())
    }

    /// A program on Ints, exactly if a step needs more than 64 bits.
    pub(super) fn eval_checked(
        &self,
        xs: &[i64],
        dims: &str,
        fast: bool,
        trace: bool,
    ) -> Result<String, ExecutionFailure> {
        self.or_exact(self.evaluate_checked(xs, dims, fast, trace), || {
            self.evaluate_checked(&exact::whole(xs), dims, false, trace)
        })
    }

    fn evaluate<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        fast: bool,
        trace: bool,
    ) -> Result<String, String> {
        self.evaluate_checked(xs, dims, fast, trace)
            .map_err(|e| e.to_string())
    }

    fn evaluate_checked<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        fast: bool,
        trace: bool,
    ) -> Result<String, ExecutionFailure> {
        self.evaluate_recorded(xs, dims, fast, trace, &mut ())
    }

    fn evaluate_recorded<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        fast: bool,
        trace: bool,
        recorder: &mut impl RecordArray,
    ) -> Result<String, ExecutionFailure> {
        let (slots, mut out) = self.execute_slots(xs, dims, fast, trace, recorder)?;
        out.push_str(&crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |i| slots[*i].to_string(),
        ));
        Ok(out)
    }

    fn run_json<T: Element + serde::Serialize>(
        &self,
        xs: &[T],
        dims: &str,
        inspect: bool,
    ) -> Result<serde_json::Value, ExecutionFailure> {
        use crate::products::Layout;
        use serde_json::{Value, json};

        fn tensor<T: Element + serde::Serialize>(
            value: &Tensor<T>,
            axis: usize,
            offset: usize,
        ) -> Result<Value, String> {
            if value.is_empty() {
                return Ok(Value::Array(vec![]));
            }
            Ok(match value.shape.get(axis) {
                None => return serde_json::to_value(&value.data[offset]).map_err(|e| e.to_string()),
                Some(n) => Value::Array(
                    (0..*n)
                        .map(|i| tensor(value, axis + 1, offset + i * value.strides[axis]))
                        .collect::<Result<_, _>>()?,
                ),
            })
        }

        type Leaf<'a> = dyn Fn(usize) -> Result<Value, String> + 'a;
        fn product(layout: &Layout<usize>, leaf: &Leaf<'_>) -> Result<Value, String> {
            Ok(match layout {
                Layout::Leaf(i) => leaf(*i)?,
                Layout::Record(fields) => Value::Object(
                    fields
                        .iter()
                        .map(|(key, child)| Ok((key.clone(), product(child, leaf)?)))
                        .collect::<Result<_, String>>()?,
                ),
                Layout::Tuple(items) => {
                    let items = items.iter().map(|child| product(child, leaf));
                    Value::Array(items.collect::<Result<_, _>>()?)
                }
            })
        }

        let (slots, _) = self.execute_slots(xs, dims, !inspect, false, &mut ())?;
        let leaf = |i: usize| tensor(&slots[i], 0, slots[i].base_offset());
        let fields: Result<Vec<_>, String> = match &self.result_layout {
            Layout::Record(fields) if self.structured => fields
                .iter()
                .map(|(key, field)| Ok((key.clone(), product(field, &leaf)?)))
                .collect(),
            layout if self.structured => {
                product(layout, &leaf).map(|value| vec![("result".into(), value)])
            }
            _ => self
                .outputs
                .iter()
                .map(|(key, i)| Ok((key.clone(), leaf(*i)?)))
                .collect(),
        };
        let fields = fields.map_err(|error| {
            ExecutionFailure::new(crate::FailureClass::ResourceLimit, "output", error)
        })?;
        let trace: Vec<_> = if inspect {
            self.visible_slots()
                .map(|i| {
                    let slot = &slots[i];
                    let expression = self
                        .steps
                        .get(i.wrapping_sub(1))
                        .map_or("input", Step::operation);
                    json!({
                        "expression":expression,
                        "type":format!("{}{:?}", self.inputs[0].element(), slot.shape),
                        "value":slot.to_string(),
                    })
                })
                .collect()
        } else {
            vec![]
        };
        Ok(json!({"fields":fields,"trace":trace}))
    }
    fn execute_slots<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        fast: bool,
        trace: bool,
        recorder: &mut impl RecordArray,
    ) -> Result<(Vec<Tensor<T>>, String), ExecutionFailure> {
        let precision = self.precision();
        let (axes, env) =
            recorder.measure(ArraySite::Bind, precision, ArrayPath::Direct, |_| {
                self.check_input_element::<T>()?;
                let axes = self
                    .inputs
                    .iter()
                    .map(|i| refs(&i.shape))
                    .collect::<Vec<_>>();
                let env = bind_checked(
                    &axes.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                    xs.len(),
                    dims,
                )
                .map_err(|error| self.input_failure("input_shape", error))?;
                Ok::<_, ExecutionFailure>((axes, env))
            })?;
        let mut pos = 0;
        self.execute_bound(&env, fast, trace, recorder, |i| {
            Tensor::input(xs, &mut pos, &axes[i], &env, self.inputs[i].range)
        })
    }

    fn check_input_element<T: Element>(&self) -> Result<(), ExecutionFailure> {
        if self.inputs[0].real != (T::NAME != "Int") || self.inputs[0].single != (T::NAME == "F32")
        {
            return Err(self.input_failure(
                "input",
                TensorFailure::precondition("array input element type mismatch"),
            ));
        }
        Ok(())
    }

    fn execute_bound<T: Element>(
        &self,
        env: &Bindings,
        fast: bool,
        trace: bool,
        recorder: &mut impl RecordArray,
        mut load_input: impl FnMut(usize) -> TensorResult<Tensor<T>>,
    ) -> Result<(Vec<Tensor<T>>, String), ExecutionFailure> {
        let precision = self.precision();
        let mut input = |i| load_input(i).map_err(|error| self.input_failure("input", error));
        let mut slots =
            vec![
                recorder.measure(ArraySite::Input(0), precision, ArrayPath::Direct, |_| {
                    input(0)
                })?,
            ];
        let mut out = String::new();
        if trace {
            let element = self.inputs[0].element();
            writeln!(out, "%0 : {element}{:?} = {}", slots[0].shape, slots[0]).unwrap()
        }
        self.execute_steps(
            &mut slots,
            &mut input,
            (env, fast),
            trace.then_some(&mut out),
            0..=self.steps.len(),
            recorder,
        )?;
        Ok((slots, out))
    }

    fn execute_steps<T: Element>(
        &self,
        slots: &mut Vec<Tensor<T>>,
        input: &mut impl FnMut(usize) -> Result<Tensor<T>, ExecutionFailure>,
        dispatch: (&Bindings, bool),
        mut trace: Option<&mut String>,
        range: std::ops::RangeInclusive<usize>,
        recorder: &mut impl RecordArray,
    ) -> Result<(), ExecutionFailure> {
        let (env, fast) = dispatch;
        let precision = self.precision();
        let mut gradients = BTreeMap::new();
        let mut index = *range.start();
        let end = *range.end();
        while index <= end {
            let extent = |slot: usize, axis: usize| slots[slot].shape[axis];
            self.check_guards_recorded(index, &extent, recorder)?;
            if index == end {
                break;
            }
            let step = &self.steps[index];
            if fast && let Some(from) = step.shared_forward {
                let reused = recorder.measure(
                    ArraySite::Step(index + 1),
                    precision,
                    ArrayPath::Reused { from },
                    |_| Ok::<_, ExecutionFailure>(slots[from].clone()),
                )?;
                slots.push(reused);
                index += 1;
                continue;
            }
            let x = &slots[step.src];
            if let MapInput { end, .. } = step.op {
                let source = x.clone();
                let output = &self.steps[end];
                let Map { result, .. } = output.op else {
                    unreachable!()
                };
                // The stacked result owns the whole loop interval, including
                // callback guards and nested maps. Do not also charge its body.
                let mapped = recorder.measure(
                    ArraySite::Step(end + 1),
                    precision,
                    step.op.initial_path(),
                    |path| {
                        let empty = if source.shape[0] == 0 {
                            let extent = |slot: usize, axis: usize| slots[slot].shape[axis];
                            output
                                .map_axes
                                .as_ref()
                                .map(|axes| {
                                    axes.iter()
                                        .map(|axis| match axis {
                                            MapExtent::Witness(axis) => Ok(axis.value(&extent)),
                                            MapExtent::Entry(axis) => {
                                                resolve(&[axis], env).map(|axes| axes[0])
                                            }
                                        })
                                        .collect::<TensorResult<Vec<_>>>()
                                })
                                .transpose()
                                .map_err(|error| step.failure(error))?
                        } else {
                            None
                        };
                        source.map_leading(
                            empty,
                            |cell| {
                                slots.push(cell);
                                self.execute_steps(
                                    slots,
                                    input,
                                    dispatch,
                                    None,
                                    index + 1..=end,
                                    &mut (),
                                )?;
                                let result = slots[result].clone();
                                slots.truncate(index + 1);
                                Ok(result)
                            },
                            |error| step.failure(error),
                            path,
                        )
                    },
                )?;
                // Reserve the internal SSA indices; only the stacked result escapes.
                slots.resize(end + 1, source);
                if let Some(out) = trace.as_deref_mut() {
                    writeln!(
                        out,
                        "%{} : {}{:?} = {mapped}",
                        slots.len(),
                        self.inputs[0].element(),
                        mapped.shape
                    )
                    .unwrap();
                }
                slots.push(mapped);
                index = end + 1;
                continue;
            }
            let site = match step.op {
                Argument(i) => ArraySite::Input(i),
                _ => ArraySite::Step(index + 1),
            };
            let v = recorder.measure(site, precision, step.op.initial_path(), |path| {
                let result = match &step.op {
                    Grad(loss) => {
                        let adj = match gradients.entry(*loss) {
                            std::collections::btree_map::Entry::Vacant(e) => {
                                e.insert(self.reverse_at(
                                    slots,
                                    *loss,
                                    &self.targets(*loss),
                                    fast,
                                    trace.as_deref_mut(),
                                    Some(step),
                                )?)
                            }
                            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                        };
                        adj.get(step.src, x)
                    }
                    Argument(i) => return input(*i),
                    Embedding(i) => x.embedding(&slots[*i]),
                    CrossEntropy(i) => x.row_loss(Some(&slots[*i])),
                    Causal => x.row_loss(None),
                    Literal(x) => Tensor::new(vec![], vec![T::from_real(*x)]),
                    IntLiteral((x, _)) => Tensor::new(vec![], vec![T::from_int(*x)]),
                    Normalize(i, layer) => x.normalize_path(*i, *layer, path),
                    Attention(k, v) => x.attention_path(&slots[*k], &slots[*v], fast, path),
                    Contract(labels, out, b) => {
                        let labels = labels.iter().map(String::as_str).collect::<Vec<_>>();
                        x.contract_path(b.map(|i| &slots[i]), &labels, out, fast, path)
                    }
                    Swap(a, b) => x.swap_path(*a, *b, fast, path),
                    Slice(axis, start, end) => x.slice_path(*axis, *start, *end, path),
                    Compact => x.compact_path(path),
                    Reduce(k) => x.reduce_path(*k, fast, path),
                    Matmul(b) => x.matmul_path(&slots[*b], fast, path),
                    Binary(op, b) => x.binary_checked(&slots[*b], op),
                    Unary(op) => x.unary_checked(op),
                    Sum => x.sum_checked_path(path),
                    Length => x.length(),
                    Flatten => x.reshape(vec![x.len()]),
                    Reshape(d) => step
                        .reshape_shape(x, d, env, &extent)
                        .and_then(|shape| x.reshape(shape)),
                    Transpose | MapInput { .. } | Map { .. } => unreachable!(),
                };
                result.map_err(|e| step.failure(e.limited(T::TOO_LARGE)))
            })?;
            if let Some(out) = trace.as_deref_mut() {
                let element = self.inputs[0].element();
                writeln!(out, "%{} : {element}{:?} = {v}", slots.len(), v.shape).unwrap()
            }
            slots.push(v);
            index += 1;
        }
        Ok(())
    }

    fn visible_slots(&self) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(0), |&slot| {
            self.steps.get(slot).map(|step| match step.op {
                MapInput { end, .. } => end + 1,
                _ => slot + 1,
            })
        })
    }

    fn reverse_at<T: Element>(
        &self,
        slots: &[Tensor<T>],
        loss: usize,
        targets: &[usize],
        fast: bool,
        trace: Option<&mut String>,
        site: Option<&Step>,
    ) -> Result<Adjoints<'static>, ExecutionFailure> {
        reverse(
            &slots.iter().collect::<Vec<_>>(),
            targets,
            &self.rules(loss),
            fast,
            trace,
        )
        .map_err(|error| self.backward_failure(error, site))
    }

    fn backward_failure(&self, error: TensorFailure, site: Option<&Step>) -> ExecutionFailure {
        let origin = error
            .backward_slot()
            .map(|slot| &self.steps[slot - 1])
            .or(site);
        match origin {
            Some(origin) => origin.failure(error),
            None => self.input_failure("grad", error),
        }
    }

    // A helper can return directly from a bound slot. The last boundary
    // still runs its guards even when there is no next step.
    fn execution_boundaries(&self) -> impl Iterator<Item = (usize, Option<&Step>)> {
        self.steps.iter().map(Some).chain([None]).enumerate()
    }

    fn check_guards(
        &self,
        index: usize,
        extent: &impl Fn(usize, usize) -> usize,
    ) -> Result<(), ExecutionFailure> {
        self.check_guards_recorded(index, extent, &mut ())
    }

    fn check_guards_recorded(
        &self,
        index: usize,
        extent: &impl Fn(usize, usize) -> usize,
        recorder: &mut impl RecordArray,
    ) -> Result<(), ExecutionFailure> {
        if let Some(checks) = self.guards.get(&index) {
            for (guard, check) in checks.iter().enumerate() {
                recorder.measure(
                    ArraySite::Guard(index, guard),
                    self.precision(),
                    ArrayPath::Direct,
                    |_| check.check(extent),
                )?;
            }
        }
        Ok(())
    }

    fn precision(&self) -> ArrayPrecision {
        if self.inputs[0].single {
            ArrayPrecision::Float32
        } else if self.inputs[0].real {
            ArrayPrecision::Float64
        } else {
            ArrayPrecision::Int64
        }
    }
}

impl Plan {
    pub(super) fn rust(
        &self,
        fast: bool,
        sites: &super::native::Sites<'_>,
        observed: bool,
    ) -> super::native::CpuArtifact {
        let mut artifact = super::native::CpuArtifact::default();
        artifact
            .rust
            .push_str("#![allow(dead_code,unused_variables)]\n");
        artifact.checked_stdio();
        artifact.array_view();
        self.rust_module(&mut artifact, fast, sites, observed, None, None);
        if observed {
            artifact.rust.push_str(
                "pub use array_runtime::{ArrayFallback,ArrayGuard,ArrayPath,ArrayPrecision,ArrayRecord,ArrayRecorder,ArraySite};\n\
                pub fn kernel_dims_observed(xs:&[Scalar],dims:&str,recorder:&mut ArrayRecorder)->Result<String,NativeFailure>{\
                    array_runtime::run_observed(xs,dims,recorder)}\n",
            );
        }
        writeln!(
            artifact.rust,
            "const AXES: &[&[&str]] = &[{}];",
            self.inputs
                .iter()
                .map(|input| format!("&{:?}", refs(&input.shape)))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
        artifact.include("array_driver", &[r#"
use array_runtime::Scalar;
pub fn kernel(xs:&[Scalar])->Option<String>{array_runtime::run(xs,"").ok()}
pub fn kernel_dims(xs:&[Scalar],dims:&str)->Result<String,String>{kernel_dims_checked(xs,dims).map_err(|e|e.to_string())}
pub fn kernel_dims_checked(xs:&[Scalar],dims:&str)->Result<String,NativeFailure>{array_runtime::run(xs,dims)}
fn main()->std::process::ExitCode{
    native_main(|args| {
        let dims = match args {
            [] => "",
            [flag, d] if flag == "--dims" => d,
            _ => return Err(INPUT_SITE.fail(FailureClass::Diagnostic, "expected --dims m=2,n=3")),
        };
        let raw = native_stdin()?;
        let (raw, dims) = match vector_input::list_cells(&raw, AXES, dims) {
            Some(list) => list.map_err(|why| INPUT_SITE.fail(FailureClass::Precondition, why))?,
            None => (raw, dims.to_owned()),
        };
        let xs = raw.split_whitespace().map(str::parse::<Scalar>).collect::<Result<Vec<_>,_>>()
            .map_err(|e| INPUT_SITE.fail(FailureClass::Precondition, e.to_string()))?;
        array_runtime::run(&xs, &dims)
    })
}
"#]);
        artifact
    }

    fn rust_module(
        &self,
        artifact: &mut super::native::CpuArtifact,
        fast: bool,
        sites: &super::native::Sites<'_>,
        observed: bool,
        embedded: Option<(usize, &str)>,
        grouped: Option<&GroupedGradient<'_, '_>>,
    ) {
        let module = embedded.map_or("array_runtime".into(), |(id, _)| format!("array_call_{id}"));
        writeln!(artifact.rust, "mod {module} {{").unwrap();
        artifact.rust.push_str(
            "use super::{FailureClass, NativeFailure, Site, array_view, vector_input};\nuse array_view::LIMIT;\n",
        );
        if embedded.is_some() {
            artifact.include(
                "array_bridge",
                &[
                    "use super::scalar::Scalar as Value;\n",
                    include_str!("arrays/bridge_runtime.rs"),
                ],
            );
        }
        let input_site = sites.site("input", self.signature.clone(), None);
        let shape_site = sites.site(
            if embedded.is_some() {
                "array_call_shape"
            } else {
                "input_shape"
            },
            self.signature.clone(),
            None,
        );
        writeln!(artifact.rust, "pub(super) const INPUT_SITE: Site = {input_site};\nconst SHAPE_SITE: Site = {shape_site};").unwrap();
        artifact.rust.push_str(PATH_RUNTIME);
        if observed {
            artifact.include(
                "array_observation",
                &[include_str!("../observe/array_recording.rs")],
            );
            artifact.rust.push_str(
                "impl ArrayFailure for NativeFailure {
                    fn array_failure_class(&self)->FailureClass {self.class()}
                }
                impl ArrayRecorder {
                    /// The host affirms that the metadata and everything controlling it are public.
                    pub fn for_public_metadata(capacity:usize)->Result<Self,&'static str>{
                        Self::allocate(capacity)
                    }
                }\n",
            );
        }
        let (elem, variant) = if self.inputs[0].single {
            ("f32", "F32")
        } else if self.inputs[0].real {
            // The case of the scalar runtime for an F64.
            ("f64", "Real")
        } else {
            ("i64", "Int")
        };
        writeln!(artifact.rust, "pub type Scalar={elem};").unwrap();
        artifact.include(
            "array_kernels",
            &[
                include_str!("arrays/runtime.rs"),
                include_str!("arrays/failure.rs"),
            ],
        );
        let ints = !self.inputs[0].real && !self.inputs[0].sized;
        let limit = ints.then_some(crate::composite::beyond::INT_LIMIT);
        writeln!(artifact.rust, "const LARGEST: Option<&str> = {limit:?};").unwrap();
        artifact.rust.push_str(
            r#"
fn tensor_failure(error: TensorFailure, site: Site, line: Option<usize>) -> NativeFailure {
    let error = error.limited(LARGEST);
    let message = match line {
        Some(line) => format!("line {line}: {error}"),
        None => error.to_string(),
    };
    let failure = site.fail(error.class(), message);
    match error.counts() {
        Some((observed, permitted)) => failure.with_counts("elements", observed, permitted),
        None => failure,
    }
}
"#,
        );
        if grouped.is_some() || self.steps.iter().any(|s| matches!(s.op, Grad(_))) {
            artifact.include("array_reverse_mode", &[include_str!("arrays/reverse.rs")]);
        }
        let code = &mut artifact.rust;
        let precision = self.precision();
        if fast {
            self.specializations.rust(
                code,
                observed,
                precision,
                grouped.is_some() || embedded.is_some(),
            );
        }
        let dims = self
            .inputs
            .iter()
            .map(|i| format!("&{:?}", i.shape))
            .collect::<Vec<_>>()
            .join(",");
        let measured = |site, initial, expr: String| {
            if observed {
                format!(
                    "recorder.measure(ArraySite::{site:?},ArrayPrecision::{precision:?},ArrayPath::{initial:?},|path|{expr})"
                )
            } else {
                expr
            }
        };
        if let Some((_, name)) = embedded {
            writeln!(code, "pub(super) fn run(args: &[&Value]) -> Result<Value, NativeFailure> {{\nlet mut env = Bindings::new();").unwrap();
            for (i, input) in self.inputs.iter().enumerate() {
                writeln!(code, "let Value::Dense {{ shape: shape{i}, cells: cells{i} }} = args[{i}] else {{ unreachable!(\"checked dense argument\") }};\nbind_dense_axes({name:?},{i},&{:?},shape{i}.iter().copied().map(Some),&mut env).map_err(|e| SHAPE_SITE.fail(FailureClass::Precondition,e))?;", refs(&input.shape)).unwrap();
            }
            for (i, input) in self.inputs.iter().enumerate() {
                writeln!(code, "let cells: Vec<Scalar> = cells{i}.iter().map(|cell| match cell {{ Value::{variant}(number) => *number, _ => unreachable!(\"checked dense element\") }}).collect();\nlet v{i} = Scalar::validate(&cells, {:?}).and_then(|()| Tensor::new(shape{i}.to_vec(),cells)).map_err(|e|tensor_failure(e,INPUT_SITE,None))?;", input.range).unwrap();
            }
        } else if grouped.is_some() {
            code.push_str("fn evaluate(ordered: Vec<Tensor<Scalar>>) -> Result<(Scalar, Vec<Tensor<Scalar>>), NativeFailure> {\nlet (env, ordered) = admit(ordered)?;\n");
            for i in 0..self.inputs.len() {
                writeln!(code, "let v{i}=ordered[{i}].clone();").unwrap();
            }
        } else if observed {
            code.push_str(
                "pub fn run(xs:&[Scalar],dims:&str)->Result<String,NativeFailure>{run_recorded(xs,dims,&mut ())}\n\
                pub fn run_observed(xs:&[Scalar],dims:&str,recorder:&mut ArrayRecorder)->Result<String,NativeFailure>{\
                    recorder.reset();run_recorded(xs,dims,recorder)}\n\
                fn run_recorded(xs:&[Scalar],dims:&str,recorder:&mut impl RecordArray)->Result<String,NativeFailure>{\n",
            );
        } else {
            code.push_str("pub fn run(xs:&[Scalar],dims:&str)->Result<String,NativeFailure>{\n");
        }
        if embedded.is_none() && grouped.is_none() {
            let bind = measured(
                ArraySite::Bind,
                ArrayPath::Direct,
                format!(
                    "bind_checked(&[{dims}],xs.len(),dims).map_err(|e|tensor_failure(e,SHAPE_SITE,None))"
                ),
            );
            writeln!(code, "let env={bind}?;let mut pos=0;").unwrap();
            for (i, input) in self.inputs.iter().enumerate() {
                let load = measured(
                    ArraySite::Input(i),
                    ArrayPath::Direct,
                    format!(
                        "Tensor::input(xs,&mut pos,&{:?},&env,{:?}).map_err(|e|tensor_failure(e,INPUT_SITE,None))",
                        input.shape, input.range
                    ),
                );
                writeln!(code, "let v{i}={load}?;").unwrap();
            }
        }
        // Embedded and grouped kernels carry the location in the message;
        // standalone ones add it to JSON and keep the graph line in plain text.
        let prefixed = grouped.is_some() || embedded.is_some();
        let mut generated = std::collections::BTreeSet::new();
        let step_site = |s: &Step| sites.site(s.operation(), s.origin.clone(), s.call.clone());
        let mut map_depth = 0;
        let mut emitted_to = 0;
        for (i, step) in self.execution_boundaries() {
            if i < emitted_to {
                continue;
            }
            let record = observed && map_depth == 0;
            let path = if record { "path" } else { "&mut ()" };
            let measured = |site, initial, expr| {
                if record {
                    measured(site, initial, expr)
                } else {
                    expr
                }
            };
            if let Some(checks) = self.guards.get(&i) {
                for (guard, check) in checks.iter().enumerate() {
                    let work = measured(
                        ArraySite::Guard(i, guard),
                        ArrayPath::Direct,
                        check.rust(sites, prefixed),
                    );
                    writeln!(code, "{work}?;").unwrap();
                }
            }
            let Some(s) = step else { break };
            if fast && let Some(call) = self.specializations.at(i) {
                // The map owns this interval; a specialized callback still
                // receives its current row and captures, without its own records.
                let recorder = observed.then_some(if record { "recorder" } else { "&mut ()" });
                call.rust(
                    code,
                    self.steps[call.body.clone()]
                        .iter()
                        .map(|step| (step_site(step), sites.line_prefix(step.line), step.line)),
                    recorder,
                );
                emitted_to = call.body.end;
                continue;
            }
            let slot = i + 1;
            if fast && let Some(from) = s.shared_forward {
                let work = measured(
                    ArraySite::Step(slot),
                    ArrayPath::Reused { from },
                    format!("Ok::<_,NativeFailure>(v{from}.clone())"),
                );
                writeln!(code, "let v{slot}={work}?;").unwrap();
                continue;
            }
            let x = format!("v{}", s.src);
            let site = step_site(s);
            let line = s.line;
            let at_step = |expr| measured(ArraySite::Step(slot), s.op.initial_path(), expr);
            let typed = |expr| {
                let prefix = format!("{:?}", sites.line_prefix(line));
                located(
                    expr,
                    &site.to_string(),
                    &prefix,
                    &line.to_string(),
                    prefixed,
                )
            };
            let expr = match &s.op {
                Grad(loss) => {
                    if generated.insert(*loss) {
                        let refs = (0..=*loss)
                            .map(|j| format!("&v{j}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        let rules = self
                            .rules(*loss)
                            .iter()
                            .map(|(src, line, rule)| format!("({src},{line},Rule::{rule:?})"))
                            .collect::<Vec<_>>()
                            .join(",");
                        let origins = self.steps[..*loss]
                            .iter()
                            .map(|s| {
                                let prefix = sites.line_prefix(s.line);
                                format!("({}, {prefix:?}, {})", step_site(s), s.line)
                            })
                            .collect::<Vec<_>>()
                            .join(",");
                        let prefix = sites.line_prefix(line);
                        let failure =
                            located("Err::<(),_>(e)".into(), "site", "prefix", "line", prefixed);
                        let reverse = format!(
                            "reverse(&[{refs}],&{:?},&[{rules}],{fast},None).map_err(|e|{{let (site,prefix,line)=e.backward_slot().map_or(({site},{prefix:?},{line}),|slot|[{origins}][slot-1]);{failure}.unwrap_err()}})",
                            self.targets(*loss)
                        );
                        let value = typed(format!("adj.get({},&{x})", s.src));
                        let work = at_step(format!(
                            "{{let adj={reverse}?;let value={value}?;Ok::<_,NativeFailure>((adj,value))}}"
                        ));
                        writeln!(code, "let (adj{loss},v{slot})={work}?;").unwrap();
                    } else {
                        let work = at_step(typed(format!("adj{loss}.get({},&{x})", s.src)));
                        writeln!(code, "let v{slot}={work}?;").unwrap();
                    }
                    continue;
                }
                Argument(_) => continue,
                MapInput { end, .. } => {
                    let axes = self.steps[*end].map_axes.as_ref().map(|axes| {
                        axes.iter()
                            .map(|axis| match axis {
                                MapExtent::Witness(axis) => axis.rust(),
                                MapExtent::Entry(axis) => {
                                    let resolve = typed(format!("resolve(&[{axis:?}],&env)"));
                                    format!("{resolve}?[0]")
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    });
                    let empty = axes.map_or("None".into(), |axes| {
                        format!("if {x}.shape[0]==0 {{Some(vec![{axes}])}} else {{None}}")
                    });
                    writeln!(code, "let v{}=", end + 1).unwrap();
                    if record {
                        writeln!(code,
                            "recorder.measure(ArraySite::Step({}),ArrayPrecision::{precision:?},ArrayPath::NotEntered,|path|",
                            end + 1
                        ).unwrap();
                    }
                    writeln!(code, "{x}.map_leading({empty}, |v{slot}| {{").unwrap();
                    map_depth += 1;
                    continue;
                }
                Map { input, result } => {
                    let split = &self.steps[input - 1];
                    let site = step_site(split);
                    map_depth -= 1;
                    let (path, finish) = if observed && map_depth == 0 {
                        ("path", ")")
                    } else {
                        ("&mut ()", "")
                    };
                    let prefix = format!("{:?}", sites.line_prefix(split.line));
                    let failure = located(
                        "Err::<(),_>(e)".into(),
                        &site.to_string(),
                        &prefix,
                        &split.line.to_string(),
                        prefixed,
                    );
                    writeln!(
                        code,
                        "Ok(v{result}.clone())}}, |e|{failure}.unwrap_err(),{path}){finish}?;"
                    )
                    .unwrap();
                    continue;
                }
                Reshape(d) if !s.reshape_axes.is_empty() => {
                    calls::rust_bindings(&s.reshape_axes, code);
                    format!("{x}.reshape_named(&{d:?},&local)")
                }
                Reshape(d) => format!("{x}.reshape_named(&{d:?},&env)"),
                _ => s.native_expr(|id| format!("v{id}"), fast, path).unwrap(),
            };
            let work = at_step(typed(expr));
            writeln!(code, "let v{slot}={work}?;").unwrap();
        }
        if let Some(request) = grouped {
            request.emit_reverse(code, sites, fast);
            code.push_str("}\n");
            return;
        }
        let result = if embedded.is_some() {
            scalars::rust_product(
                &self.result_layout,
                "Value",
                |key| format!("{key:?}.into()"),
                |&id| {
                    if self.slots[id].is_empty() {
                        format!("Value::{variant}(*v{id}.get(0).expect(\"rank-zero tensor\"))")
                    } else {
                        format!(
                            "Value::Dense {{ shape: v{id}.shape.clone().into(), cells: v{id}.values().map(Value::{variant}).collect() }}"
                        )
                    }
                },
            )
        } else {
            let formatted = crate::products::render_outputs(
                &self.outputs,
                self.structured.then_some(&self.result_layout),
                |id| format!("{{v{id}}}"),
            );
            format!("format!({formatted:?})")
        };
        writeln!(code, "Ok({result})}}}}").unwrap();
        if embedded.is_none() {
            code.push_str("use array_runtime::INPUT_SITE;\n");
        }
    }
}

fn refs(shape: &Shape) -> Vec<&str> {
    shape.iter().map(String::as_str).collect()
}

fn uses_as_id(steps: &[Step], target: usize) -> bool {
    steps
        .iter()
        .any(|node| matches!(node.op, Embedding(i) | CrossEntropy(i) if i == target))
}

/// One named result in logical row-major order. Scalars have an empty shape.
#[derive(Debug, Clone, PartialEq)]
pub struct RealOutput {
    pub name: String,
    pub shape: Vec<usize>,
    pub values: Vec<f64>,
}

/// A named array result that keeps its validated layout and backing storage.
#[derive(Clone, Debug)]
pub struct ArrayOutput<T> {
    pub name: String,
    pub view: array_view::ArrayView<T>,
}

impl Plan {
    fn output_views<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
    ) -> Result<Vec<ArrayOutput<T>>, ExecutionFailure> {
        if self.structured {
            return Err(
                "numeric field adapter requires flat outputs; use run for structured results"
                    .into(),
            );
        }
        let (slots, _) = self.execute_slots(xs, dims, true, false, &mut ())?;
        Ok(self
            .outputs
            .iter()
            .map(|(name, id)| ArrayOutput {
                name: name.clone(),
                view: slots[*id].0.clone(),
            })
            .collect())
    }
}
impl Program {
    pub(crate) fn array_call_bindings(&self) -> Vec<String> {
        self.arrays
            .as_ref()
            .map_or_else(Vec::new, |plan| plan.inferred_call_bindings().collect())
    }
    pub(crate) fn array_interface(&self) -> Option<(String, std::collections::BTreeSet<String>)> {
        let plan = self.arrays.as_ref()?;
        Some((
            plan.inferred_signature(),
            plan.guards
                .values()
                .flatten()
                .map(|check| check.describe(&plan.slots))
                .chain(plan.broadcast_conditions())
                .collect(),
        ))
    }

    /// Parse the tensor subset supported by the source-based execution service.
    pub fn parse_array(source: &str) -> Result<Option<Self>, String> {
        let code = crate::source::strip(source)?;
        if Evaluator::first(&code) != Evaluator::Array {
            return Ok(None);
        }
        Self::parse_routed(source, Evaluator::Array)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    /// Run a typed tensor plan on a flat row-major JSON input.
    pub fn run_array_json(
        &self,
        input: &serde_json::Value,
        dims: &str,
        inspect: bool,
    ) -> Result<serde_json::Value, ExecutionFailure> {
        let plan = self.arrays.as_ref().ok_or("expected array signature")?;
        let invalid = |error: serde_json::Error| {
            plan.input_failure("input", TensorFailure::precondition(error.to_string()))
        };
        if self.f32_inputs() {
            let xs: Vec<f32> = serde_json::from_value(input.clone()).map_err(invalid)?;
            plan.run_json(&xs, dims, inspect)
        } else if self.real_inputs() {
            let xs: Vec<f64> = serde_json::from_value(input.clone()).map_err(invalid)?;
            plan.run_json(&xs, dims, inspect)
        } else {
            let xs: Vec<i64> = serde_json::from_value(input.clone()).map_err(invalid)?;
            plan.or_exact(plan.run_json(&xs, dims, inspect), || {
                plan.run_json(&exact::whole(&xs), dims, inspect)
            })
        }
    }

    pub fn primitive_plan(&self) -> serde_json::Value {
        if let Some(plan) = &self.scalars {
            return self.graph.slot_catalogue(|i, _| plan.primitive(i));
        }
        match &self.arrays {
            None => self.graph.primitive_plan(),
            Some(plan) => self.graph.slot_catalogue(|i, _| plan.steps[i].primitive()),
        }
    }

    /// Whether the array evaluator runs the entry.
    #[doc(hidden)]
    pub fn array_inputs(&self) -> bool {
        self.arrays.is_some()
    }

    /// Why an entry outside the scalar backend refuses its input.
    #[doc(hidden)]
    pub fn input_refusal(&self, why: String) -> ExecutionFailure {
        match &self.arrays {
            Some(plan) => plan.input_failure("input", TensorFailure::precondition(why)),
            None => self.graph.input_refusal(why),
        }
    }

    /// The axes of every argument of an entry outside the scalar backend.
    #[doc(hidden)]
    pub fn input_axes(&self) -> Vec<Vec<String>> {
        match &self.arrays {
            Some(plan) => plan
                .inputs
                .iter()
                .map(|input| input.shape.clone())
                .collect(),
            None => vec![vec![self.input.axis()]],
        }
    }
    pub fn f32_inputs(&self) -> bool {
        self.arrays.as_ref().is_some_and(|p| p.inputs[0].single)
    }
    pub fn run_f32(&self, xs: &[f32], dims: &str) -> Result<String, String> {
        self.real_plan()?.evaluate(xs, dims, true, false)
    }
    pub fn inspect_f32(&self, xs: &[f32], dims: &str) -> Result<String, String> {
        self.real_plan()?.evaluate(xs, dims, false, true)
    }
    /// Return owned F32 output views in declaration order for a flat result.
    pub fn f32_output_views(
        &self,
        xs: &[f32],
        dims: &str,
    ) -> Result<Vec<ArrayOutput<f32>>, ExecutionFailure> {
        self.real_plan()?.output_views(xs, dims)
    }

    /// Return owned F64 output views in declaration order for a flat result.
    pub fn real_output_views(
        &self,
        xs: &[f64],
        dims: &str,
    ) -> Result<Vec<ArrayOutput<f64>>, ExecutionFailure> {
        self.real_plan()?.output_views(xs, dims)
    }

    /// Return owned Int output views in declaration order for a flat result.
    pub fn int_output_views(
        &self,
        xs: &[i64],
        dims: &str,
    ) -> Result<Vec<ArrayOutput<i64>>, ExecutionFailure> {
        self.arrays
            .as_ref()
            .ok_or("expected an array signature")?
            .output_views(xs, dims)
    }

    /// Return numeric fields in declaration order, without text formatting.
    pub fn real_outputs(&self, xs: &[f64], dims: &str) -> Result<Vec<RealOutput>, String> {
        Ok(self
            .real_output_views(xs, dims)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|output| RealOutput {
                name: output.name,
                shape: output.view.shape().to_vec(),
                values: output.view.iter().copied().collect(),
            })
            .collect())
    }
    pub fn real_inputs(&self) -> bool {
        self.arrays.as_ref().is_some_and(|p| p.inputs[0].real)
    }
    pub fn run_real(&self, xs: &[f64], dims: &str) -> Result<String, String> {
        self.real_plan()?.evaluate(xs, dims, true, false)
    }
    pub fn reference_real(&self, xs: &[f64], dims: &str) -> Result<String, String> {
        self.real_plan()?.evaluate(xs, dims, false, false)
    }
    pub fn inspect_real(&self, xs: &[f64], dims: &str) -> Result<String, String> {
        self.real_plan()?.evaluate(xs, dims, false, true)
    }

    pub fn run_f32_with_failure(
        &self,
        xs: &[f32],
        dims: &str,
        inspect: bool,
    ) -> Result<String, ExecutionFailure> {
        self.real_plan()?
            .evaluate_checked(xs, dims, !inspect, inspect)
    }

    pub fn run_real_with_failure(
        &self,
        xs: &[f64],
        dims: &str,
        inspect: bool,
    ) -> Result<String, ExecutionFailure> {
        self.real_plan()?
            .evaluate_checked(xs, dims, !inspect, inspect)
    }

    pub fn run_dims_with_failure(
        &self,
        xs: &[i64],
        dims: &str,
        inspect: bool,
    ) -> Result<String, ExecutionFailure> {
        self.arrays
            .as_ref()
            .ok_or("--dims requires an array signature")?
            .eval_checked(xs, dims, !inspect, inspect)
    }
    fn real_plan(&self) -> Result<&Plan, String> {
        self.arrays
            .as_ref()
            .filter(|p| p.inputs[0].real)
            .ok_or_else(|| {
                if self.input.sized || self.arrays.as_ref().is_some_and(|p| p.inputs[0].sized) {
                    "CUDA programs compute on F32 and F64 arrays, not on I64; use --target cpu".into()
                } else {
                    "expected F64 array signature".into()
                }
            })
    }
    pub(crate) fn array_types(&self) -> Result<String, String> {
        Ok(self
            .arrays
            .as_ref()
            .ok_or("missing array plan")?
            .describe(false))
    }
    pub fn run_dims(&self, xs: &[i64], dims: &str) -> Result<String, String> {
        self.arrays
            .as_ref()
            .ok_or("--dims requires an array signature")?
            .eval(xs, dims, true, false)
    }

    /// Runs the ordinary CPU array interpreter and replaces the recorder's
    /// metadata. Reference mode uses the materialized dispatch.
    pub fn run_array_observed(
        &self,
        input: ArrayInput<'_>,
        dims: &str,
        mode: crate::observe::Mode,
        recorder: &mut ArrayRecorder,
    ) -> Result<String, ExecutionFailure> {
        recorder.reset();
        self.run_array_recorded(input, dims, mode, recorder)
    }

    pub(crate) fn run_array_recorded(
        &self,
        input: ArrayInput<'_>,
        dims: &str,
        mode: crate::observe::Mode,
        recorder: &mut impl RecordArray,
    ) -> Result<String, ExecutionFailure> {
        let plan = self.arrays.as_ref().ok_or("expected CPU array plan")?;
        let fast = mode == crate::observe::Mode::Optimized;
        match input {
            ArrayInput::Int(xs) => {
                let words = plan.evaluate_recorded(xs, dims, fast, false, recorder);
                plan.or_exact(words, || {
                    plan.evaluate_checked(&exact::whole(xs), dims, false, false)
                })
            }
            ArrayInput::F32(xs) => plan.evaluate_recorded(xs, dims, fast, false, recorder),
            ArrayInput::F64(xs) => plan.evaluate_recorded(xs, dims, fast, false, recorder),
        }
    }

    pub(crate) fn array_coverage_inventory(
        &self,
        mode: crate::observe::Mode,
    ) -> Result<(ArrayPrecision, ArrayInventory), String> {
        use BoundaryCase::{Empty, Incompatible, Overflow, Singleton, Unaligned};
        let plan = self.arrays.as_ref().ok_or("expected CPU array plan")?;
        let precision = plan.precision();
        let mut inventory = ArrayInventory::default();
        inventory.add(ArraySite::Bind, "bind", &[], None);
        inventory.add(ArraySite::Input(0), "input", &[], None);
        let mut map_end = None;
        for (index, step) in plan.execution_boundaries() {
            let mapped = map_end.is_some_and(|end| index <= end);
            let exclusion = mapped.then_some("Inside a map interval; no independent counter.");
            if let Some(checks) = plan.guards.get(&index) {
                for guard in 0..checks.len() {
                    let cases: &[_] = if mapped { &[] } else { &[Incompatible] };
                    inventory.add(
                        ArraySite::Guard(index, guard),
                        "shape guard",
                        cases,
                        exclusion,
                    );
                }
            }
            let Some(step) = step else { break };
            let site = match step.op {
                Argument(i) => ArraySite::Input(i),
                _ => ArraySite::Step(index + 1),
            };
            if let Some(end) = map_end {
                if index == end {
                    inventory.add(site, "map result", &[Empty, Singleton], None);
                    map_end = None;
                } else {
                    inventory.add(site, step.operation(), &[], exclusion);
                }
                continue;
            }
            let cases: &[_] = match step.op {
                MapInput { end, .. } => {
                    map_end = Some(end);
                    inventory.add(
                        site,
                        step.operation(),
                        &[],
                        Some("The stacked map result owns the only physical interval."),
                    );
                    continue;
                }
                _ if mode == crate::observe::Mode::Optimized && step.shared_forward.is_some() => {
                    &[]
                }
                Sum | Reduce(_) | Contract(..) => &[Empty, Singleton, Overflow],
                Matmul(_)
                    if mode == crate::observe::Mode::Optimized
                        && precision == ArrayPrecision::Int64 =>
                {
                    &[Empty, Singleton, Incompatible, Unaligned, Overflow]
                }
                Matmul(_) => &[Empty, Singleton, Incompatible, Overflow],
                Attention(..) | Normalize(..) => &[Empty],
                _ => &[],
            };
            inventory.add(site, step.operation(), cases, None);
        }
        Ok((precision, inventory))
    }
    pub fn reference_dims(&self, xs: &[i64], dims: &str) -> Result<String, String> {
        self.arrays
            .as_ref()
            .ok_or("--dims requires an array signature")?
            .eval(xs, dims, false, false)
    }
    pub fn inspect_dims(&self, xs: &[i64], dims: &str) -> Result<String, String> {
        self.arrays
            .as_ref()
            .ok_or("--dims requires an array signature")?
            .eval(xs, dims, false, true)
    }
}

/// Report a kernel failure at its source location. Graph lines number the
/// linked source, so `prefix` is the mapped location the interpreter prints.
fn located(expr: String, site: &str, prefix: &str, line: &str, prefixed: bool) -> String {
    let location = if prefixed {
        format!("with_message_prefix({prefix})")
    } else {
        format!("with_json_message_affixes({prefix},\"\").with_display_line({line})")
    };
    format!("{expr}.map_err(|e|tensor_failure(e,{site},None).{location})")
}
