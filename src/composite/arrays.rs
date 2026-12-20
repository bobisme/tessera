//! Rank-aware elaboration of the pipeline graph. A symbol names one extent
//! everywhere in a signature, including separate operands and helper calls.
use super::*;
use crate::{ExecutionFailure, FailureClass};
use stages::Stage;
include!("arrays/runtime.rs");

impl TensorFailure {
    fn execution(self, operation: &str) -> ExecutionFailure {
        match self {
            Self::Overflow => ExecutionFailure::new(
                FailureClass::Arithmetic,
                operation,
                "array element count overflow",
            ),
            Self::Limit(count) => {
                ExecutionFailure::new(FailureClass::ResourceLimit, operation, self.to_string())
                    .with_counts("elements", count, LIMIT)
            }
            Self::Arithmetic(message) => {
                ExecutionFailure::new(FailureClass::Arithmetic, operation, message)
            }
            Self::Bounds(message) => {
                ExecutionFailure::new(FailureClass::Bounds, operation, message)
            }
            Self::Invalid(message) => message.into(),
        }
    }
}
include!("arrays/reverse.rs");
mod gpu;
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
struct Input {
    real: bool,
    single: bool,
    shape: Shape,
    range: Option<(i64, i64)>,
}
struct Step {
    src: usize,
    op: ArrayOp,
    line: usize,
    origin: Option<crate::SourceSpan>,
    call: Option<crate::SourceSpan>,
}
impl Step {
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
            Reshape(_) | Flatten => Rule::Reshape,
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
    steps: Vec<Step>,
    slots: Vec<Shape>,
    outputs: Vec<(String, usize)>,
    signature: Option<crate::SourceSpan>,
}
pub(crate) fn recognized(source: &str) -> bool {
    types::signature(source).is_some_and(|(_, _, sig)| {
        let lhs = sig.split('→').next().unwrap();
        lhs.contains('×')
            || matches!(lhs.split_whitespace().nth(1), Some("Real" | "F32" | "F64"))
            || source
                .split_once("einsum")
                .is_some_and(|(_, tail)| tail.trim_start().starts_with('['))
            || matches!(lhs.split_whitespace().next(), Some("Array" | "Matrix"))
            || source.split('→').skip(1).any(|s| {
                let s = s.trim_start();
                matches!(
                    &s[..crate::source::name_len(s)],
                    "reshape" | "sumAxis" | "swapAxes" | "transpose" | "flatten"
                )
            })
    })
}
fn axis(s: &str) -> Result<String, String> {
    if let Ok(n) = crate::source::natural(s) {
        volume(&[n])?;
        return Ok(n.to_string());
    }
    if crate::source::identifier(s) {
        return Ok(s.to_owned());
    }
    Err(format!("invalid extent '{s}'"))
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
    let dims: Vec<_> = match kind {
        "Vec" | "Matrix" => d.split_whitespace().collect(),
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
fn infer(op: &mut ArrayOp, a: &Shape, slots: &[Shape], inputs: &[Input]) -> Result<Shape, String> {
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
            d = vec![if let Ok(nums) = a
                .iter()
                .map(|x| x.parse::<usize>())
                .collect::<Result<Vec<_>, _>>()
            {
                volume(&nums)?.to_string()
            } else {
                a.join("*")
            }];
        }
        Reshape(new) => {
            for k in new.iter_mut() {
                if k == "_" {
                    continue;
                }
                *k = axis(k)?;
                if k.parse::<usize>().is_err() && !inputs.iter().any(|v| v.shape.contains(k)) {
                    return Err(format!("unknown reshape dimension {k}"));
                }
            }
            validate(new)?;
            let holes = new.iter().filter(|k| *k == "_").count();
            if holes > 1 {
                return Err("reshape allows only one inferred axis".into());
            }
            if holes == 1 {
                if new.iter().any(|k| k == "0") {
                    return Err("ambiguous reshape with zero and _".into());
                }
                let source = a
                    .iter()
                    .map(|s| s.parse::<usize>().ok())
                    .product::<Option<usize>>();
                let known = new
                    .iter()
                    .filter(|k| *k != "_")
                    .map(|s| s.parse::<usize>().ok())
                    .product::<Option<usize>>();
                let pos = new.iter().position(|s| s == "_").unwrap();
                if let (Some(total), Some(width)) = (source, known) {
                    if !total.is_multiple_of(width) {
                        return Err("reshape requires exact divisibility".into());
                    }
                    new[pos] = (total / width).to_string();
                } else {
                    d.clone_from(new);
                    let divisors = new
                        .iter()
                        .filter(|s| *s != "_")
                        .cloned()
                        .collect::<Vec<_>>();
                    d[pos] = if divisors.is_empty() {
                        a.join("*")
                    } else {
                        format!("({})/({})", a.join("*"), divisors.join("*"))
                    };
                    return Ok(d);
                }
            }
            let size = |s: &Shape| {
                s.iter()
                    .map(|x| x.parse::<usize>().ok())
                    .product::<Option<usize>>()
            };
            if let (Some(m), Some(n)) = (size(a), size(new))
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
    pub fn parse(source: &str) -> Result<(Graph, Self), String> {
        let (line, name, sig) = types::signature(source).ok_or("missing array signature")?;
        let (args, ret) = sig
            .split_once('→')
            .ok_or("expected array inputs → output")?;
        let inputs = args
            .split('×')
            .map(|s| shape(s, false))
            .collect::<Result<Vec<_>, _>>()?;
        if inputs.len() > 64 {
            return Err("expected at most 64 array inputs".into());
        }
        let real = inputs[0].real;
        let single = inputs[0].single;
        if inputs.iter().any(|i| i.real != real || i.single != single) {
            return Err("array inputs must share a numeric type and precision".into());
        }
        let body = source.lines().skip(line).collect::<Vec<_>>().join("\n");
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
        let (mut graph, ops) = parser::lower_graph(
            &format!("{}{body}", "\n".repeat(line)),
            true,
            Some(inputs.len()),
        )?;
        graph.set_source_spans(source);
        let mut slots = vec![inputs[0].shape.clone()];
        let mut steps = vec![];
        let mut differentiated = vec![false];
        for node in &graph.nodes {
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
                    ));
                }
            };
            if let Grad(loss) = op {
                if node.source >= inputs.len() {
                    return Err(format!(
                        "line {}: grad target must be an entry input",
                        node.line
                    ));
                }
                if differentiated[loss] {
                    return Err(format!(
                        "line {}: higher-order differentiation is unsupported",
                        node.line
                    ));
                }
            }
            let d = infer(&mut op, &slots[node.source], &slots, &inputs)
                .map_err(|e| format!("line {}: {e}", node.line))?;
            steps.push(Step {
                src: node.source,
                op,
                line: node.line,
                origin: node
                    .operation_span
                    .clone()
                    .or_else(|| graph.span(node.line)),
                call: node.call_span.clone(),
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
                && steps[..loss]
                    .iter()
                    .any(|node| matches!(node.op,Embedding(i)|CrossEntropy(i) if i==s.src))
            {
                return Err("token IDs are discrete and cannot be differentiated".into());
            }
        }
        let fields = if let Some(record) = ret
            .trim()
            .strip_prefix('⟨')
            .and_then(|s| s.strip_suffix('⟩'))
        {
            record
                .split('∥')
                .map(|f| f.split_once(':').ok_or("expected field: type"))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![("result", ret)]
        };
        if fields.len() != outputs.len() {
            return Err("wrong array output count".into());
        }
        for ((name, t), (key, id)) in fields.iter().zip(&outputs) {
            let annotation = shape(t, true)?;
            let expected = annotation.shape;
            let actual = &slots[*id];
            if name.trim() != key
                || annotation.real != real
                || annotation.single != single
                || expected.len() != actual.len()
                || expected.iter().zip(actual).any(|(l, r)| l != "_" && l != r)
            {
                return Err(format!(
                    "expected {}: {}, inferred {key}: {}",
                    name.trim(),
                    t.trim(),
                    label(actual).replacen(
                        "Int",
                        if single {
                            "F32"
                        } else if real {
                            "Real"
                        } else {
                            "Int"
                        },
                        1
                    )
                ));
            }
        }
        let signature = graph.span(line);
        Ok((
            graph,
            Self {
                inputs,
                steps,
                slots,
                outputs,
                signature,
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
    pub fn describe(&self, plan: bool) -> String {
        let real = self.inputs[0].real;
        let label = |d: &Shape| {
            label(d).replacen(
                "Int",
                if self.inputs[0].single {
                    "F32"
                } else if real {
                    "Real"
                } else {
                    "Int"
                },
                1,
            )
        };
        let args = self
            .inputs
            .iter()
            .map(|x| {
                let ty = types::Input {
                    range: x.range,
                    len: None,
                }
                .element();
                if real {
                    label(&x.shape)
                } else {
                    label(&x.shape).replacen("Int", &ty, 1)
                }
            })
            .collect::<Vec<_>>()
            .join(" × ");
        let result = if let [(name, id)] = self.outputs.as_slice()
            && name == "result"
        {
            label(&self.slots[*id])
        } else {
            format!(
                "⟨{}⟩",
                self.outputs
                    .iter()
                    .map(|(k, i)| format!("{k}: {}", label(&self.slots[*i])))
                    .collect::<Vec<_>>()
                    .join(" ∥ ")
            )
        };
        let mut text = format!("{args} → {result}\n  %0 : {}", label(&self.slots[0]));
        for (i, s) in self.steps.iter().enumerate() {
            let note = match s.op {
                Swap(..) if plan => " (stride view)",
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
        }
        text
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
        let (slots, mut out) = self.execute_slots(xs, dims, fast, trace)?;
        let fields = self
            .outputs
            .iter()
            .map(|(k, i)| format!("{k}: {}", slots[*i]))
            .collect::<Vec<_>>();
        write!(out, "⟨{}⟩", fields.join(", ")).unwrap();
        Ok(out)
    }
    fn execute_slots<T: Element>(
        &self,
        xs: &[T],
        dims: &str,
        fast: bool,
        trace: bool,
    ) -> Result<(Vec<Tensor<T>>, String), ExecutionFailure> {
        if self.inputs[0].real != (T::NAME != "Int") || self.inputs[0].single != (T::NAME == "F32")
        {
            return Err("array input element type mismatch".into());
        }
        fn refs(s: &Shape) -> Vec<&str> {
            s.iter().map(String::as_str).collect()
        }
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
        .map_err(|error| {
            let mut failure = error.execution("input_shape");
            failure.declaration = self.signature.clone().map(Box::new);
            failure
        })?;
        let mut pos = 0;
        let mut input =
            |i: usize| Tensor::input(xs, &mut pos, &axes[i], &env, self.inputs[i].range);
        let mut slots = vec![input(0)?];
        let mut gradients = BTreeMap::new();
        let mut out = String::new();
        if trace {
            writeln!(out, "%0 : {}{:?} = {}", T::NAME, slots[0].shape, slots[0]).unwrap()
        }
        for step in &self.steps {
            let x = &slots[step.src];
            let result = match &step.op {
                Grad(loss) => {
                    let adj = match gradients.entry(*loss) {
                        std::collections::btree_map::Entry::Vacant(e) => e.insert(reverse(
                            &slots.iter().collect::<Vec<_>>(),
                            &self.targets(*loss),
                            &self.rules(*loss),
                            fast,
                            trace.then_some(&mut out),
                        )?),
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    };
                    adj.get(step.src, x).map_err(Into::into)
                }
                Argument(i) => input(*i).map_err(Into::into),
                Embedding(i) => x.embedding(&slots[*i]).map_err(Into::into),
                CrossEntropy(i) => x.row_loss(Some(&slots[*i])).map_err(Into::into),
                Causal => x.row_loss(None).map_err(Into::into),
                Literal(x) => Tensor::new(vec![], vec![T::from_real(*x)]).map_err(Into::into),
                Normalize(i, layer) => x.normalize(*i, *layer).map_err(Into::into),
                Attention(k, v) => x
                    .attention(&slots[*k], &slots[*v], fast)
                    .map_err(Into::into),
                Contract(labels, out, b) => x
                    .contract(b.map(|i| &slots[i]), &refs(labels), out, fast)
                    .map_err(Into::into),
                Swap(a, b) => x.swap(*a, *b, fast).map_err(Into::into),
                Reduce(k) => x.reduce(*k, fast).map_err(Into::into),
                Matmul(b) => x.matmul(&slots[*b], fast).map_err(Into::into),
                Binary(op, b) => x.binary_checked(&slots[*b], op).map_err(|e| {
                    let operation = match *op {
                        "+" => "add",
                        "-" => "subtract",
                        "*" => "multiply",
                        "/" => "divide",
                        _ => unreachable!(),
                    };
                    e.execution(operation)
                }),
                Unary(op) => x.unary_checked(op).map_err(|e| e.execution(op)),
                Sum => x.sum_checked().map_err(|e| e.execution("sum")),
                Length => x.length().map_err(Into::into),
                Flatten => x.reshape(vec![x.data.len()]).map_err(Into::into),
                Reshape(d) => x.reshape_named(&refs(d), &env).map_err(Into::into),
                Transpose => unreachable!(),
            };
            let v = result.map_err(|mut e: ExecutionFailure| {
                e.message = format!("line {}: {e}", step.line);
                e.declaration = step.origin.clone().map(Box::new);
                e.call = step.call.clone().map(Box::new);
                e
            })?;
            if trace {
                writeln!(out, "%{} : {}{:?} = {v}", slots.len(), T::NAME, v.shape).unwrap()
            }
            slots.push(v);
        }
        Ok((slots, out))
    }
}

impl Plan {
    pub fn rust(&self, fast: bool) -> String {
        let mut code = String::from("#![allow(dead_code,unused_variables)]\nmod array_runtime{\n");
        let elem = if self.inputs[0].single {
            "f32"
        } else if self.inputs[0].real {
            "f64"
        } else {
            "i64"
        };
        writeln!(code, "pub type Scalar={elem};").unwrap();
        code.push_str(include_str!("arrays/runtime.rs"));
        if self.steps.iter().any(|s| matches!(s.op, Grad(_))) {
            code.push_str(include_str!("arrays/reverse.rs"));
        }
        let dims = self
            .inputs
            .iter()
            .map(|i| format!("&{:?}", i.shape))
            .collect::<Vec<_>>()
            .join(",");
        writeln!(code,"pub fn run(xs:&[Scalar],dims:&str)->ResultOf<String>{{let env=bind(&[{dims}],xs.len(),dims)?;let mut pos=0;").unwrap();
        for (i, input) in self.inputs.iter().enumerate() {
            writeln!(
                code,
                "let v{i}=Tensor::input(xs,&mut pos,&{:?},&env,{:?})?;",
                input.shape, input.range
            )
            .unwrap();
        }
        let mut generated = std::collections::BTreeSet::new();
        for (i, s) in self.steps.iter().enumerate() {
            let x = format!("v{}", s.src);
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
                        writeln!(
                            code,
                            "let adj{loss}=reverse(&[{refs}],&{:?},&[{rules}],{fast},None)?;",
                            self.targets(*loss)
                        )
                        .unwrap();
                    }
                    writeln!(code, "let v{}=adj{loss}.get({},&{x})?;", i + 1, s.src).unwrap();
                    continue;
                }
                Argument(_) => continue,
                Embedding(i) => format!("embedding(&v{i})"),
                CrossEntropy(i) => format!("row_loss(Some(&v{i}))"),
                Causal => "row_loss(None)".into(),
                Literal(x) => {
                    writeln!(
                        code,
                        "let v{}=Tensor::new(vec![],vec![{x:?}f64 as Scalar])?;",
                        i + 1
                    )
                    .unwrap();
                    continue;
                }
                Normalize(axis, layer) => format!("normalize({axis},{layer})"),
                Attention(k, v) => format!("attention(&v{k},&v{v},{fast})"),
                Contract(labels, out, b) => format!(
                    "contract({},&{labels:?},{out:?},{fast})",
                    b.map_or("None".into(), |i| format!("Some(&v{i})"))
                ),
                Swap(a, b) => format!("swap({a},{b},{fast})"),
                Reduce(k) => format!("reduce({k},{fast})"),
                Matmul(b) => format!("matmul(&v{b},{fast})"),
                Binary(op, b) => format!("binary(&v{b},{op:?})"),
                Unary(op) => format!("unary({op:?})"),
                Sum => "sum()".into(),
                Length => "length()".into(),
                Flatten => format!("reshape(vec![{x}.data.len()])"),
                Reshape(d) => format!("reshape_named(&{d:?},&env)"),
                Transpose => unreachable!(),
            };
            writeln!(
                code,
                "let v{}={x}.{expr}.map_err(|e|format!(\"line {}: {{e}}\"))?;",
                i + 1,
                s.line
            )
            .unwrap();
        }
        let fields = self
            .outputs
            .iter()
            .map(|(k, id)| format!("{k}: {{v{id}}}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(code, "Ok(format!({:?}))}}}}", format!("⟨{fields}⟩")).unwrap();
        code.push_str(r#"
use array_runtime::Scalar;
pub fn kernel(xs:&[Scalar])->Option<String>{array_runtime::run(xs,"").ok()}
pub fn kernel_dims(xs:&[Scalar],dims:&str)->Result<String,String>{array_runtime::run(xs,dims)}
fn main()->Result<(),String>{
    let args=std::env::args().skip(1).collect::<Vec<_>>();
    let dims=match args.as_slice(){[]=>"",[flag,d] if flag=="--dims"=>d,_=>return Err("expected --dims m=2,n=3".into())};
    let raw=std::io::read_to_string(std::io::stdin()).map_err(|e|e.to_string())?;
    let xs=raw.split_whitespace().map(|w|w.parse::<Scalar>()).collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    println!("{}",kernel_dims(&xs,dims)?);Ok(())
}
"#);
        code
    }
}

/// One named result in logical row-major order. Scalars have an empty shape.
#[derive(Debug, Clone, PartialEq)]
pub struct RealOutput {
    pub name: String,
    pub shape: Vec<usize>,
    pub values: Vec<f64>,
}
impl Program {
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
    /// Return numeric fields in declaration order, without text formatting.
    pub fn real_outputs(&self, xs: &[f64], dims: &str) -> Result<Vec<RealOutput>, String> {
        let p = self.real_plan()?;
        let (slots, _) = p
            .execute_slots(xs, dims, true, false)
            .map_err(|e| e.to_string())?;
        Ok(p.outputs
            .iter()
            .map(|(name, id)| {
                let v = &slots[*id];
                RealOutput {
                    name: name.clone(),
                    shape: v.shape.clone(),
                    values: v.values().collect(),
                }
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
