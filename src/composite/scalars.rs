//! Type-check scalar slots lowered by the pipeline parser.
use super::{Graph, Op, parser, stages::Stage, types};
use crate::{ExecutionFailure, FailureClass, SourceSpan, source};
use std::fmt::Write;

mod runtime;
pub(crate) use runtime::Unary;
use runtime::{Binary, Kind, Scalar};

impl Kind {
    fn parse(text: &str) -> Option<Self> {
        Some(match text.trim() {
            "Int" => Self::INT,
            "Real" | "F64" => Self::Real,
            "F32" => Self::F32,
            "Bool" => Self::Bool,
            "Unit" => Self::Unit,
            ty => Self::Int(Some(types::interval(ty)?)),
        })
    }

    fn accepts(self, actual: Self) -> bool {
        self == actual
            || match (self, actual) {
                (Self::INT, Self::Int(_)) => true,
                (Self::Int(Some((lo, hi))), Self::Int(Some((a, b)))) => a >= lo && b <= hi,
                _ => false,
            }
    }
}

impl Unary {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "not" => Self::Not,
            "toInt" => Self::ToInt,
            "toByte" => Self::ToByte,
            "toReal" => Self::ToReal,
            "toF32" => Self::ToF32,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Neg => "negate",
            Self::Not => "not",
            Self::ToInt => "toInt",
            Self::ToRange(..) => "toInt",
            Self::ToByte => "toByte",
            Self::ToReal => "toReal",
            Self::ToF32 => "toF32",
        }
    }

    fn kind(self, arg: Kind) -> Result<Kind, String> {
        if matches!(self, Self::Not) {
            return if arg == Kind::Bool {
                Ok(Kind::Bool)
            } else {
                Err(format!("not needs Bool, got {arg}"))
            };
        }
        if !arg.numeric() {
            return Err(format!("{} needs a number, got {arg}", self.name()));
        }
        Ok(match self {
            Self::Not => unreachable!(),
            Self::Neg if arg.integer() => Kind::INT,
            Self::Neg => arg,
            Self::ToInt => Kind::INT,
            Self::ToByte => Kind::BYTE,
            Self::ToRange(lo, hi) => Kind::Int(Some((lo, hi))),
            Self::ToReal => Kind::Real,
            Self::ToF32 => Kind::F32,
        })
    }
}

impl Binary {
    fn name(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "subtract",
            Self::Mul => "multiply",
            Self::Div => "divide",
            Self::Quotient => "quotient",
            Self::Equal | Self::Unequal => "equality",
        }
    }

    fn kind(self, a: Kind, b: Kind) -> Result<Kind, String> {
        if matches!(self, Self::Equal | Self::Unequal) {
            return if a == b || (a.integer() && b.integer()) {
                Ok(Kind::Bool)
            } else {
                Err(format!(
                    "equality needs operands of the same kind, got {a} and {b}"
                ))
            };
        }
        if matches!(self, Self::Quotient) {
            return if a.integer() && b.integer() {
                Ok(Kind::INT)
            } else {
                Err(format!("quotient needs integers, got {a} and {b}"))
            };
        }
        if !a.numeric() || !b.numeric() {
            return Err(format!("{} needs numbers, got {a} and {b}", self.name()));
        }
        match (a, b) {
            (Kind::F32, Kind::F32) => Ok(Kind::F32),
            (Kind::F32, _) | (_, Kind::F32) => Err(format!(
                "cannot mix typed {a} with {b}; use an explicit numeric conversion"
            )),
            (Kind::Int(_), Kind::Int(_)) if !matches!(self, Self::Div) => Ok(Kind::INT),
            _ => Ok(Kind::Real),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ScalarOp {
    Argument(usize),
    Constant(Scalar, Option<f32>),
    Unary(Unary),
    Binary(Binary, usize),
}

impl ScalarOp {
    pub(crate) fn literal(word: &str, negative: bool) -> Result<Self, &'static str> {
        let signed = if negative {
            format!("-{word}")
        } else {
            word.to_owned()
        };
        let (scalar, single) = if word.starts_with("0x")
            || word.starts_with("0X")
            || !word.contains(['.', 'e', 'E'])
        {
            let x = source::signed_int(&signed)?;
            let single = if negative && x == 0 { -0.0 } else { x as f32 };
            (Scalar::Int(x), single)
        } else {
            let x = source::real(word, negative)?;
            let single = signed
                .replace('_', "")
                .parse::<f32>()
                .map_err(|_| "invalid F32 literal")?;
            (Scalar::Real(x), single)
        };
        Ok(Self::Constant(scalar, Some(single)))
    }

    pub(crate) fn boolean(value: bool) -> Self {
        Self::Constant(Scalar::Bool(value), None)
    }

    pub(crate) fn unit() -> Self {
        Self::Constant(Scalar::Unit, None)
    }

    pub(crate) fn quotient(rhs: usize) -> Self {
        Self::Binary(Binary::Quotient, rhs)
    }

    pub(crate) fn equality(rhs: usize, equal: bool) -> Self {
        Self::Binary(
            if equal {
                Binary::Equal
            } else {
                Binary::Unequal
            },
            rhs,
        )
    }

    fn kind(&self, src: usize, slots: &[Kind], inputs: &[Kind]) -> Result<Kind, String> {
        Ok(match *self {
            Self::Argument(i) => inputs[i],
            Self::Constant(Scalar::Int(_), _) => Kind::INT,
            Self::Constant(Scalar::Real(_), _) => Kind::Real,
            Self::Constant(Scalar::F32(_), _) => Kind::F32,
            Self::Constant(Scalar::Bool(_), _) => Kind::Bool,
            Self::Constant(Scalar::Unit, _) => Kind::Unit,
            Self::Unary(op) => op.kind(slots[src])?,
            Self::Binary(op, rhs) => op.kind(slots[src], slots[rhs])?,
        })
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Argument(_) => "input",
            Self::Constant(..) => "literal",
            Self::Unary(op) => op.name(),
            Self::Binary(op, _) => op.name(),
        }
    }
}

struct Step {
    src: usize,
    op: ScalarOp,
    line: usize,
    origin: Option<SourceSpan>,
    call: Option<SourceSpan>,
}

pub(super) struct Plan {
    inputs: Vec<Kind>,
    slots: Vec<Kind>,
    steps: Vec<Step>,
    outputs: Vec<(String, usize)>,
    result_layout: crate::products::Layout<usize>,
    structured: bool,
    signature: Option<SourceSpan>,
}

pub(crate) fn recognized(source: &str) -> bool {
    types::signature(source).is_some_and(|(_, _, sig)| signature(sig))
}

pub(crate) fn signature(sig: &str) -> bool {
    sig.split_once('→').is_some_and(|(args, _)| {
        args.trim() == "()" || args.split('×').all(|arg| Kind::parse(arg).is_some())
    })
}

// Context can choose the precision of a literal used directly. Leave shared
// slots alone so another use cannot change an earlier operation's type.
fn specialize_f32(
    id: usize,
    uses: &[usize],
    steps: &mut [Step],
    slots: &mut [Kind],
) -> Result<(), String> {
    if let Some(step) = id.checked_sub(1).and_then(|i| steps.get_mut(i))
        && let ScalarOp::Constant(_, Some(value)) = step.op
        && uses[id] == 1
    {
        if !value.is_finite() {
            return Err(format!("line {}: literal outside F32 range", step.line));
        }
        step.op = ScalarOp::Constant(Scalar::F32(value), None);
        slots[id] = Kind::F32;
    }
    Ok(())
}

impl Plan {
    pub(super) fn primitive(&self, index: usize) -> Option<&'static crate::catalogue::Primitive> {
        let op = &self.steps[index].op;
        match op {
            ScalarOp::Constant(..) | ScalarOp::Argument(_) => None,
            _ => crate::catalogue::find(op.name()).next(),
        }
    }

    pub(super) fn parse(source: &str) -> Result<(Graph, Self), String> {
        let (line, name, sig) = types::signature(source).ok_or("missing scalar signature")?;
        let (args, ret) = sig
            .split_once('→')
            .ok_or("expected scalar inputs → output")?;
        let inputs = if args.trim() == "()" {
            vec![]
        } else {
            args.split('×')
                .map(|arg| {
                    Kind::parse(arg).ok_or_else(|| format!("expected scalar input type, got {arg}"))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        let body = source.lines().skip(line).collect::<Vec<_>>().join("\n");
        let entry = body
            .lines()
            .rev()
            .find(|s| s.starts_with(source::name_start) && s.contains('←'))
            .and_then(|s| s.split(['(', '←']).next())
            .map(str::trim);
        if entry != Some(name) {
            return Err(format!(
                "line {line}: signature must name the entry function"
            ));
        }
        let (mut graph, ops) =
            parser::lower_scalars(&format!("{}{body}", "\n".repeat(line)), inputs.len())?;
        graph.set_source_spans(source);
        let mut uses = vec![0; graph.nodes.len() + 1];
        for id in graph
            .names
            .iter()
            .map(|(_, _, id)| id)
            .chain(graph.outputs.iter().map(|(_, id)| id))
        {
            uses[*id] += 1;
        }
        let mut steps = Vec::with_capacity(graph.nodes.len());
        for node in &graph.nodes {
            let op = match node.op {
                Op::Stage(Stage::Array(i)) => ops[i].clone(),
                Op::Binary(op, b) => ScalarOp::Binary(
                    match op {
                        crate::Binary::Add => Binary::Add,
                        crate::Binary::Sub => Binary::Sub,
                        crate::Binary::Mul => Binary::Mul,
                        crate::Binary::Div => Binary::Div,
                    },
                    b,
                ),
                _ => {
                    return Err(format!(
                        "line {}: unsupported scalar operation {}",
                        node.line,
                        node.pipeline()
                    ));
                }
            };
            let src = node.source;
            uses[src] += 1;
            if let ScalarOp::Binary(_, rhs) = op {
                uses[rhs] += 1;
            }
            steps.push(Step {
                src,
                op,
                line: node.line,
                origin: node
                    .operation_span
                    .clone()
                    .or_else(|| graph.span(node.line)),
                call: node.call_span.clone(),
            });
        }
        let mut slots = vec![inputs.first().copied().unwrap_or(Kind::Unit)];
        for i in 0..steps.len() {
            let (previous, current) = steps.split_at_mut(i);
            let Step {
                src, ref op, line, ..
            } = current[0];
            if let ScalarOp::Binary(op, rhs) = op
                && !matches!(op, Binary::Quotient)
            {
                if slots[src] == Kind::F32 {
                    specialize_f32(*rhs, &uses, previous, &mut slots)?;
                } else if slots[*rhs] == Kind::F32 {
                    specialize_f32(src, &uses, previous, &mut slots)?;
                }
            }
            slots.push(
                op.kind(src, &slots, &inputs)
                    .map_err(|e| format!("line {line}: {e}"))?,
            );
        }
        let ret = ret.trim();
        let layout = graph.result_layout();
        let expected = crate::products::parse_type_with_unit(ret, true)?;
        let mut error = None;
        let mut leaves = graph.outputs.iter();
        if !layout.matches(&expected, &mut |id, ty| {
            let field = leaves.next();
            let Some(expected) = Kind::parse(ty) else {
                error = Some(format!(
                    "line {line}: expected scalar output type, got {ty}"
                ));
                return false;
            };
            if expected == Kind::F32
                && slots[*id] != Kind::F32
                && let Err(e) = specialize_f32(*id, &uses, &mut steps, &mut slots)
            {
                error = Some(e);
                return false;
            }
            let actual = slots[*id];
            if !expected.accepts(actual) {
                if graph.output_layout.is_none()
                    && let Some((key, _)) = field
                {
                    error = Some(format!(
                        "line {line}: expected {key}: {expected}, inferred {key}: {actual}"
                    ));
                }
                return false;
            }
            true
        }) {
            return Err(error.unwrap_or_else(|| {
                let inferred = layout.label(&|id| slots[*id].to_string());
                format!("line {line}: expected {ret}, inferred {inferred}")
            }));
        }
        let plan = Self {
            inputs,
            slots,
            steps,
            outputs: graph.outputs.clone(),
            result_layout: layout,
            structured: graph.output_layout.is_some(),
            signature: graph.span(line),
        };
        Ok((graph, plan))
    }

    pub(super) fn labels(&self) -> Vec<String> {
        self.slots.iter().map(ToString::to_string).collect()
    }

    pub(super) fn describe(&self) -> String {
        let inputs = if self.inputs.is_empty() {
            "()".into()
        } else {
            self.inputs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" × ")
        };
        let outputs = self.result_layout.label(&|id| self.slots[*id].to_string());
        let mut text = format!("{inputs} → {outputs}");
        for (i, kind) in self
            .slots
            .iter()
            .enumerate()
            .skip(usize::from(self.inputs.is_empty()))
        {
            write!(text, "\n  %{i} : {kind}").unwrap();
        }
        text
    }

    pub(super) fn run(
        &self,
        raw: &str,
        inspect: bool,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        let precondition = |message: String| {
            let mut failure = ExecutionFailure::new(FailureClass::Precondition, "input", message);
            failure.declaration = self.signature.clone().map(Box::new);
            failure
        };
        let words = raw.split_whitespace().collect::<Vec<_>>();
        if words.len() != self.inputs.len() {
            return Err(precondition(format!(
                "expected {} scalar arguments, got {}",
                self.inputs.len(),
                words.len()
            )));
        }
        let inputs = self
            .inputs
            .iter()
            .zip(words)
            .enumerate()
            .map(|(i, (&kind, word))| {
                runtime::input(kind, word)
                    .map_err(|e| precondition(format!("argument {}: {e}", i + 1)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut values = vec![inputs.first().copied().unwrap_or(Scalar::Unit)];
        let mut warnings = vec![];
        let mut output = String::new();
        for (i, step) in self.steps.iter().enumerate() {
            let lhs = values[step.src];
            let scalar = match step.op {
                ScalarOp::Argument(index) => Ok(inputs[index]),
                ScalarOp::Constant(x, _) => Ok(x),
                ScalarOp::Unary(op) => op.apply(lhs),
                ScalarOp::Binary(op, rhs) => op.apply(lhs, values[rhs], self.slots[i + 1], |x| {
                    warnings.push(runtime::warn(step.line, x));
                }),
            }
            .map_err(|e| {
                let mut failure =
                    ExecutionFailure::new(FailureClass::Arithmetic, step.op.name(), e);
                failure.declaration = step.origin.clone().map(Box::new);
                failure.call = step.call.clone().map(Box::new);
                failure
            })?;
            if inspect {
                writeln!(output, "%{} : {} = {scalar}", i + 1, self.slots[i + 1]).unwrap();
            }
            values.push(scalar);
        }
        output.push_str(&crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |id| values[*id].to_string(),
        ));
        Ok((output, warnings))
    }

    pub(super) fn rust(&self) -> String {
        let mut code = String::from(
            "#![allow(dead_code, unused_imports, unused_mut, unused_variables)]\nmod scalar {\n",
        );
        code.push_str(include_str!("scalars/runtime.rs"));
        code.push_str(
            "\npub fn kernel_with_warnings(raw: &str) -> Result<(String, Vec<String>), String> {\n",
        );
        code.push_str("let words = raw.split_whitespace().collect::<Vec<_>>();\n");
        let n = self.inputs.len();
        writeln!(code, "if words.len() != {n} {{ return Err(format!(\"expected {n} scalar arguments, got {{}}\", words.len())); }}").unwrap();
        for (i, kind) in self.inputs.iter().enumerate() {
            writeln!(code, "let arg{i} = input(Kind::{kind:?}, words[{i}]).map_err(|e| format!(\"argument {}: {{e}}\"))?;", i + 1).unwrap();
        }
        if self.inputs.is_empty() {
            code.push_str("let v0 = Scalar::Unit;\n");
        } else {
            code.push_str("let v0 = arg0;\n");
        }
        code.push_str("let mut warnings = Vec::new();\n");
        for (i, step) in self.steps.iter().enumerate() {
            let src = step.src;
            let line = step.line;
            let kind = self.slots[i + 1];
            let expr = match step.op {
                ScalarOp::Argument(index) => format!("arg{index}"),
                ScalarOp::Constant(Scalar::F32(x), _) => format!("Scalar::F32({x:?}f32)"),
                ScalarOp::Constant(x, _) => format!("Scalar::{x:?}"),
                ScalarOp::Unary(op) => format!(
                    "Unary::{op:?}.apply(v{src}).map_err(|e| format!(\"line {line}: {{e}}\"))?"
                ),
                ScalarOp::Binary(op, rhs) => format!(
                    "Binary::{op:?}.apply(v{src}, v{rhs}, Kind::{kind:?}, |x| warnings.push(warn({line}, x))).map_err(|e| format!(\"line {line}: {{e}}\"))?"
                ),
            };
            writeln!(code, "let v{} = {expr};", i + 1).unwrap();
        }
        let fields = crate::products::render_outputs(
            &self.outputs,
            self.structured.then_some(&self.result_layout),
            |id| format!("{{v{id}}}"),
        );
        writeln!(code, "Ok((format!({:?}), warnings))\n}}\n}}", fields).unwrap();
        code.push_str(
            r#"
pub use scalar::kernel_with_warnings;
pub fn kernel(raw: &str) -> Option<String> {
    kernel_with_warnings(raw).ok().map(|(output, _)| output)
}
fn main() -> Result<(), String> {
    if std::env::args_os().len() != 1 {
        return Err("scalar kernels take arguments from stdin".into());
    }
    let raw = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
    let (output, warnings) = kernel_with_warnings(&raw)?;
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    println!("{output}");
    Ok(())
}
"#,
        );
        code
    }
}
