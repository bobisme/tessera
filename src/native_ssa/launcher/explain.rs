//! Build-time explanations of the common SSA and packaged launcher schedule.
use super::{
    Launcher,
    array_wire::{self, Action},
    reuse, unsupported,
};
use crate::{
    ExecutionFailure,
    native_ssa::{BlockId, FunctionId, Op, Verified, snapshot},
};
use std::fmt::Write;

pub(crate) struct FusionBarrier {
    pub start: usize,
    pub before: usize,
    pub reason: &'static str,
}

impl Launcher {
    pub(crate) fn explain(
        &self,
        module: Verified<'_>,
        fuse: bool,
        barriers: &[FusionBarrier],
        out: &mut String,
    ) -> Result<(), ExecutionFailure> {
        out.push_str("\n; native pass explanations\n");
        if self.array_functions.is_some() {
            let array = array_wire::Array::decode(&self.bytes)
                .ok_or_else(|| unsupported("cannot decode array metadata for SSA dump"))?;
            explain_array(&array, fuse, barriers, out);
        } else {
            let fusion = if fuse { "not-applicable" } else { "disabled" };
            writeln!(out, "; scalar-entry={} fusion={fusion}", self.entry).unwrap();
            out.push_str("; runtime-reuse=not-applicable reason=scalar-entry\n");
            if self.snapshots {
                explain_snapshots(module, out);
            }
        }
        Ok(())
    }
}

fn explain_array(
    array: &array_wire::Array<'_>,
    fuse: bool,
    barriers: &[FusionBarrier],
    out: &mut String,
) {
    out.push_str("; comparison-path=ordered (omit --native-fusion)\n");
    let fusion = match (fuse, array.fusions.is_empty()) {
        (false, _) => "disabled",
        (true, true) => "no-eligible-region",
        (true, false) => "selected",
    };
    writeln!(out, "; fusion={fusion} regions={}", array.fusions.len()).unwrap();
    for region in &array.fusions {
        let result = if region.reduce { "sum" } else { "dense" };
        writeln!(
            out,
            "; fusion-region stages={}..{} kernel={} operand-slots={:?} result={result} result-slot={}",
            region.start, region.end, FunctionId(region.function), region.operands, region.end
        )
        .unwrap();
    }
    if !array.fusions.is_empty() {
        out.push_str("; fusion-fallback=ordered reason=dense-input-shapes-differ\n");
        out.push_str("; fusion-failure-replay=source-stage-order then logical-lane-order\n");
    }
    for barrier in barriers {
        writeln!(
            out,
            "; fusion-barrier start={} before={} reason={}",
            barrier.start, barrier.before, barrier.reason
        )
        .unwrap();
    }

    // The bounds that the launcher compares with every item of an input.
    let bounds = |index: usize| match array.bounds.get(index) {
        Some(Some((min, max))) => format!(" bounds={min}..{max}"),
        _ => String::new(),
    };
    writeln!(out, "; ordered: admit input=0 result-slot=0{}", bounds(0)).unwrap();
    for (index, boundary) in array.boundaries.iter().enumerate() {
        // A boundary checks its guards before executing its stage, including
        // the final boundary, which has no stage.
        for guard in &boundary.guards {
            writeln!(
                out,
                "; ordered: guard before={index} detail={:?}",
                guard.detail
            )
            .unwrap();
        }
        let Some(stage) = &boundary.stage else { break };
        write!(out, "; ordered: stage={index} result-slot={} ", index + 1).unwrap();
        match stage.action {
            Action::Input => {
                writeln!(out, "admit input={}{}", stage.index, bounds(stage.index)).unwrap();
            }
            Action::Alias => writeln!(out, "alias source-slot={}", stage.index).unwrap(),
            Action::Take => writeln!(
                out,
                "take-view source-slot={} prefix={} checked-length",
                stage.index,
                stage.count.unwrap_or_default()
            )
            .unwrap(),
            Action::Result => writeln!(
                out,
                "result source-stage={} result={}",
                stage.index, stage.operands[0]
            )
            .unwrap(),
            Action::Each => {
                let each = stage.each.as_ref().expect("decoded map stage");
                let blocks = each.lifted.as_ref().map(|lifted| lifted.boundaries.len());
                writeln!(
                    out,
                    "each source-slot={} body-stages={}..{} blocks={}",
                    stage.index,
                    index + 1,
                    each.end,
                    match blocks {
                        Some(stages) => format!("lifted stages={stages} on-failure=ordered"),
                        None => "none".into(),
                    }
                )
                .unwrap()
            }
            Action::Stack => writeln!(
                out,
                "stack source-slot={} map-stage={}",
                stage.index, stage.operands[0]
            )
            .unwrap(),
            Action::Layout => {
                let layout = stage.layout.as_ref().expect("decoded layout stage");
                writeln!(
                    out,
                    "{} kernel={} operand-slots={:?} results={} scratch={}",
                    stage
                        .shape_error
                        .as_ref()
                        .map_or("layout", |site| site.operation),
                    FunctionId(stage.index),
                    stage.operands,
                    layout.results,
                    layout.buffers.len() - layout.results
                )
                .unwrap()
            }
            Action::Flatten | Action::Reshape | Action::Slice => {
                let kind = match stage.action {
                    Action::Flatten => "flatten-view",
                    Action::Reshape => "reshape-view",
                    Action::Slice => "slice-view",
                    _ => unreachable!(),
                };
                writeln!(
                    out,
                    "{kind} source-slot={} parameters={:?}",
                    stage.index, stage.operands
                )
                .unwrap();
            }
            action => {
                // Several operations share one launcher layout; name the
                // checked operation rather than the layout.
                let operation = stage.arithmetic.first().map(|(_, site)| site.operation);
                let kind = match action {
                    Action::Scalar => "scalar",
                    Action::Sum => "sum",
                    Action::SumAxis => "sum-axis",
                    Action::LengthF32 => "length-f32",
                    Action::Pointwise => "pointwise",
                    Action::Filter => "filter",
                    Action::Matmul => "matmul",
                    Action::Embedding => "embedding",
                    Action::SwapAxes if stage.axes.is_some_and(|[a, b]| a == b) => "compact-copy",
                    Action::SwapAxes => "swap-axes",
                    Action::Exp => operation.unwrap_or("unary"),
                    Action::Input
                    | Action::Alias
                    | Action::Layout
                    | Action::Each
                    | Action::Stack
                    | Action::Result
                    | Action::Flatten
                    | Action::Reshape
                    | Action::Slice
                    | Action::Take => unreachable!(),
                };
                writeln!(
                    out,
                    "{kind} kernel={} operand-slots={:?}",
                    FunctionId(stage.index),
                    stage.operands
                )
                .unwrap();
            }
        }
    }
    for clause in &array.contracts {
        let (kind, when) = if clause.ensures {
            ("ensures", "before-publish")
        } else {
            ("requires", "after-input-admission")
        };
        writeln!(
            out,
            "; contract: {kind} slot={} rule-tag={} parameter={} checked={when} operation={}",
            clause.slot, clause.tag, clause.param, clause.diagnostic.operation
        )
        .unwrap();
    }
    if let [_] = array.fields.as_slice() {
        writeln!(out, "; ordered: publish slot={}", array.result).unwrap();
    } else {
        let fields = array
            .fields
            .iter()
            .map(|(name, slot)| format!("{name}=slot{slot}"))
            .collect::<Vec<_>>();
        writeln!(
            out,
            "; ordered: publish fields after success in source order: {}",
            fields.join(", ")
        )
        .unwrap();
    }

    out.push_str("; runtime-reuse-opt-in=TESSERA_NATIVE_REUSE=1 (default=fresh-staging)\n");
    match reuse::plan(array) {
        Ok(plan) => {
            let count = plan.candidates.iter().flatten().count();
            writeln!(out, "; runtime-reuse=eligible candidates={count}").unwrap();
            for (stage, slot) in plan.candidates.iter().enumerate() {
                if let Some(slot) = slot {
                    writeln!(
                        out,
                        "; runtime-reuse-candidate stage={stage} source-slot={slot}"
                    )
                    .unwrap();
                }
            }
            if count > 0 {
                out.push_str("; runtime-reuse-requires=owned-buffer-with-matching-length\n");
            }
        }
        Err(reason) => writeln!(out, "; runtime-reuse=refused reason={reason:?}").unwrap(),
    }
}

fn explain_snapshots(module: Verified<'_>, out: &mut String) {
    out.push_str("; snapshots=enabled collectors=synchronous fusion=incompatible\n");
    let collectors = snapshot::admitted(module);
    for (index, function) in module.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        let caller = FunctionId(index);
        for (index, block) in body.blocks.iter().enumerate() {
            for (position, instruction) in block.instructions.iter().enumerate() {
                let Op::Call(callee, _) = instruction.op else {
                    continue;
                };
                let function = &module.functions[callee.0];
                if !collectors.contains(&(function.name.as_str(), &function.signature)) {
                    continue;
                }
                write!(
                    out,
                    "; snapshot-barrier {caller}:{} instruction={position} collector={} after=successful-evaluation",
                    BlockId(caller, index),
                    function.name
                )
                .unwrap();
                if let Some(origin) = instruction.metadata.origin {
                    write!(out, " @{origin}").unwrap();
                }
                out.push('\n');
            }
        }
    }
}
