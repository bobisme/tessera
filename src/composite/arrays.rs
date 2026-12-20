//! Rank-aware elaboration of the pipeline graph. A symbol names one extent
//! everywhere in a signature, including separate operands and helper calls.
use super::*;
use crate::array_view::{self, LIMIT};
use crate::observe::arrays::{
    ArrayFallback, ArrayGuard, ArrayInput, ArrayPath, ArrayPrecision, ArrayRecorder, ArraySite,
    RecordArray, SelectPath,
};
use crate::{ExecutionFailure, FailureClass, SourceSpan, parser::ArrayCallEvent};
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
mod groups;
pub use groups::{
    ArrayRecord, GradientSlot, GroupGradient, GroupedGradient, GroupedProgram, InputGroup,
    TensorLeaf,
};
type Shape = Vec<String>;

#[derive(Clone, Debug)]
pub(crate) enum ArrayOp {
    Argument(usize),
    Grad(usize),
    Embedding(usize),
    CrossEntropy(usize),
    Causal,
    Literal(f64),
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
            Swap(..) | Slice(..) | Compact | Reduce(_) | Matmul(_) | Contract(..)
            | Attention(..) | Normalize(..) => ArrayPath::NotEntered,
            _ => ArrayPath::Direct,
        }
    }
}
struct Input {
    real: bool,
    single: bool,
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
            if self.single {
                "F32"
            } else if self.real {
                "Real"
            } else {
                "Int"
            },
            1,
        )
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
    shared_forward: Option<usize>,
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
            Grad(_) | Argument(_) | Reshape(_) | Transpose => return None,
            Literal(x) => return Some(format!("Tensor::new(vec![],vec![{x:?}f64 as Scalar])")),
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

    fn operation(&self) -> &str {
        match self.op {
            Argument(_) => "input",
            Literal(_) => "literal",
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
            Argument(_) | Literal(_) => return None,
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
            Literal(_) => Rule::Constant,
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
pub(super) struct Plan {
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
}
pub(crate) fn recognized(source: &str) -> bool {
    types::signature(source).is_some_and(|(line, _, sig)| {
        let lhs = sig.split('→').next().unwrap();
        lhs.contains('×')
            || lhs.split_whitespace().next() == Some("Vec") && lhs.contains('*')
            || matches!(lhs.split_whitespace().nth(1), Some("Real" | "F32" | "F64"))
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
                                .is_some_and(|(args, _)| array_inputs(args))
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
    })
}
pub(crate) fn array_inputs(input: &str) -> bool {
    input.split('×').all(|ty| {
        matches!(
            ty.split_whitespace().next(),
            Some("Vec" | "Matrix" | "Array")
        )
    })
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
    if output && matches!(s.trim(), "Int" | "Real" | "F32" | "F64") {
        return Ok(Input {
            real: s.trim() != "Int",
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
    let range = if matches!(el, "Int" | "Real" | "F32" | "F64") {
        None
    } else if output {
        return Err("array outputs require Int or Real elements".into());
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
        real: matches!(el, "Real" | "F32" | "F64"),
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
fn broadcast(a: &Shape, b: &Shape) -> Result<Shape, String> {
    let mut d = vec!["1".to_owned(); a.len().max(b.len())];
    for s in [a, b] {
        for (slot, k) in d.iter_mut().rev().zip(s.iter().rev()) {
            if k == "1" {
                continue;
            }
            if slot != "1" && slot != k {
                return Err(format!("cannot broadcast {a:?} with {b:?}"));
            }
            slot.clone_from(k);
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
                return Err("this operation requires Real (F64)".into());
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
        return Err("operation requires Real arrays".into());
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
                return Err("grad requires a scalar Real objective".into());
            }
        }
        Argument(i) => d = inputs[*i].shape.clone(),
        Literal(_) => d.clear(),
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
        Binary(_, b) => d = broadcast(a, &slots[*b])?,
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

    pub fn parse(source: &str) -> Result<(Graph, Self), ExecutionFailure> {
        let (line, name, sig) = types::signature(source).ok_or("missing array signature")?;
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
        } = parser::lower_arrays(
            &padded,
            inputs.len(),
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
            let mut op = match node.op {
                Op::Stage(Stage::Array(i)) => ops[i].clone(),
                Op::Sum => Sum,
                Op::Length => Length,
                Op::Binary(crate::Binary::Add, b) => Binary("+", b),
                Op::Binary(crate::Binary::Sub, b) => Binary("-", b),
                Op::Binary(crate::Binary::Mul, b) => Binary("*", b),
                Op::Abs => Unary("abs"),
                Op::Sign => Unary("sign"),
                _ => {
                    return Err(format!(
                        "line {}: unsupported array operation {}",
                        node.line,
                        node.pipeline()
                    )
                    .into());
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
            let mut d = infer(
                &mut op,
                &slots[node.source],
                &slots,
                inputs,
                !reshape_axes.is_empty(),
            )
            .map_err(|e| format!("line {}: {e}", node.line))?;
            for axis in &mut d {
                if let Some(known) = refined.get(axis) {
                    axis.clone_from(known);
                }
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
            annotation.real == real
                && annotation.single == single
                && annotation.shape.len() == actual.len()
                && annotation
                    .shape
                    .iter()
                    .zip(actual)
                    .all(|(l, r)| l == "_" || refined.get(l).unwrap_or(l) == r)
        }) {
            let kind = if single {
                "F32"
            } else if real {
                "Real"
            } else {
                "Int"
            };
            let inferred = result_layout.label(&|id| label(&slots[*id]).replacen("Int", kind, 1));
            return Err(format!(
                "expected {}, inferred {inferred}",
                entry.result.label(&Input::label)
            )
            .into());
        }
        guards.retain(|_, checks| !checks.is_empty());
        let input_names = parameters[name].iter().map(ToString::to_string).collect();
        Ok((
            graph,
            Self {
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
        let ty = if self.inputs[0].single {
            "F32"
        } else if self.inputs[0].real {
            "Real"
        } else {
            "Int"
        };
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
                Reshape(_) => " (check element count)",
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
    pub(super) fn eval(&self, xs: &[i64], dims: &str, fast: bool, trace: bool) -> ResultOf<String> {
        self.evaluate(xs, dims, fast, trace)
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
        ) -> Value {
            if value.data.is_empty() {
                return Value::Array(vec![]);
            }
            match value.shape.get(axis) {
                None => json!(value.data[offset]),
                Some(n) => Value::Array(
                    (0..*n)
                        .map(|i| tensor(value, axis + 1, offset + i * value.strides[axis]))
                        .collect(),
                ),
            }
        }

        fn product(layout: &Layout<usize>, leaf: &impl Fn(usize) -> Value) -> Value {
            match layout {
                Layout::Leaf(i) => leaf(*i),
                Layout::Record(fields) => Value::Object(
                    fields
                        .iter()
                        .map(|(key, child)| (key.clone(), product(child, leaf)))
                        .collect(),
                ),
                Layout::Tuple(items) => {
                    Value::Array(items.iter().map(|child| product(child, leaf)).collect())
                }
            }
        }

        let (slots, _) = self.execute_slots(xs, dims, !inspect, false, &mut ())?;
        let leaf = |i| tensor(&slots[i], 0, 0);
        let fields: Vec<_> = match &self.result_layout {
            Layout::Record(fields) if self.structured => fields
                .iter()
                .map(|(key, field)| (key.clone(), product(field, &leaf)))
                .collect(),
            layout if self.structured => vec![("result".into(), product(layout, &leaf))],
            _ => self
                .outputs
                .iter()
                .map(|(key, i)| (key.clone(), leaf(*i)))
                .collect(),
        };
        let trace: Vec<_> = if inspect {
            slots
                .iter()
                .enumerate()
                .map(|(i, slot)| {
                    let expression = self
                        .steps
                        .get(i.wrapping_sub(1))
                        .map_or("input", Step::operation);
                    json!({
                        "expression":expression,
                        "type":format!("{}{:?}", T::NAME, slot.shape),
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
        let mut gradients = BTreeMap::new();
        let mut out = String::new();
        if trace {
            writeln!(out, "%0 : {}{:?} = {}", T::NAME, slots[0].shape, slots[0]).unwrap()
        }
        for (index, step) in self.execution_boundaries() {
            let extent = |slot: usize, axis: usize| slots[slot].shape[axis];
            self.check_guards_recorded(index, &extent, recorder)?;
            let Some(step) = step else { break };
            if fast && let Some(from) = step.shared_forward {
                let reused = recorder.measure(
                    ArraySite::Step(index + 1),
                    precision,
                    ArrayPath::Reused { from },
                    |_| Ok::<_, ExecutionFailure>(slots[from].clone()),
                )?;
                slots.push(reused);
                continue;
            }
            let site = match step.op {
                Argument(i) => ArraySite::Input(i),
                _ => ArraySite::Step(index + 1),
            };
            let x = &slots[step.src];
            let v = recorder.measure(site, precision, step.op.initial_path(), |path| {
                let result = match &step.op {
                    Grad(loss) => {
                        let adj = match gradients.entry(*loss) {
                            std::collections::btree_map::Entry::Vacant(e) => {
                                e.insert(self.reverse_at(
                                    &slots,
                                    *loss,
                                    &self.targets(*loss),
                                    fast,
                                    trace.then_some(&mut out),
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
                    Normalize(i, layer) => x.normalize_path(*i, *layer, path),
                    Attention(k, v) => x.attention_path(&slots[*k], &slots[*v], fast, path),
                    Contract(labels, out, b) => {
                        x.contract_path(b.map(|i| &slots[i]), &refs(labels), out, fast, path)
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
                    Transpose => unreachable!(),
                };
                result.map_err(|e| step.failure(e))
            })?;
            if trace {
                writeln!(out, "%{} : {}{:?} = {v}", slots.len(), T::NAME, v.shape).unwrap()
            }
            slots.push(v);
        }
        Ok((slots, out))
    }

    fn reverse_at<T: Element>(
        &self,
        slots: &[Tensor<T>],
        loss: usize,
        targets: &[usize],
        fast: bool,
        trace: Option<&mut String>,
        site: Option<&Step>,
    ) -> Result<Adjoints, ExecutionFailure> {
        reverse(
            &slots.iter().collect::<Vec<_>>(),
            targets,
            &self.rules(loss),
            fast,
            trace,
        )
        .map_err(|error| {
            let origin = error
                .backward_slot()
                .map(|slot| &self.steps[slot - 1])
                .or(site);
            match origin {
                Some(origin) => origin.failure(error),
                None => self.input_failure("grad", error),
            }
        })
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
    ) -> String {
        let mut code = String::from("#![allow(dead_code,unused_variables)]\n");
        super::native::runtime(&mut code);
        code.push_str("\nmod array_view {\n");
        code.push_str(include_str!("../array_view.rs"));
        code.push_str("\n}\n");
        let input_site = sites.site("input", self.signature.clone(), None);
        let shape_site = sites.site("input_shape", self.signature.clone(), None);
        writeln!(code, "const INPUT_SITE: Site = {input_site};\nmod array_runtime {{\nuse super::{{FailureClass, INPUT_SITE, NativeFailure, Site, array_view}};\nuse array_view::LIMIT;\nconst SHAPE_SITE: Site = {shape_site};").unwrap();
        code.push_str(PATH_RUNTIME);
        if observed {
            code.push_str(include_str!("../observe/array_recording.rs"));
            code.push_str(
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
        let elem = if self.inputs[0].single {
            "f32"
        } else if self.inputs[0].real {
            "f64"
        } else {
            "i64"
        };
        writeln!(code, "pub type Scalar={elem};").unwrap();
        code.push_str(include_str!("arrays/runtime.rs"));
        code.push_str(include_str!("arrays/failure.rs"));
        code.push_str(
            r#"
fn tensor_failure(error: TensorFailure, site: Site, line: Option<usize>) -> NativeFailure {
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
        if self.steps.iter().any(|s| matches!(s.op, Grad(_))) {
            code.push_str(include_str!("arrays/reverse.rs"));
        }
        let dims = self
            .inputs
            .iter()
            .map(|i| format!("&{:?}", i.shape))
            .collect::<Vec<_>>()
            .join(",");
        let precision = self.precision();
        let measured = |site, initial, expr: String| {
            if observed {
                format!(
                    "recorder.measure(ArraySite::{site:?},ArrayPrecision::{precision:?},ArrayPath::{initial:?},|path|{expr})"
                )
            } else {
                expr
            }
        };
        if observed {
            code.push_str(
                "pub fn run(xs:&[Scalar],dims:&str)->Result<String,NativeFailure>{run_recorded(xs,dims,&mut ())}\n\
                pub fn run_observed(xs:&[Scalar],dims:&str,recorder:&mut ArrayRecorder)->Result<String,NativeFailure>{\
                    recorder.reset();run_recorded(xs,dims,recorder)}\n\
                fn run_recorded(xs:&[Scalar],dims:&str,recorder:&mut impl RecordArray)->Result<String,NativeFailure>{\n",
            );
        } else {
            code.push_str("pub fn run(xs:&[Scalar],dims:&str)->Result<String,NativeFailure>{\n");
        }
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
        let mut generated = std::collections::BTreeSet::new();
        let step_site = |s: &Step| sites.site(s.operation(), s.origin.clone(), s.call.clone());
        let path = if observed { "path" } else { "&mut ()" };
        for (i, step) in self.execution_boundaries() {
            if let Some(checks) = self.guards.get(&i) {
                for (guard, check) in checks.iter().enumerate() {
                    let work = measured(
                        ArraySite::Guard(i, guard),
                        ArrayPath::Direct,
                        check.rust(sites),
                    );
                    writeln!(code, "{work}?;").unwrap();
                }
            }
            let Some(s) = step else { break };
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
            let typed = |expr| format!("{expr}.map_err(|e|tensor_failure(e,{site},Some({line})))");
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
                            .map(|s| format!("({}, {})", step_site(s), s.line))
                            .collect::<Vec<_>>()
                            .join(",");
                        let reverse = format!(
                            "reverse(&[{refs}],&{:?},&[{rules}],{fast},None).map_err(|e|{{let (site,line)=e.backward_slot().map_or(({site},{line}),|slot|[{origins}][slot-1]);tensor_failure(e,site,Some(line))}})",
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
                Embedding(i) => format!("embedding(&v{i})"),
                CrossEntropy(i) => format!("row_loss(Some(&v{i}))"),
                Causal => "row_loss(None)".into(),
                Literal(x) => {
                    let literal = at_step(typed(format!(
                        "Tensor::new(vec![],vec![{x:?}f64 as Scalar])"
                    )));
                    writeln!(code, "let v{slot}={literal}?;").unwrap();
                    continue;
                }
                Normalize(axis, layer) => format!("normalize_path({axis},{layer},{path})"),
                Attention(k, v) => format!("attention_path(&v{k},&v{v},{fast},{path})"),
                Contract(labels, out, b) => format!(
                    "contract_path({},&{labels:?},{out:?},{fast},{path})",
                    b.map_or("None".into(), |i| format!("Some(&v{i})"))
                ),
                Swap(a, b) => format!("swap_path({a},{b},{fast},{path})"),
                Slice(axis, start, end) => format!("slice_path({axis},{start},{end},{path})"),
                Compact => format!("compact_path({path})"),
                Reduce(k) => format!("reduce_path({k},{fast},{path})"),
                Matmul(b) => format!("matmul_path(&v{b},{fast},{path})"),
                Binary(op, b) => format!("binary_checked(&v{b},{op:?})"),
                Unary(op) => format!("unary_checked({op:?})"),
                Sum => format!("sum_checked_path({path})"),
                Length => "length()".into(),
                Flatten => format!("reshape(vec![{x}.len()])"),
                Reshape(d) if !s.reshape_axes.is_empty() => {
                    calls::rust_bindings(&s.reshape_axes, &mut code);
                    format!("reshape_named(&{d:?},&local)")
                }
                Reshape(d) => format!("reshape_named(&{d:?},&env)"),
                Transpose => unreachable!(),
            };
            let work = at_step(typed(format!("{x}.{expr}")));
            writeln!(code, "let v{slot}={work}?;").unwrap();
        }
        let result = crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |id| format!("{{v{id}}}"),
        );
        writeln!(code, "Ok(format!({result:?}))}}}}").unwrap();
        if observed {
            code.push_str(
                "pub use array_runtime::{ArrayFallback,ArrayGuard,ArrayPath,ArrayPrecision,ArrayRecord,ArrayRecorder,ArraySite};\n\
                pub fn kernel_dims_observed(xs:&[Scalar],dims:&str,recorder:&mut ArrayRecorder)->Result<String,NativeFailure>{\
                    array_runtime::run_observed(xs,dims,recorder)}\n",
            );
        }
        code.push_str(r#"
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
        let xs = raw.split_whitespace().map(str::parse::<Scalar>).collect::<Result<Vec<_>,_>>()
            .map_err(|e| INPUT_SITE.fail(FailureClass::Precondition, e.to_string()))?;
        array_runtime::run(&xs, dims)
    })
}
"#);
        code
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
                .collect(),
        ))
    }

    /// Parse the tensor subset supported by the source-based execution service.
    pub fn parse_array(source: &str) -> Result<Option<Self>, String> {
        let code = crate::source::strip(source)?;
        if !recognized(&code) || super::scalars::recognized(&code) {
            return Ok(None);
        }
        Self::parse(source).map(Some)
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
            plan.run_json(&xs, dims, inspect)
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

    /// Return owned Real output views in declaration order for a flat result.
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
            .evaluate_checked(xs, dims, !inspect, inspect)
    }
    fn real_plan(&self) -> Result<&Plan, String> {
        self.arrays
            .as_ref()
            .filter(|p| p.inputs[0].real)
            .ok_or("expected Real array signature".into())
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
        let plan = self.arrays.as_ref().ok_or("expected CPU array plan")?;
        let fast = mode == crate::observe::Mode::Optimized;
        match input {
            ArrayInput::Int(xs) => plan.evaluate_recorded(xs, dims, fast, false, recorder),
            ArrayInput::F32(xs) => plan.evaluate_recorded(xs, dims, fast, false, recorder),
            ArrayInput::F64(xs) => plan.evaluate_recorded(xs, dims, fast, false, recorder),
        }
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

mod specializations;

mod products;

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
