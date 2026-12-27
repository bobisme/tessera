//! One array operation as a step of a function that has more than arrays, such
//! as `x @ y` beside a text (bn-1xn3u).
//!
//! Type inference asks [`ArrayOp::step_kind`]. It gives the lengths names and
//! asks [`infer`], so the rules and most messages are those of an array program.
//! Afterwards each step becomes a call of an array helper of one line, which the
//! compiler writes here. Steps with the same operation, constants, item type and
//! ranks share one. A failure never shows the helper: [`ArrayCall::at_call`]
//! gives it the place of the step.
use super::{
    ArrayOp::{self, *},
    Input, Plan, Shape,
    bridge::ArrayCall,
    infer,
};
use crate::{ExecutionFailure, SourceSpan, composite::scalars::Kind, modules::Linked, types};
use std::collections::BTreeMap;

/// Starts the name of a length that no type says.
const UNKNOWN: char = '?';

/// Where the body of the helper is.
const BODY: &str = "line 2: ";

/// What a failure of a step says about its place and operation.
pub(crate) struct Origin {
    pub(crate) source: String,
    operation: &'static str,
}

/// An array argument: the name of its item type, its item type and its lengths.
type Operand<'a> = (&'static str, Kind, &'a [Option<usize>]);

/// The arguments of a step: the name of their item type, that type, and the
/// lengths of each.
type Operands<'a> = (&'static str, Kind, Vec<&'a [Option<usize>]>);

fn array<'a>(name: &str, kind: &'a Kind) -> Result<Operand<'a>, String> {
    let Kind::Dense(cell, shape) = kind else {
        let mut item = kind;
        while let Kind::Seq(inner) = item {
            item = inner;
        }
        return Err(match kind {
            Kind::Seq(_) if matches!(
                    item,
                    Kind::Int(_) | Kind::I64 | Kind::U8 | Kind::Real | Kind::F32
                ) || matches!(item, Kind::Dense(..)) => {
                format!("{name} cannot take a Seq, got {kind}; use stack to convert the Seq")
            }
            Kind::Real if name == "exp" => {
                "exp needs an array of numbers here, got F64; for one number, write `use std.math as math` and call `math.exp`".into()
            }
            _ => format!("{name} needs an array of numbers, got {kind}"),
        });
    };
    let (label, cell) = match &**cell {
        Kind::Int(_) => ("Int", Kind::Int(None)),
        Kind::I64 => ("I64", Kind::I64),
        Kind::Real => ("F64", Kind::Real),
        Kind::F32 => ("F32", Kind::F32),
        Kind::U8 => return Err(types::NO_U8.into()),
        _ => return Err(format!("{name} needs an array of numbers, got {kind}")),
    };
    Ok((label, cell, shape))
}

impl ArrayOp {
    /// The name in the catalogue.
    pub(crate) fn step_name(&self) -> &'static str {
        match self {
            Matmul(_) => "matmul",
            Transpose => "transpose",
            Swap(..) => "swapAxes",
            Reduce(_) => "sumAxis",
            Contract(..) => "einsum",
            Normalize(_, true) => "layerNorm",
            Normalize(_, false) => "softmax",
            Unary(name) => name,
            Flatten => "flatten",
            Reshape(_) => "reshape",
            Slice(..) => "sliceAxis",
            Compact => "compact",
            _ => unreachable!("not a step of a scalar function"),
        }
    }

    /// Name every axis of the arguments. Equal names are equal lengths.
    fn step_axes(&self, ranks: &[usize]) -> Vec<Shape> {
        let plain = |rank: usize| (0..rank).map(|axis| format!("axis{axis}")).collect();
        match self {
            Matmul(_) => {
                let axes = |last: [&str; 2], rank: usize| {
                    let batch = (2..rank).map(|axis| format!("batch{axis}"));
                    let last = last.into_iter().skip(2usize.saturating_sub(rank));
                    batch.chain(last.map(str::to_owned)).collect()
                };
                vec![
                    axes(["rows", "inner"], ranks[0]),
                    axes(["inner", "columns"], ranks[1]),
                ]
            }
            Contract(labels, ..) => (labels.iter().zip(ranks))
                .map(|(label, &rank)| {
                    if label.len() == rank {
                        label.chars().map(String::from).collect()
                    } else {
                        plain(rank)
                    }
                })
                .collect(),
            _ => ranks.iter().map(|&rank| plain(rank)).collect(),
        }
    }

    /// The item type of the arguments, and their lengths.
    fn step_arrays<'a>(&self, args: &[&'a Kind]) -> Result<Operands<'a>, String> {
        let name = self.step_name();
        let arrays = args.iter().map(|kind| array(name, kind));
        let arrays = arrays.collect::<Result<Vec<_>, _>>()?;
        let (label, cell, _) = arrays[0].clone();
        if arrays.iter().any(|(other, ..)| *other != label) {
            let [a, b] = [args[0], args[1]];
            return Err(format!(
                "{name} needs arrays that share a numeric type and precision, got {a} and {b}"
            ));
        }
        Ok((
            label,
            cell,
            arrays.into_iter().map(|(.., shape)| shape).collect(),
        ))
    }

    fn step_shape(&self, label: &str, shapes: &[Shape]) -> Result<Shape, String> {
        let input = Input {
            real: matches!(label, "F64" | "F32"),
            single: label == "F32",
            sized: label == "I64",
            shape: shapes[0].clone(),
            range: None,
        };
        infer(&mut self.clone(), &shapes[0], shapes, &[input], false)
    }

    /// The type of the result.
    pub(crate) fn step_kind(&self, args: &[&Kind]) -> Result<Kind, String> {
        let (label, cell, lengths) = self.step_arrays(args)?;
        if let Reshape(axes) = self {
            let mut names = axes.iter().flat_map(|axis| axis.split('*'));
            // Types do not keep the names of lengths yet (bn-1xn3u, slice 3).
            if let Some(name) = names.find(|name| *name != "_" && name.parse::<usize>().is_err()) {
                return Err(format!(
                    "reshape takes numbers and _ here, not the length '{name}'; a function of arrays only can use it: f(a: Matrix Int m n) → Matrix Int n m ← a → reshape [n, m]"
                ));
            }
        }
        let ranks: Vec<_> = lengths.iter().map(|shape| shape.len()).collect();
        let axes = self.step_axes(&ranks);
        let named = || (axes.iter().flatten()).zip(lengths.iter().copied().flatten());
        let mut known = BTreeMap::new();
        for (name, length) in named() {
            if let Some(length) = length {
                known.entry(name).or_insert(*length);
            }
        }
        // One length that is not known has to equal the other, and does so
        // when the program runs.
        let mut lengths = named().map(|(name, length)| match length.or(known.get(name).copied()) {
            Some(length) => length.to_string(),
            None => format!("{UNKNOWN}{name}"),
        });
        let shapes: Vec<Shape> = (ranks.iter())
            .map(|&rank| lengths.by_ref().take(rank).collect())
            .collect();
        if let (Matmul(_), [2, 1]) = (self, ranks.as_slice()) {
            return Err(
                "matmul needs two matrices; for a matrix and a vector, write einsum[ij,j→i](a, b)"
                    .into(),
            );
        }
        let shape = self.step_shape(label, &shapes).map_err(|mut why| {
            for name in axes.iter().flatten() {
                why = why.replace(&format!("{UNKNOWN}{name}"), "_");
            }
            why
        })?;
        if shape.is_empty() {
            return Ok(cell);
        }
        let shape = shape.iter().map(|length| length.parse().ok()).collect();
        Ok(Kind::Dense(cell.into(), shape))
    }

    /// The helper that does the work of a step with these arguments.
    pub(crate) fn step_source(&self, args: &[&Kind]) -> Result<String, String> {
        let (label, _, lengths) = self.step_arrays(args)?;
        let ranks: Vec<_> = lengths.iter().map(|shape| shape.len()).collect();
        let axes = self.step_axes(&ranks);
        let result = self.step_shape(label, &axes)?;
        let ty = |shape: &Shape| match shape.as_slice() {
            [] => label.to_owned(),
            shape => {
                // A product or a quotient of lengths is worked out by the step.
                let plain = |axis: &String| match axis.contains(['*', '/', '(']) {
                    true => "_".to_owned(),
                    false => axis.clone(),
                };
                let shape: Vec<_> = shape.iter().map(plain).collect();
                format!("Array {label} [{}]", shape.join(", "))
            }
        };
        let body = match self {
            Matmul(_) => "left @ right".into(),
            Transpose => "left → transpose".into(),
            Swap(i, j) => format!("left → swapAxes {i} {j}"),
            Reduce(axis) => format!("left → sumAxis {axis}"),
            Slice(axis, start, end) => format!("left → sliceAxis {axis} {start} {end}"),
            Reshape(axes) => format!("left → reshape [{}]", axes.join(", ")),
            Compact | Flatten => format!("left → {}", self.step_name()),
            Normalize(axis, _) => format!("left → {} {axis}", self.step_name()),
            Contract(labels, out, _) => {
                let args = ["left", "right"][..labels.len()].join(", ");
                format!("einsum[{}→{out}]({args})", labels.join(","))
            }
            _ => format!("{}(left)", self.step_name()),
        };
        let inputs = axes.iter().map(ty).collect::<Vec<_>>().join(" × ");
        let names = ["left", "right"][..axes.len()].join(", ");
        Ok(format!(
            "step : {inputs} → {}\nstep({names}) ← {body}\n",
            ty(&result)
        ))
    }
}

impl ArrayCall {
    /// The call that a step becomes. `source` is its [`ArrayOp::step_source`].
    pub(crate) fn step(op: &ArrayOp, source: String) -> Result<Self, String> {
        let (_, plan) = Plan::parse(&source).map_err(String::from)?;
        Ok(Self {
            name: op.step_name().into(),
            linked: Linked::generated(source.clone()),
            plan,
            step: Some(Origin {
                source,
                operation: op.step_name(),
            }),
        })
    }

    /// The operation, if this is a step.
    pub(crate) fn operation(&self) -> Option<&'static str> {
        self.step.as_ref().map(|step| step.operation)
    }

    /// Whether both do the same work, and say the same when they fail.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let source = |call: &Self| call.step.as_ref().map(|step| step.source.clone());
        std::ptr::eq(self, other) || self.step.is_some() && source(self) == source(other)
    }

    /// Take the helper out of a failure of a step, and the line inside of it.
    pub(crate) fn name_failure(&self, failure: &mut ExecutionFailure) {
        let Some(step) = &self.step else {
            return;
        };
        let crossing = format!("array crossing to {}: ", self.name);
        if let Some(lengths) = failure.message.strip_prefix(&crossing) {
            let rule = match step.operation {
                "matmul" => "matmul requires equal batch and inner dimensions",
                _ => "einsum dimension mismatch",
            };
            failure.message = format!("{rule}: {lengths}");
            failure.operation = Some(step.operation.into());
        } else if let Some(message) = failure.message.strip_prefix(BODY) {
            failure.message = message.into();
        }
    }

    /// A failure inside of the call, as the scalar step on `line` reports it.
    pub(crate) fn at_call(
        &self,
        mut failure: ExecutionFailure,
        line: usize,
        invocation: Option<SourceSpan>,
        caller: Option<SourceSpan>,
    ) -> ExecutionFailure {
        if self.step.is_none() {
            return Self::at_scalar_call(failure, invocation, caller);
        }
        self.name_failure(&mut failure);
        failure.message = format!("line {line}: {}", failure.message);
        failure.declaration = invocation.map(Box::new);
        failure.call = caller.map(Box::new);
        failure.related = [].into();
        failure
    }
}
