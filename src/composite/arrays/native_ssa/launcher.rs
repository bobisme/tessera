//! Encode the stock array plan's ordered admissions, guards and kernels.
use super::*;
use crate::native_ssa::launcher::{
    Launcher, append_count, append_text,
    array_wire::{self, Action},
    json, tag, wire,
};

impl NativeArray<'_> {
    pub(in crate::composite) fn ensure_emitter_entry(&mut self) -> Result<(), ExecutionFailure> {
        if !self.module.functions.is_empty() {
            return Ok(());
        }
        // Input-only schedules need no calls. Emit a verified, unreferenced
        // function to satisfy the object linker's tessera_fn_0 requirement.
        let id = self
            .module
            .declare("input_only", ssa::Signature::default())
            .map_err(invalid_ssa)?;
        self.module
            .define(id, ssa::Metadata::default(), |builder| {
                builder.terminate(
                    builder.entry(),
                    ssa::Terminator::Return(vec![]),
                    ssa::Metadata::default(),
                )
            })
            .map_err(invalid_ssa)
    }

    pub(in crate::composite) fn launcher(
        &self,
        linked: &Linked,
        fusions: &[fusion::Region],
    ) -> Result<Launcher, ExecutionFailure> {
        let mut bytes = array_wire::MAGIC.to_vec();
        let mut maps = false;
        bytes.push(tag(ssa::Type::Scalar(self.element))? as u8);
        let bounded = match self.source {
            Source::Ranked(plan) => plan.inputs.iter().any(|input| input.range.is_some()),
            Source::Vector(..) => false,
        };
        let axis = match self.source {
            Source::Vector(_, input) => input.axis(),
            Source::Ranked(_) => String::new(),
        };
        let (inputs, label, shape_error, input_error) = match self.source {
            Source::Ranked(plan) => {
                bytes.push(if bounded { 4 } else { 0 });
                (
                    plan.inputs
                        .iter()
                        .map(|input| refs(&input.shape))
                        .collect::<Vec<_>>(),
                    self.fields[0].0.as_str(),
                    plan.input_failure(
                        "input_shape",
                        TensorFailure::precondition(array_wire::DETAIL),
                    ),
                    plan.input_failure("input", TensorFailure::precondition(array_wire::DETAIL)),
                )
            }
            Source::Vector(graph, input) => {
                if let Some((lo, hi)) = input.range {
                    bytes.extend([3, u8::from(input.len.is_some())]);
                    if let Some(len) = input.len {
                        bytes.extend_from_slice(&(len as u64).to_le_bytes());
                    }
                    wire::encode_bounds(&mut bytes, (lo, hi));
                    append_text(&mut bytes, &input.element())?;
                } else if let Some(len) = input.len {
                    bytes.push(2);
                    bytes.extend_from_slice(&(len as u64).to_le_bytes());
                } else {
                    bytes.push(1);
                }
                let mut failure =
                    ExecutionFailure::new(FailureClass::Precondition, "input", array_wire::DETAIL);
                failure.declaration = graph.span(1).map(Box::new);
                (
                    vec![vec![axis.as_str()]],
                    self.fields[0].0.as_str(),
                    failure.clone(),
                    failure,
                )
            }
        };
        append_count(&mut bytes, self.result)?;
        append_text(&mut bytes, label)?;
        // Fixed-size array signatures can also parse as scalar collections.
        // The ordered interpreter rejects their input types during preflight.
        let limit_failure = match linked.scalar_plan() {
            Err(error) => {
                ExecutionFailure::unsupported_target("run", "scalar execution contracts", error)
            }
            Ok(plan) => plan
                .check_execution_limits(crate::ExecutionLimits {
                    work: Some(0),
                    ..Default::default()
                })
                .err()
                .unwrap_or_else(|| {
                    unsupported("run", "native array execution contracts are unavailable")
                }),
        };
        append_text(&mut bytes, &limit_failure.to_string())?;
        append_text(&mut bytes, &json(&limit_failure)?)?;
        template(&mut bytes, &self.remap(shape_error), array_wire::DETAIL)?;
        template(&mut bytes, &self.remap(input_error), array_wire::DETAIL)?;
        append_count(&mut bytes, inputs.len())?;
        for shape in inputs {
            bytes.push(shape.len() as u8);
            for axis in shape {
                append_text(&mut bytes, axis)?;
            }
        }
        if let Source::Ranked(plan) = self.source
            && bounded
        {
            for input in &plan.inputs {
                bytes.push(u8::from(input.range.is_some()));
                if let Some(bounds) = input.range {
                    wire::encode_bounds(&mut bytes, bounds);
                }
            }
        }
        append_count(&mut bytes, self.steps.len() + 1)?;
        for (index, next) in self.steps.iter().map(Some).chain([None]).enumerate() {
            let guards = match self.source {
                Source::Ranked(plan) => plan.guards.get(&index).map(Vec::as_slice).unwrap_or(&[]),
                Source::Vector(..) => &[],
            };
            append_count(&mut bytes, guards.len())?;
            for guard in guards {
                let (left, right, detail, failure) = guard.launcher_parts(array_wire::DETAIL);
                extent(&mut bytes, left)?;
                extent(&mut bytes, right)?;
                append_text(&mut bytes, detail)?;
                template(&mut bytes, &self.remap(failure), array_wire::DETAIL)?;
            }
            let Some(next) = next else { break };
            if let Source::Ranked(plan) = self.source
                && let Some(slot) = plan.steps[index].shared_forward
            {
                operation(&mut bytes, Action::Alias, slot, &[])?;
                bytes.extend([0, 0]);
                continue;
            }
            let StepAction::Run(stage) = next else {
                if let StepAction::Slice {
                    source,
                    axis,
                    start,
                    end,
                } = next
                {
                    operation(&mut bytes, Action::Slice, *source, &[*axis, *start, *end])?;
                    bytes.extend([0, 1]);
                    let failure =
                        self.array_failure(index, TensorFailure::bounds(array_wire::DETAIL));
                    template(&mut bytes, &failure, array_wire::DETAIL)?;
                    continue;
                }
                if let StepAction::Take { source, count } = next {
                    operation(&mut bytes, Action::Take, *source, &[])?;
                    bytes.extend_from_slice(&(*count as u64).to_le_bytes());
                    bytes.extend([0, 1]);
                    // The launcher substitutes the observed length for the
                    // last occurrence of this sample in the stock message.
                    let sample = usize::MAX;
                    let failure = self.take_failure(index, *count, sample);
                    template(&mut bytes, &failure, &sample.to_string())?;
                    continue;
                }
                if let StepAction::Reshape { source, axes } = next {
                    operation(&mut bytes, Action::Reshape, *source, &[])?;
                    view_axes(&mut bytes, axes)?;
                    bytes.extend([0, 1]);
                    let failure =
                        self.array_failure(index, TensorFailure::bounds(array_wire::DETAIL));
                    template(&mut bytes, &failure, array_wire::DETAIL)?;
                    continue;
                }
                if let StepAction::Layout(stage) = next {
                    bytes.push(Action::Layout as u8);
                    append_count(&mut bytes, stage.function.0)?;
                    slots(&mut bytes, &stage.operands)?;
                    layout(&mut bytes, &stage.layout)?;
                    append_count(&mut bytes, stage.failures.len())?;
                    for ((site, failure), lanes) in stage.failures.iter().zip(&stage.layout.lanes) {
                        append_count(&mut bytes, site.0)?;
                        let sample = usize::MAX.to_string();
                        let marker = match lanes {
                            0 | &Layout::TOKEN => "",
                            1 => &sample,
                            _ => array_wire::DETAIL,
                        };
                        template(&mut bytes, failure, marker)?;
                    }
                    bytes.push(1);
                    let failure = match self.source {
                        Source::Ranked(_) => {
                            self.array_failure(index, TensorFailure::bounds(array_wire::DETAIL))
                        }
                        Source::Vector(..) => {
                            let class = FailureClass::Bounds;
                            let operation = self.site(index).0;
                            let failure =
                                ExecutionFailure::new(class, operation, array_wire::DETAIL);
                            self.vector_failure(index, failure)
                        }
                    };
                    template(&mut bytes, &failure, array_wire::DETAIL)?;
                    continue;
                }
                if let StepAction::Each(step) = next {
                    maps = true;
                    each(&mut bytes, step, self.element)?;
                    bytes.extend([0, 1]);
                    let failure =
                        self.array_failure(index, TensorFailure::bounds(array_wire::DETAIL));
                    template(&mut bytes, &failure, array_wire::DETAIL)?;
                    continue;
                }
                if let StepAction::Stack { start, result } = next {
                    operation(&mut bytes, Action::Stack, *result, &[*start])?;
                    bytes.extend([0, 0]);
                    continue;
                }
                if let StepAction::Result { stage, result } = next {
                    operation(&mut bytes, Action::Result, *stage, &[*result])?;
                    bytes.extend([0, 0]);
                    continue;
                }
                let (action, input) = match next {
                    StepAction::Input(input) => (Action::Input, *input),
                    StepAction::Flatten(slot) => (Action::Flatten, *slot),
                    StepAction::Run(_)
                    | StepAction::Layout(_)
                    | StepAction::Result { .. }
                    | StepAction::Each(_)
                    | StepAction::Stack { .. }
                    | StepAction::Reshape { .. }
                    | StepAction::Slice { .. }
                    | StepAction::Take { .. } => unreachable!(),
                };
                operation(&mut bytes, action, input, &[])?;
                bytes.extend([0, 0]);
                continue;
            };
            let action = kernel(&mut bytes, stage, self.element)?;
            // An embedding stage has no arithmetic; its one site is the
            // bad-ID failure, which the launcher classifies by action.
            let sites = match stage.sites.token {
                Some(token) => [Some(token), None, None],
                // A fused stage has no accumulation, so two sites at most.
                None => [
                    stage.sites.arithmetic,
                    stage.sites.accumulation,
                    stage.fused,
                ],
            };
            bytes.push(sites.iter().flatten().count() as u8);
            for (i, site) in sites
                .into_iter()
                .enumerate()
                .filter_map(|(i, site)| site.map(|site| (i, site)))
            {
                // The ranked oracle and vector binary oracle have the lane
                // at the end of their message; vector sum has no lane text.
                let sample = usize::MAX;
                append_count(&mut bytes, site.0)?;
                let failure = if stage.sites.token.is_some() {
                    self.token_failure(index)
                } else {
                    self.arithmetic_failure(index, stage.kernel, sample, i == 1)
                };
                let lane = sample.to_string();
                let marker = if matches!(stage.kernel, Kernel::Embedding | Kernel::Matmul)
                    || matches!(self.source, Source::Vector(..))
                        && matches!(stage.kernel, Kernel::Sum)
                {
                    ""
                } else {
                    &lane
                };
                template(&mut bytes, &failure, marker)?;
            }
            if matches!(
                action,
                Action::Pointwise
                    | Action::Matmul
                    | Action::SwapAxes
                    | Action::SumAxis
                    | Action::Embedding
            ) {
                bytes.push(1);
                let failure = match self.source {
                    Source::Ranked(_) => {
                        self.array_failure(index, TensorFailure::bounds(array_wire::DETAIL))
                    }
                    Source::Vector(..) => self.vector_failure(
                        index,
                        ExecutionFailure::new(
                            FailureClass::Bounds,
                            self.site(index).0,
                            array_wire::DETAIL,
                        ),
                    ),
                };
                template(&mut bytes, &failure, array_wire::DETAIL)?;
            } else {
                bytes.push(0);
            }
        }
        if !fusions.is_empty() {
            bytes.extend_from_slice(array_wire::FUSION);
            append_count(&mut bytes, fusions.len())?;
            for region in fusions {
                append_count(&mut bytes, region.start)?;
                append_count(&mut bytes, region.end)?;
                append_count(&mut bytes, region.function.0)?;
            }
        }
        if self.fields.len() > 1 {
            // The launcher formats every field after the last stage succeeds.
            bytes.extend_from_slice(array_wire::FIELDS);
            append_count(&mut bytes, self.fields.len())?;
            for (name, slot) in &self.fields {
                append_text(&mut bytes, name)?;
                append_count(&mut bytes, *slot)?;
            }
        }
        if let Some(around) = &self.around {
            bytes.extend_from_slice(array_wire::AROUND);
            append_count(&mut bytes, around.len())?;
            for text in around {
                append_text(&mut bytes, text)?;
            }
        }
        if !self.contracts.is_empty() {
            bytes.extend_from_slice(array_wire::CONTRACTS);
            append_count(&mut bytes, self.contracts.len())?;
            for clause in &self.contracts {
                let (tag, param) = clause.rule.encode();
                bytes.push(u8::from(!clause.requires));
                append_count(&mut bytes, clause.slot)?;
                bytes.push(tag);
                bytes.extend_from_slice(&param.to_le_bytes());
                // A precondition message is static; a promise names the
                // observed result where the marker appears.
                let marker = if clause.requires {
                    ""
                } else {
                    array_wire::DETAIL
                };
                template(&mut bytes, &self.remap(clause.failure.clone()), marker)?;
                match &clause.evaluation {
                    Some(failure) => {
                        bytes.push(1);
                        template(&mut bytes, &self.remap(failure.clone()), "")?;
                    }
                    None => bytes.push(0),
                }
            }
        }
        // A lifted body takes its extents from slots, so steps show them all.
        let entry = self.steps.iter().any(|step| match step {
            StepAction::Reshape { axes, .. } => axes.iter().any(|axis| match axis {
                ViewAxis::Entry(_) => true,
                ViewAxis::Product(factors) => factors
                    .iter()
                    .any(|factor| matches!(factor, ViewFactor::Entry(_))),
                _ => false,
            }),
            _ => false,
        });
        let functions = self.module.functions.len();
        let nested = self.around.is_some();
        Launcher::array(functions, [maps, entry, bounded, nested], bytes)
    }
}

fn operation(
    bytes: &mut Vec<u8>,
    action: Action,
    index: usize,
    operands: &[usize],
) -> Result<(), ExecutionFailure> {
    bytes.push(action as u8);
    append_count(bytes, index)?;
    bytes.push(operands.len() as u8);
    for &slot in operands {
        append_count(bytes, slot)?;
    }
    Ok(())
}

fn view_axes(bytes: &mut Vec<u8>, axes: &[ViewAxis]) -> Result<(), ExecutionFailure> {
    bytes.push(axes.len() as u8);
    for axis in axes {
        match axis {
            ViewAxis::Infer => bytes.push(0),
            ViewAxis::Fixed(value) => {
                bytes.push(1);
                bytes.extend_from_slice(&(*value as u64).to_le_bytes());
            }
            ViewAxis::Slot(slot, axis) => {
                bytes.push(2);
                append_count(bytes, *slot)?;
                bytes.push(*axis as u8);
            }
            ViewAxis::Entry(name) => {
                bytes.push(4);
                append_text(bytes, name)?;
            }
            ViewAxis::Product(factors) => {
                bytes.push(3);
                bytes.push(factors.len() as u8);
                for factor in factors {
                    match factor {
                        ViewFactor::Fixed(value) => {
                            bytes.push(1);
                            bytes.extend_from_slice(&(*value as u64).to_le_bytes());
                        }
                        ViewFactor::Slot(slot, axis) => {
                            bytes.push(2);
                            append_count(bytes, *slot)?;
                            bytes.push(*axis as u8);
                        }
                        ViewFactor::Entry(name) => {
                            bytes.push(3);
                            append_text(bytes, name)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Encode a kernel stage up to its arithmetic sites.
fn kernel(
    bytes: &mut Vec<u8>,
    stage: &Stage,
    element: ssa::Scalar,
) -> Result<Action, ExecutionFailure> {
    let action = match stage.kernel {
        Kernel::Positive => Action::Filter,
        Kernel::Length if element == ssa::Scalar::F32 => Action::LengthF32,
        Kernel::Sum => Action::Sum,
        Kernel::SumAxis { .. } => Action::SumAxis,
        Kernel::Matmul => Action::Matmul,
        Kernel::Embedding => Action::Embedding,
        Kernel::SwapAxes { .. } => Action::SwapAxes,
        Kernel::Binary { rank, .. } if rank != 0 => Action::Pointwise,
        // `Exp` names the shared elementwise unary layout.
        Kernel::Sign => Action::Exp,
        Kernel::Exp { rank } | Kernel::Abs { rank } | Kernel::Sqrt { rank } if rank != 0 => {
            Action::Exp
        }
        Kernel::Binary { .. }
        | Kernel::Exp { .. }
        | Kernel::Abs { .. }
        | Kernel::Sqrt { .. }
        | Kernel::Literal(_)
        | Kernel::Length => Action::Scalar,
    };
    operation(bytes, action, stage.function.0, &stage.operands)?;
    if let Kernel::SwapAxes { axes, .. } = stage.kernel {
        bytes.extend(axes.map(|axis| axis as u8));
    }
    if let Kernel::SumAxis { axis } = stage.kernel {
        bytes.push(axis as u8);
    }
    Ok(action)
}

/// Encode a stage of a lifted body. Its failures only select the ordered form,
/// so its diagnostics are blank.
fn lifted_stage(
    bytes: &mut Vec<u8>,
    action: &StepAction,
    element: ssa::Scalar,
) -> Result<(), ExecutionFailure> {
    const BLANK: [u8; 6 * 4] = [0; 6 * 4];
    match action {
        StepAction::Reshape { source, axes } => {
            operation(bytes, Action::Reshape, *source, &[])?;
            view_axes(bytes, axes)?;
            bytes.push(0);
        }
        StepAction::Slice {
            source,
            axis,
            start,
            end,
        } => {
            operation(bytes, Action::Slice, *source, &[*axis, *start, *end])?;
            bytes.push(0);
        }
        StepAction::Run(stage) => {
            kernel(bytes, stage, element)?;
            let sites = [stage.sites.arithmetic, stage.sites.accumulation];
            bytes.push(sites.iter().flatten().count() as u8);
            for site in sites.into_iter().flatten() {
                append_count(bytes, site.0)?;
                bytes.extend(BLANK);
            }
        }
        _ => unreachable!("only kernels and views are lifted"),
    }
    bytes.push(1);
    bytes.extend(BLANK);
    Ok(())
}

/// Encode a map's end, the axes of a zero-item result and the lifted body.
fn each(
    bytes: &mut Vec<u8>,
    each: &map::Each,
    element: ssa::Scalar,
) -> Result<(), ExecutionFailure> {
    operation(bytes, Action::Each, each.source, &[each.end])?;
    bytes.push(u8::from(each.empty.is_some()));
    if let Some(axes) = &each.empty {
        bytes.push(axes.len() as u8);
        for axis in axes {
            match axis {
                map::EmptyAxis::Extent(axis) => {
                    bytes.push(0);
                    extent(bytes, *axis)?;
                }
                map::EmptyAxis::Entry(axis) => {
                    bytes.push(1);
                    append_text(bytes, axis)?;
                }
            }
        }
    }
    bytes.push(u8::from(each.lifted.is_some()));
    if let Some(lifted) = &each.lifted {
        slots(bytes, &lifted.nested)?;
        append_count(bytes, lifted.result)?;
        append_count(bytes, lifted.stages.len())?;
        for stage in &lifted.stages {
            lifted_stage(bytes, stage, element)?;
        }
    }
    Ok(())
}

fn slots(bytes: &mut Vec<u8>, slots: &[usize]) -> Result<(), ExecutionFailure> {
    append_count(bytes, slots.len())?;
    slots.iter().try_for_each(|&slot| append_count(bytes, slot))
}

fn shape(bytes: &mut Vec<u8>, shape: &[Extent]) -> Result<(), ExecutionFailure> {
    append_count(bytes, shape.len())?;
    shape.iter().try_for_each(|&axis| match axis {
        Extent::Fixed(value) => extent(bytes, calls::Extent::Fixed(value)),
        Extent::Axis(slot, axis) => extent(bytes, calls::Extent::Axis(slot, axis)),
        Extent::Windows { slot, width, step } => {
            bytes.push(2);
            append_count(bytes, slot)?;
            bytes.extend_from_slice(&(width as u64).to_le_bytes());
            bytes.extend_from_slice(&(step as u64).to_le_bytes());
            Ok(())
        }
        Extent::AtMost { slot, limit } => {
            bytes.push(3);
            append_count(bytes, slot)?;
            bytes.extend_from_slice(&(limit as u64).to_le_bytes());
            Ok(())
        }
    })
}

/// The inverse of the launcher's `Layout::decode`.
fn layout(bytes: &mut Vec<u8>, layout: &Layout<'_>) -> Result<(), ExecutionFailure> {
    bytes.push(layout.checks.len() as u8);
    for check in &layout.checks {
        match check {
            Check::Nonempty(axes, detail) => {
                bytes.push(1);
                shape(bytes, axes)?;
                append_text(bytes, detail)?;
            }
            Check::Volume(axes) => {
                bytes.push(2);
                shape(bytes, axes)?;
            }
            Check::Terms(axes, reduced) => {
                bytes.push(3);
                shape(bytes, axes)?;
                shape(bytes, reduced)?;
            }
            Check::Equal(left, right) => {
                bytes.push(4);
                append_count(bytes, *left)?;
                append_count(bytes, *right)?;
            }
        }
    }
    append_count(bytes, layout.buffers.len())?;
    append_count(bytes, layout.results)?;
    for buffer in &layout.buffers {
        shape(bytes, buffer)?;
    }
    shape(bytes, &layout.extents)?;
    bytes.extend([layout.cells as u8, u8::from(layout.measured)]);
    append_count(bytes, layout.lanes.len())?;
    bytes.extend_from_slice(&layout.lanes);
    Ok(())
}

fn extent(bytes: &mut Vec<u8>, extent: calls::Extent) -> Result<(), ExecutionFailure> {
    match extent {
        calls::Extent::Fixed(value) => {
            bytes.push(0);
            bytes.extend_from_slice(&(value as u64).to_le_bytes());
        }
        calls::Extent::Axis(slot, axis) => {
            bytes.push(1);
            append_count(bytes, slot)?;
            bytes.push(axis as u8);
        }
    }
    Ok(())
}

fn template(
    bytes: &mut Vec<u8>,
    failure: &ExecutionFailure,
    marker: &str,
) -> Result<(), ExecutionFailure> {
    let (before, after) = if marker.is_empty() {
        // Constant message: ignore the dynamic detail.
        ("", failure.message.as_str())
    } else {
        failure
            .message
            .rsplit_once(marker)
            .ok_or_else(|| unsupported("launcher", "missing diagnostic delimiter"))?
    };
    append_text(bytes, failure.operation.as_deref().unwrap_or(""))?;
    append_text(bytes, before)?;
    append_text(bytes, after)?;
    for span in [failure.declaration.as_deref(), failure.call.as_deref()] {
        let field = span.map(json).transpose()?.unwrap_or_default();
        append_text(bytes, &field)?;
    }
    let related = if failure.related.is_empty() {
        String::new()
    } else {
        json(&failure.related)?
    };
    append_text(bytes, &related)
}
