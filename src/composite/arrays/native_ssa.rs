//! Verified whole-buffer kernels and their ordered private-ABI binding.
#![allow(dead_code)] // Machine-backend launcher is a separate integration.

use super::*;
use crate::composite::native_entry::{invalid_ssa, unsupported};
use crate::modules::Linked;
use crate::native_ssa as ssa;
use crate::native_ssa::launcher::array_wire::{
    Check, Extent, Layout, MAX_FIELDS, ViewAxis, ViewFactor,
};
use crate::native_ssa::storage::Contracts;
use crate::products::Printed;
use crate::composite::beyond::Beyond;

mod bind;
mod fusion;
mod gradient;
pub(in crate::composite) mod helper;
mod kernel;
mod launcher;
mod map;
mod reshape;
mod shared;
#[cfg(test)]
mod tests;
mod vector;
#[path = "../../../runtime/native_cpu/launcher_views.rs"]
mod view_ops;

pub(crate) use bind::{DenseInput, InputLayout};

enum Source<'a> {
    Ranked(&'a Plan),
    Vector(&'a Graph, types::Input),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kernel {
    Literal(ssa::Constant),
    Length,
    Sum,
    SumAxis {
        axis: usize,
    },
    Positive,
    Matmul,
    /// Copy the weight row named by each integer-valued F32 token ID.
    Embedding,
    /// Swapping an axis with itself is a fresh logical-order copy (`compact`).
    SwapAxes {
        axes: [usize; 2],
        rank: usize,
    },
    Binary {
        math: ssa::Math,
        dense: [bool; 2],
        rank: usize,
    },
    /// Checked binary64 `exp` of each element in logical order.
    Exp {
        rank: usize,
    },
    /// One, zero or minus one for each element, which cannot fail. The language
    /// has no sign of a single number.
    Sign,
    /// Checked magnitude of each element in logical order.
    Abs {
        rank: usize,
    },
    /// Checked square root of each element in logical order.
    Sqrt {
        rank: usize,
    },
}

struct Stage {
    kernel: Kernel,
    operands: Vec<usize>,
    sites: kernel::Sites,
    function: ssa::FunctionId,
    /// The site of this stage's failure in the fused kernel that includes it.
    fused: Option<ssa::SiteId>,
    /// What this stage's own kernel implies about its function.
    signature: ssa::Signature,
}

enum StepAction {
    Input(usize),
    Flatten(usize),
    Reshape {
        source: usize,
        axes: Vec<ViewAxis>,
    },
    Slice {
        source: usize,
        axis: usize,
        start: usize,
        end: usize,
    },
    /// Checked leading prefix of a rank-one vector (`take count`). It
    /// fails before any later stage when the source is shorter.
    Take {
        source: usize,
        count: usize,
    },
    Run(Stage),
    /// A kernel with metadata-described buffers: contraction, normalization,
    /// attention, a whole reverse pass, or most vector operations.
    Layout(gradient::LayoutStage),
    /// Another gradient computed by the `Layout` stage of an earlier step.
    Result {
        stage: usize,
        result: usize,
    },
    /// Run the steps up to `end` once per item of the source's first axis.
    Each(map::Each),
    /// Close the map that `start` opened, stacking this slot of every item.
    Stack {
        start: usize,
        result: usize,
    },
}

pub(crate) struct NativeArray<'a> {
    source: Source<'a>,
    linked: Option<&'a Linked>,
    module: ssa::Module,
    element: ssa::Scalar,
    steps: Vec<StepAction>,
    /// The first published slot; `fields[0].1`.
    result: usize,
    /// Published `(name, slot)` pairs in stock rendering order.
    fields: Vec<(String, usize)>,
    /// The text around the fields of a nested result.
    around: Option<Vec<String>>,
    /// Top-level clauses checked by the packaged launcher at the entry
    /// boundary: preconditions after input admission, before any stage,
    /// and promises on published slots before anything is published.
    contracts: Vec<crate::contract::ClauseTemplate>,
    /// Storage modes of every `Layout` kernel, from its argument roles.
    storage: Contracts,
    kernels: shared::Kernels<'a>,
    /// Begins the names of its functions in a module that has others.
    prefix: String,
}

/// The values that stock output prints, each of them a whole slot.
fn published_fields(
    outputs: &[(String, usize)],
    layout: Option<&crate::products::Layout<usize>>,
    kind: &str,
) -> Result<Printed, ExecutionFailure> {
    let printed = crate::products::printed(outputs, layout);
    let named = printed.values.iter().all(|(name, _)| !name.is_empty());
    if !named || !(1..=MAX_FIELDS).contains(&printed.values.len()) {
        return Err(unsupported(
            "entry",
            format!("the result of a program over {kind} needs 1 to {MAX_FIELDS} arrays or numbers"),
        ));
    }
    Ok(printed)
}

pub(crate) struct BoundArray<'entry, 'plan> {
    entry: &'entry NativeArray<'plan>,
    binding: bind::InputBinding,
}

/// Flatten in this order for the private ABI: `operands` from `run`, the
/// fresh private destination buffer if `capacity` is present, then `scalars`.
/// Buffer operands represent exactly their logical initialized extent.
pub(crate) struct Invocation {
    pub(crate) function: ssa::FunctionId,
    pub(crate) element: ssa::Scalar,
    pub(crate) shape: Vec<usize>,
    pub(crate) capacity: Option<usize>,
    pub(crate) scalars: Vec<ssa::Constant>,
    /// Shapes of a `Layout` stage's private zeroed buffers, passed between
    /// the operands and `scalars`. Reply with every buffer, in this order.
    pub(crate) buffers: Vec<Vec<usize>>,
}

pub(crate) enum KernelReply<T> {
    Success {
        value: T,
        written: Option<usize>,
    },
    Buffers(Vec<T>),
    Failed {
        site: ssa::SiteId,
        lane: Option<i64>,
    },
}

impl<'a> NativeArray<'a> {
    pub(in crate::composite) fn ranked(
        plan: &'a Plan,
        linked: Option<&'a Linked>,
    ) -> Result<Self, ExecutionFailure> {
        let fields = published_fields(
            &plan.outputs,
            plan.structured.then_some(&plan.result_layout),
            "arrays",
        )?;
        let shapes = plan.inputs.iter().map(|input| &input.shape);
        if shapes.chain(&plan.slots).any(|shape| shape.len() > 8) {
            return Err(unsupported(
                "entry",
                "native arrays require rank at most eight",
            ));
        }
        let element = match plan.precision() {
            ArrayPrecision::Int64 => ssa::Scalar::I64,
            ArrayPrecision::Float32 => ssa::Scalar::F32,
            ArrayPrecision::Float64 => ssa::Scalar::F64,
        };
        let mut entry = Self::new(Source::Ranked(plan), linked, element, fields);
        for (index, step) in plan.steps.iter().enumerate() {
            if let Argument(input) = step.op {
                entry.steps.push(StepAction::Input(input));
                continue;
            }
            if matches!(step.op, Flatten) {
                if plan.slots[step.src].is_empty() {
                    return Err(
                        entry.refuse(index, "scalar flatten needs scalar-buffer adaptation")
                    );
                }
                entry.steps.push(StepAction::Flatten(step.src));
                continue;
            }
            if let Reshape(axes) = &step.op {
                if plan.slots[step.src].is_empty() || plan.slots[index + 1].is_empty() {
                    return Err(
                        entry.refuse(index, "scalar reshape needs scalar-buffer adaptation")
                    );
                }
                let axes = axes.iter().map(|axis| reshape::bind_axis(plan, step, index, axis))
                    .collect::<Option<Vec<_>>>().ok_or_else(|| entry.refuse(index, "reshape axes require fixed dimensions, one inferred axis, dimensions of the entry, or direct prior shape witnesses"))?;
                entry.steps.push(StepAction::Reshape {
                    source: step.src,
                    axes,
                });
                continue;
            }
            if let Slice(axis, start, end) = step.op {
                entry.steps.push(StepAction::Slice {
                    source: step.src,
                    axis,
                    start,
                    end,
                });
                continue;
            }
            if let MapInput { end, .. } = step.op {
                let each = entry.each(plan, index, end)?;
                entry.steps.push(StepAction::Each(each));
                continue;
            }
            if let Map { input, result } = step.op {
                entry.steps.push(StepAction::Stack {
                    start: input - 1,
                    result,
                });
                continue;
            }
            if let Grad(loss) = step.op {
                entry.reverse_layout(plan, index, loss)?;
                continue;
            }
            if entry.forward_layout(plan, index)? {
                continue;
            }
            let (kernel, args) = ranked_kernel(plan, index, element)
                .map_err(|reason| entry.refuse(index, reason))?;
            // A scalar tensor already holds its sum except for F64 signed
            // zero: the reference starts at +0 and performs one addition.
            let scalar_sum = matches!(kernel, Kernel::Sum) && plan.slots[step.src].is_empty();
            entry.add_stage(index, kernel, args, scalar_sum)?;
        }
        entry.check_kernels()?;
        if !entry.storage.is_empty() {
            // Refuse before any artifact exists if a tape read or an adjoint
            // write could leave its buffer or reach a borrowed primal.
            gradient::verify_kernels(&entry.module, &entry.storage)?;
        }
        Ok(entry)
    }

    pub(in crate::composite) fn vector(
        graph: &'a Graph,
        input: types::Input,
        linked: Option<&'a Linked>,
    ) -> Result<Self, ExecutionFailure> {
        let fields = published_fields(&graph.outputs, graph.output_layout.as_ref(), "vectors")?;
        let mut entry = Self::new(
            Source::Vector(graph, input),
            linked,
            ssa::Scalar::I64,
            fields,
        );
        let refuse_contract = |message: String| {
            let failure = unsupported("contract", message);
            match linked {
                Some(linked) => linked.execution_failure(failure),
                None => failure,
            }
        };
        entry.contracts = graph
            .contract_templates(crate::native_ssa::launcher::array_wire::DETAIL)
            .map_err(refuse_contract)?;
        if let Some(clause) = entry.contracts.iter().find(|clause| {
            !clause.requires && !entry.fields.iter().any(|&(_, slot)| slot == clause.slot)
        }) {
            return Err(refuse_contract(format!(
                "{}: native vectors check promises on published fields only",
                clause.text
            )));
        }
        for (index, node) in graph.nodes.iter().enumerate() {
            let src = node.source;
            if let Op::Take(count) = node.op {
                // A view needs no kernel; the launcher and in-process
                // binder check the source extent in plan order.
                entry.steps.push(StepAction::Take { source: src, count });
                continue;
            }
            let (kernel, args) = match node.op {
                Op::Positive => (Kernel::Positive, vec![src]),
                Op::Length => (Kernel::Length, vec![src]),
                Op::Sum if node.ty == Ty::Int => (Kernel::Sum, vec![src]),
                Op::Binary(op, rhs) if matches!(node.ty, Ty::Int | Ty::Vector) => {
                    let math = match op {
                        crate::Binary::Add => ssa::Math::Add,
                        crate::Binary::Sub => ssa::Math::Sub,
                        crate::Binary::Mul => ssa::Math::Mul,
                        crate::Binary::Div => unreachable!("vector division returns F64"),
                    };
                    let dense = [src, rhs].map(|slot| graph.ty(slot) == Ty::Vector);
                    let rank = usize::from(node.ty == Ty::Vector);
                    (Kernel::Binary { math, dense, rank }, vec![src, rhs])
                }
                _ => {
                    entry.vector_layout(graph, index)?;
                    continue;
                }
            };
            entry.add_stage(index, kernel, args, false)?;
        }
        entry.check_kernels()?;
        if !entry.storage.is_empty() {
            gradient::verify_kernels(&entry.module, &entry.storage)?;
        }
        Ok(entry)
    }

    fn new(
        source: Source<'a>,
        linked: Option<&'a Linked>,
        element: ssa::Scalar,
        printed: Printed,
    ) -> Self {
        let Printed {
            values: fields,
            around,
        } = printed;
        Self {
            source,
            linked,
            module: ssa::Module::default(),
            element,
            steps: Vec::new(),
            result: fields[0].1,
            fields,
            around,
            contracts: Vec::new(),
            storage: Contracts::new(),
            kernels: shared::Kernels::default(),
            prefix: String::new(),
        }
    }

    fn add_stage(
        &mut self,
        index: usize,
        operation: Kernel,
        operands: Vec<usize>,
        scalar_sum: bool,
    ) -> Result<(), ExecutionFailure> {
        let stage = self.stage(index, operation, operands, scalar_sum, "")?;
        self.steps.push(StepAction::Run(stage));
        Ok(())
    }

    fn stage(
        &mut self,
        index: usize,
        operation: Kernel,
        operands: Vec<usize>,
        scalar_sum: bool,
        suffix: &str,
    ) -> Result<Stage, ExecutionFailure> {
        let plain = kernel::Plain {
            kernel: operation,
            element: self.element,
            scalar_sum,
            operation: self.site(index).0,
        };
        let (function, sites) = self.plain_kernel(index, &plain, suffix)?;
        Ok(Stage {
            function,
            kernel: operation,
            operands,
            sites,
            fused: None,
            signature: plain.signature(),
        })
    }

    /// Items of a map run in the packaged launcher only.
    fn refuse_maps(&self) -> Result<(), ExecutionFailure> {
        if self.steps.iter().any(|s| matches!(s, StepAction::Each(_))) {
            return Err(unsupported(
                "run",
                "the in-process kernel runner does not run maps",
            ));
        }
        Ok(())
    }

    fn site(&self, index: usize) -> (&'static str, Option<SourceSpan>, Option<SourceSpan>) {
        match self.source {
            Source::Ranked(plan) => {
                let step = &plan.steps[index];
                (step.operation(), step.origin.clone(), step.call.clone())
            }
            Source::Vector(graph, _) => {
                let node = &graph.nodes[index];
                (
                    node.op.operation(),
                    node.operation_span
                        .clone()
                        .or_else(|| graph.span(node.line)),
                    node.call_span.clone(),
                )
            }
        }
    }

    fn remap(&self, error: ExecutionFailure) -> ExecutionFailure {
        match self.linked {
            Some(source) => source.execution_failure(error),
            None => error,
        }
    }

    fn refuse(&self, index: usize, reason: &str) -> ExecutionFailure {
        let (name, declaration, call) = self.site(index);
        let mut failure = unsupported(
            name,
            format!("native SSA does not lower '{name}': {reason}"),
        );
        failure.declaration = declaration.map(Box::new);
        failure.call = call.map(Box::new);
        self.remap(failure)
    }

    pub(crate) fn verified(&self) -> Result<ssa::Verified<'_>, ExecutionFailure> {
        self.module.verify().map_err(invalid_ssa)
    }

    pub(crate) fn bind_flat(
        &self,
        count: usize,
        dims: &str,
    ) -> Result<BoundArray<'_, 'a>, ExecutionFailure> {
        self.refuse_maps()?;
        if !self.contracts.is_empty() {
            // Clauses are entry-boundary checks over published values. Only
            // the packaged launcher can see them; never run without them.
            return Err(unsupported(
                "contract",
                "the in-process kernel runner does not check contract clauses",
            ));
        }
        let refused = match self.source {
            Source::Ranked(plan) => plan.inputs.iter().any(|input| input.range.is_some()),
            Source::Vector(_, input) => {
                input.range.is_some()
                    || (self.steps.iter()).any(|step| matches!(step, StepAction::Layout(_)))
            }
        };
        if refused {
            return Err(unsupported(
                "run",
                "the in-process kernel runner does not check refined inputs \
                 or run vector layout stages",
            ));
        }
        let binding = match self.source {
            Source::Ranked(plan) => {
                bind::InputBinding::flat(plan, count, dims).map_err(|error| self.remap(error))?
            }
            Source::Vector(_, input) => {
                if !dims.is_empty() {
                    return Err(unsupported(
                        "input_shape",
                        "native integer vectors do not accept dimension bindings",
                    ));
                }
                if let Some(expected) = input.len
                    && count != expected
                {
                    return Err(ExecutionFailure::new(
                        FailureClass::Precondition,
                        "input",
                        format!("expected length {expected}, got {count}"),
                    )
                    .with_counts("elements", count, expected));
                }
                volume_checked(&[count]).map_err(|error| error.execution("input_shape"))?;
                bind::InputBinding {
                    inputs: vec![InputLayout {
                        shape: vec![count],
                        elements: 0..count,
                    }],
                    env: Bindings::new(),
                }
            }
        };
        Ok(BoundArray {
            entry: self,
            binding,
        })
    }

    pub(crate) fn bind_shaped(
        &self,
        inputs: &[DenseInput<'_>],
    ) -> Result<BoundArray<'_, 'a>, ExecutionFailure> {
        self.refuse_maps()?;
        let binding = match self.source {
            Source::Ranked(plan) => {
                bind::InputBinding::shaped(plan, inputs).map_err(|error| self.remap(error))?
            }
            Source::Vector(..) => {
                let [input] = inputs else {
                    return Err(unsupported(
                        "input_shape",
                        "native integer vectors require one input view",
                    ));
                };
                let layout =
                    bind::dense_layout(input, 8).map_err(|error| error.execution("input_shape"))?;
                let [len] = layout.shape.as_slice() else {
                    return Err(unsupported(
                        "input_shape",
                        "native integer vector input must have rank one",
                    ));
                };
                self.bind_flat(*len, "")?;
                bind::InputBinding {
                    inputs: vec![layout],
                    env: Bindings::new(),
                }
            }
        };
        Ok(BoundArray {
            entry: self,
            binding,
        })
    }

    fn array_failure(&self, index: usize, error: TensorFailure) -> ExecutionFailure {
        let Source::Ranked(plan) = self.source else {
            unreachable!("ranked step");
        };
        self.remap(plan.steps[index].failure(error))
    }

    fn vector_failure(&self, index: usize, mut failure: ExecutionFailure) -> ExecutionFailure {
        let Source::Vector(graph, _) = self.source else {
            unreachable!("vector step");
        };
        let node = &graph.nodes[index];
        if let Op::Binary(op, rhs) = node.op {
            failure.message = format!("{op:?} %{} %{rhs}: {failure}", node.source);
        }
        self.remap(graph.operation_failure(node, failure))
    }

    /// Which number can leave 64 bits in a step, if it computes with words.
    fn beyond(&self, index: usize) -> Option<Beyond> {
        match self.source {
            Source::Ranked(plan) => {
                (self.element == ssa::Scalar::I64).then(|| Beyond::sized(plan.inputs[0].sized))
            }
            Source::Vector(graph, _) => (!matches!(graph.nodes[index].ty, Ty::Real | Ty::Reals))
                .then(|| Beyond::sized(graph.is_i64(index + 1))),
        }
    }

    /// The words for the numbers of a step whose arithmetic overflows. What
    /// follows them in a message, such as an index, stays.
    fn beyond_says(&self, index: usize, overflow: &'static str) -> &'static str {
        self.beyond(index)
            .map_or(overflow, |beyond| beyond.says(overflow))
    }

    /// The failure of arithmetic, with the class for its numbers.
    fn beyond_class(&self, index: usize, mut failure: ExecutionFailure) -> ExecutionFailure {
        if let Some(beyond) = self.beyond(index) {
            failure.class = beyond.class(failure.class);
        }
        failure
    }

    /// The located interpreter failure for `take count` on `len` elements.
    fn take_failure(&self, index: usize, count: usize, len: usize) -> ExecutionFailure {
        self.vector_failure(index, Op::take_failure(count, len))
    }

    /// The interpreter's failure for a bad token ID. It names no position.
    fn token_failure(&self, index: usize) -> ExecutionFailure {
        self.array_failure(index, TensorFailure::bounds("invalid token ID"))
    }

    fn arithmetic_failure(
        &self,
        index: usize,
        kernel: Kernel,
        lane: usize,
        accumulation: bool,
    ) -> ExecutionFailure {
        let failure = match self.source {
            Source::Ranked(plan) => {
                if matches!(kernel, Kernel::Matmul) {
                    // The private reply includes the cell lane. The Rust
                    // diagnostic has no index for matrix arithmetic.
                    let reason = match (self.element, accumulation) {
                        (ssa::Scalar::I64, false) => "matmul product overflow",
                        (ssa::Scalar::I64, true) => "matmul sum overflow",
                        _ => "non-finite matrix product",
                    };
                    let reason = self.beyond_says(index, reason);
                    let failure = self.array_failure(index, TensorFailure::arithmetic(reason));
                    return self.beyond_class(index, failure);
                }
                let reason = match (kernel, &plan.steps[index].op) {
                    (Kernel::Sum, Reduce(axis)) => Kernel::SumAxis { axis: *axis },
                    _ => kernel,
                }
                .indexed_failure_reason();
                self.array_failure(
                    index,
                    TensorFailure::ArithmeticAt {
                        reason: self.beyond_says(index, reason),
                        index: lane,
                    },
                )
            }
            Source::Vector(graph, _) => {
                let message = match kernel {
                    Kernel::Sum => self.beyond_says(index, "sum overflow (i64)").into(),
                    Kernel::Binary { .. } => {
                        let words = self.beyond_says(index, "integer overflow");
                        format!("{words} at index {lane}")
                    }
                    _ => unreachable!("kernel has no arithmetic failure"),
                };
                self.vector_failure(index, graph.nodes[index].op.arithmetic_failure(message))
            }
        };
        self.beyond_class(index, failure)
    }

    fn prepare(
        &self,
        index: usize,
        stage: &Stage,
        shapes: &[Vec<usize>],
    ) -> Result<Invocation, ExecutionFailure> {
        let mut scalars = vec![];
        let (shape, capacity) = match stage.kernel {
            Kernel::Positive => (vec![], Some(shapes[stage.operands[0]][0])),
            Kernel::SumAxis { axis } => {
                let input = &shapes[stage.operands[0]];
                let mut shape = input.clone();
                let depth = shape.remove(axis);
                let inner = volume_checked(&input[axis + 1..])
                    .map_err(|error| self.array_failure(index, error))?;
                let count =
                    volume_checked(&shape).map_err(|error| self.array_failure(index, error))?;
                scalars.extend([count, depth, inner].map(|n| ssa::Constant::I64(n as i64)));
                (shape, Some(count))
            }
            Kernel::Embedding => {
                let &[rows, width] = shapes[stage.operands[0]].as_slice() else {
                    return Err(protocol_error());
                };
                let &[tokens] = shapes[stage.operands[1]].as_slice() else {
                    return Err(protocol_error());
                };
                // The reference bounds the result before reading any ID.
                let shape = vec![tokens, width];
                let count =
                    volume_checked(&shape).map_err(|error| self.array_failure(index, error))?;
                scalars.extend([rows, width, tokens].map(|n| ssa::Constant::I64(n as i64)));
                (shape, Some(count))
            }
            Kernel::Matmul => {
                let left = &shapes[stage.operands[0]];
                let right = &shapes[stage.operands[1]];
                // Check the same runtime conditions as Tensor::matmul_path,
                // even when the typed plan proved them symbolically.
                let mismatch = || {
                    self.array_failure(index, TensorFailure::bounds("matmul dimension mismatch"))
                };
                let (Some((batch, &[rows, depth])), Some((rhs_batch, &[inner, columns]))) =
                    (left.split_last_chunk::<2>(), right.split_last_chunk::<2>())
                else {
                    return Err(mismatch());
                };
                if batch != rhs_batch || depth != inner {
                    return Err(mismatch());
                }
                let mut shape = left.clone();
                *shape.last_mut().expect("matrix rank") = columns;
                let count =
                    volume_checked(&shape).map_err(|error| self.array_failure(index, error))?;
                let batch = volume_checked(batch).expect("bound matrix batch");
                scalars.extend([batch, rows, depth, columns].map(|n| ssa::Constant::I64(n as i64)));
                (shape, Some(count))
            }
            Kernel::SwapAxes { axes: [a, b], .. } => {
                let input = &shapes[stage.operands[0]];
                let mut shape = input.clone();
                let mut strides = array_view::strides(input);
                shape.swap(a, b);
                strides.swap(a, b);
                let count =
                    volume_checked(&shape).map_err(|error| self.array_failure(index, error))?;
                scalars.push(ssa::Constant::I64(count as i64));
                for (&extent, stride) in shape.iter().zip(strides) {
                    scalars.extend([extent, stride].map(|n| ssa::Constant::I64(n as i64)));
                }
                (shape, Some(count))
            }
            Kernel::Exp { rank: 1.. }
            | Kernel::Abs { rank: 1.. }
            | Kernel::Sign
            | Kernel::Sqrt { rank: 1.. } => {
                let shape = shapes[stage.operands[0]].clone();
                let count =
                    volume_checked(&shape).map_err(|error| self.array_failure(index, error))?;
                scalars.push(ssa::Constant::I64(count as i64));
                (shape, Some(count))
            }
            Kernel::Length if self.element == ssa::Scalar::F32 => {
                // All admitted vector lengths fit the exact-integer range
                // of F32. Pass the already-bound bits instead of adding a
                // floating conversion instruction to the shared core.
                let len = shapes[stage.operands[0]][0];
                scalars.extend([
                    ssa::Constant::I64(len as i64),
                    ssa::Constant::F32((len as f32).to_bits()),
                ]);
                (vec![], None)
            }
            Kernel::Binary { rank, .. } if rank != 0 => {
                let a = &shapes[stage.operands[0]];
                let b = &shapes[stage.operands[1]];
                if matches!(self.source, Source::Vector(..))
                    && let ([m], [n]) = (a.as_slice(), b.as_slice())
                    && m != n
                {
                    return Err(self.vector_failure(
                        index,
                        ExecutionFailure::new(
                            FailureClass::Bounds,
                            self.site(index).0,
                            format!("incompatible lengths {m} and {n}"),
                        )
                        .with_counts("elements", *n, *m),
                    ));
                }
                let (shape, [left, right]) =
                    broadcast_layout([(a, &array_view::strides(a)), (b, &array_view::strides(b))])
                        .map_err(|error| self.array_failure(index, error))?;
                let count = volume_checked(&shape).expect("broadcast layout checked");
                scalars.extend(
                    [
                        count,
                        volume_checked(a).expect("admitted operand"),
                        volume_checked(b).expect("admitted operand"),
                    ]
                    .map(|n| ssa::Constant::I64(n as i64)),
                );
                for ((extent, left), right) in shape.iter().zip(left).zip(right) {
                    scalars.extend([*extent, left, right].map(|n| ssa::Constant::I64(n as i64)));
                }
                (shape, Some(count))
            }
            _ => (vec![], None),
        };
        Ok(Invocation {
            function: stage.function,
            element: self.element,
            shape,
            capacity,
            scalars,
            buffers: vec![],
        })
    }
}

impl BoundArray<'_, '_> {
    /// The input callback supplies an admitted scalar or a canonical buffer
    /// slice. The invoke callback must retain all operand roots and use a
    /// disjoint, initialized private staging buffer. It publishes nothing.
    pub(crate) fn run<T>(
        &self,
        mut input: impl FnMut(usize, &InputLayout, ssa::Scalar) -> Result<T, ExecutionFailure>,
        mut slice: impl FnMut(&T, &[usize], usize, usize, usize) -> Result<T, ExecutionFailure>,
        mut invoke: impl FnMut(
            ssa::Verified<'_>,
            &Invocation,
            &[&T],
        ) -> Result<KernelReply<T>, ExecutionFailure>,
    ) -> Result<(T, Vec<usize>), ExecutionFailure> {
        let entry = self.entry;
        let module = entry.verified()?;
        let mut admit = |i| input(i, &self.binding.inputs[i], entry.element);
        let mut values = vec![Some(admit(0)?)];
        let mut roots = vec![0usize];
        let mut shapes = vec![self.binding.inputs[0].shape.clone()];
        for (index, next) in entry.steps.iter().map(Some).chain([None]).enumerate() {
            if let Source::Ranked(plan) = entry.source {
                plan.check_guards(index, &|slot, axis| shapes[slot][axis])
                    .map_err(|failure| entry.remap(failure))?;
            }
            let Some(next) = next else { break };
            let (root, shape) = match next {
                StepAction::Input(i) => {
                    values.push(Some(admit(*i)?));
                    (values.len() - 1, self.binding.inputs[*i].shape.clone())
                }
                StepAction::Flatten(src) => {
                    let len = volume_checked(&shapes[*src])
                        .map_err(|error| entry.array_failure(index, error))?;
                    (roots[*src], vec![len])
                }
                StepAction::Reshape { source, axes } => {
                    let len = volume_checked(&shapes[*source])
                        .map_err(|error| entry.array_failure(index, error))?;
                    let axes = view_ops::resolve_axes(axes, &shapes, &self.binding.env)
                        .ok_or_else(protocol_error)?
                        .map_err(|error| entry.array_failure(index, error))?;
                    let shape = view_ops::reshape_dimensions(len, &axes)
                        .map_err(|error| entry.array_failure(index, error))?;
                    (roots[*source], shape)
                }
                StepAction::Slice {
                    source,
                    axis,
                    start,
                    end,
                } => {
                    let layout = view_ops::slice_layout(&shapes[*source], *axis, *start, *end)
                        .map_err(|error| entry.array_failure(index, error))?;
                    let value = slice(
                        values[roots[*source]].as_ref().expect("typed operand"),
                        &shapes[*source],
                        *axis,
                        *start,
                        *end,
                    )?;
                    values.push(Some(value));
                    (values.len() - 1, layout.shape)
                }
                StepAction::Take { source, count } => {
                    let &[len] = shapes[*source].as_slice() else {
                        return Err(protocol_error());
                    };
                    if len < *count {
                        return Err(entry.take_failure(index, *count, len));
                    }
                    let value = slice(
                        values[roots[*source]].as_ref().expect("typed operand"),
                        &shapes[*source],
                        0,
                        0,
                        *count,
                    )?;
                    values.push(Some(value));
                    (values.len() - 1, vec![*count])
                }
                StepAction::Layout(stage) => {
                    let bound = view_ops::bind_layout(&stage.layout, &shapes, false)
                        .ok_or_else(protocol_error)?
                        .map_err(|error| entry.array_failure(index, error))?;
                    let call = Invocation {
                        function: stage.function,
                        element: entry.element,
                        shape: vec![],
                        capacity: None,
                        scalars: bound
                            .extents
                            .iter()
                            .map(|&n| ssa::Constant::I64(n as i64))
                            .collect(),
                        buffers: bound.buffers,
                    };
                    let args = stage
                        .operands
                        .iter()
                        .map(|&i| values[roots[i]].as_ref().expect("retained operand"))
                        .collect::<Vec<_>>();
                    match invoke(module, &call, &args)? {
                        KernelReply::Buffers(buffers) if buffers.len() == call.buffers.len() => {
                            let first = values.len();
                            let results = buffers.into_iter().take(stage.layout.results);
                            values.extend(results.map(Some));
                            (first, call.buffers[0].clone())
                        }
                        KernelReply::Failed { site, lane: None } => {
                            if let Some((_, failure)) =
                                stage.failures.iter().find(|(id, _)| *id == site)
                            {
                                return Err(failure.clone());
                            }
                            if stage.bounds.contains(&site) {
                                return Err(module
                                    .static_failure(site)
                                    .ok_or_else(protocol_error)?);
                            }
                            return Err(protocol_error());
                        }
                        _ => return Err(protocol_error()),
                    }
                }
                StepAction::Result { stage, result } => {
                    let StepAction::Layout(source) = &entry.steps[*stage] else {
                        return Err(protocol_error());
                    };
                    let shape = source.layout.buffers[*result].iter().map(|extent| {
                        let Extent::Axis(slot, axis) = *extent else {
                            unreachable!("gradient shapes name slots")
                        };
                        shapes[slot][axis]
                    });
                    (roots[stage + 1] + result, shape.collect())
                }
                StepAction::Each(_) | StepAction::Stack { .. } => return Err(protocol_error()),
                StepAction::Run(stage) => {
                    let call = entry.prepare(index, stage, &shapes)?;
                    let args = stage
                        .operands
                        .iter()
                        .map(|&i| values[roots[i]].as_ref().expect("typed operand"))
                        .collect::<Vec<_>>();
                    match invoke(module, &call, &args)? {
                        KernelReply::Success { value, written } => {
                            let shape = match (stage.kernel, written) {
                                (Kernel::Positive, Some(n)) if Some(n) <= call.capacity => vec![n],
                                (Kernel::Positive, _) | (_, Some(_)) => {
                                    return Err(protocol_error());
                                }
                                (_, None) => call.shape,
                            };
                            values.push(Some(value));
                            (values.len() - 1, shape)
                        }
                        KernelReply::Buffers(_) => return Err(protocol_error()),
                        KernelReply::Failed { site, lane } if Some(site) == stage.sites.token => {
                            let tokens = volume_checked(&shapes[stage.operands[1]])
                                .expect("bound token IDs");
                            lane.and_then(|i| usize::try_from(i).ok())
                                .filter(|&i| i < tokens)
                                .ok_or_else(protocol_error)?;
                            return Err(entry.token_failure(index));
                        }
                        KernelReply::Failed { site, lane }
                            if Some(site) == stage.sites.arithmetic
                                || Some(site) == stage.sites.accumulation =>
                        {
                            let logical_len = match stage.kernel {
                                Kernel::Sum | Kernel::SumAxis { .. } => {
                                    volume_checked(&shapes[stage.operands[0]])
                                        .expect("bound sum shape")
                                }
                                _ => call.capacity.unwrap_or(1),
                            };
                            let lane = lane
                                .and_then(|i| usize::try_from(i).ok())
                                .filter(|&i| i < logical_len)
                                .ok_or_else(protocol_error)?;
                            return Err(entry.arithmetic_failure(
                                index,
                                stage.kernel,
                                lane,
                                Some(site) == stage.sites.accumulation,
                            ));
                        }
                        KernelReply::Failed { site, .. } if Some(site) == stage.sites.bounds => {
                            return Err(module.static_failure(site).ok_or_else(protocol_error)?);
                        }
                        KernelReply::Failed { .. } => return Err(protocol_error()),
                    }
                }
            };
            roots.push(root);
            shapes.push(shape);
        }
        Ok((
            values[roots[entry.result]].take().expect("typed output"),
            std::mem::take(&mut shapes[entry.result]),
        ))
    }
}

fn protocol_error() -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::Diagnostic,
        "native array kernel",
        "invalid private kernel reply",
    )
}

impl Kernel {
    fn indexed_failure_reason(self) -> &'static str {
        match self {
            Self::Sum => "sum overflow",
            Self::SumAxis { .. } => "axis sum overflow",
            Self::Binary { .. } => "elementwise overflow or division by zero",
            Self::Exp { .. } => "exp overflow or invalid argument",
            Self::Abs { .. } => "abs overflow or invalid argument",
            Self::Sqrt { .. } => "sqrt overflow or invalid argument",
            _ => unreachable!("kernel has no indexed arithmetic failure"),
        }
    }
}

fn ranked_kernel(
    plan: &Plan,
    index: usize,
    element: ssa::Scalar,
) -> Result<(Kernel, Vec<usize>), &'static str> {
    let step = &plan.steps[index];
    Ok(match step.op {
        IntLiteral((value, _)) => (Kernel::Literal(ssa::Constant::I64(value)), vec![]),
        Literal(value) => {
            let value = if element == ssa::Scalar::F32 {
                let value = value as f32;
                if !value.is_finite() {
                    return Err("non-finite F32 literal");
                }
                ssa::Constant::F32(value.to_bits())
            } else {
                ssa::Constant::F64(value.to_bits())
            };
            (Kernel::Literal(value), vec![])
        }
        Sum => (Kernel::Sum, vec![step.src]),
        Reduce(axis) if plan.slots[step.src].len() >= 2 && axis < plan.slots[step.src].len() => {
            (Kernel::SumAxis { axis }, vec![step.src])
        }
        // Nothing is left beside the axis, so this is the sum in order.
        Reduce(0) if plan.slots[step.src].len() == 1 => (Kernel::Sum, vec![step.src]),
        Length => (Kernel::Length, vec![step.src]),
        Matmul(rhs) => (Kernel::Matmul, vec![step.src, rhs]),
        // Array inputs share one precision, so the F32 table has F32 IDs.
        Embedding(ids) => (Kernel::Embedding, vec![step.src, ids]),
        Swap(a, b) => (
            Kernel::SwapAxes {
                axes: [a, b],
                rank: plan.slots[step.src].len(),
            },
            vec![step.src],
        ),
        Compact if plan.slots[step.src].is_empty() => {
            return Err("scalar compact needs scalar-buffer adaptation");
        }
        Compact => (
            Kernel::SwapAxes {
                axes: [0, 0],
                rank: plan.slots[step.src].len(),
            },
            vec![step.src],
        ),
        Binary(op, rhs) => {
            let math = match op {
                "+" => ssa::Math::Add,
                "-" => ssa::Math::Sub,
                "*" => ssa::Math::Mul,
                "/" => ssa::Math::Div,
                _ => return Err("unsupported pointwise operator"),
            };
            let dense = [step.src, rhs].map(|slot| !plan.slots[slot].is_empty());
            let rank = plan.slots[index + 1].len();
            (Kernel::Binary { math, dense, rank }, vec![step.src, rhs])
        }
        // The language itself refuses this one.
        Unary("exp") if element != ssa::Scalar::F64 => {
            return Err("only F64 exp is supported");
        }
        Unary("exp") => (
            Kernel::Exp {
                rank: plan.slots[index + 1].len(),
            },
            vec![step.src],
        ),
        Unary("abs") => (
            Kernel::Abs {
                rank: plan.slots[index + 1].len(),
            },
            vec![step.src],
        ),
        Unary("sign") if !plan.slots[step.src].is_empty() => (Kernel::Sign, vec![step.src]),
        Unary("sqrt") => (
            Kernel::Sqrt {
                rank: plan.slots[index + 1].len(),
            },
            vec![step.src],
        ),
        _ => return Err("outside the native array subset"),
    })
}
