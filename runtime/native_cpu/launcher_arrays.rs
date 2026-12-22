//! Standalone whole-buffer orchestration. Shape arithmetic, admission limits,
//! broadcast order, and validation are the same source as stock CPU.
#![allow(dead_code)] // Only the launcher-relevant subset of the shared runtime runs here.

use super::array_wire::{
    Action, Array, Boundary, Cells, Check, Contract, Diagnostic, Extent, Fusion, Layout, Stage,
    ViewAxis, ViewFactor, buffer_count,
};
use super::wire::Kind;
use super::{Failure, Options, Rejection, read_input, tessera_launcher_entry_v1};
use std::{borrow::Cow, fmt::Write as _, str::FromStr};

#[path = "../../src/array_view.rs"]
mod array_view;
#[path = "../../src/contract_rules.rs"]
mod contract_rules;
#[path = "../../src/vector_input.rs"]
pub(super) mod vector_input;
#[path = "launcher_views.rs"]
mod view_ops;
use array_view::LIMIT;
include!("../../src/observe/array_paths.rs");
include!("../../src/composite/arrays/runtime.rs");
include!("../../src/composite/arrays/failure.rs");

// The stock error-class table is also consumed by generated CPU Rust.
include!("../../src/failure_class.rs");
define_failure_class!();

/// # Safety
/// All-zero bytes must be the default value, and dropping must do nothing.
unsafe trait Cell: Element + Default + FromStr + 'static {
    fn encode(self) -> u64;
    fn decode(bits: u64) -> Option<Self>;
    /// Contract clauses are defined over integer vectors only.
    fn integers(_: &[Self]) -> Option<&[i64]> {
        None
    }
    /// Multiply contiguous matrices in the stock kernel, and return whether
    /// that proved that no step of the ordered kernel fails. If not, `out` is
    /// unspecified and the ordered kernel must run to find the first failure.
    fn multiply(left: &[Self], right: &[Self], out: &mut [Self], dims: [usize; 3]) -> bool;
}

/// Row by row, so that each row is one independent loop. Every cell adds the
/// terms that the ordered kernel adds, in the same order.
fn float_product<T: Cell + std::ops::AddAssign + std::ops::Mul<Output = T>>(
    left: &[T],
    right: &[T],
    out: &mut [T],
    [rows, depth, columns]: [usize; 3],
    finite: impl Fn(&T) -> bool,
) -> bool {
    out.fill(T::default());
    if out.is_empty() || depth == 0 {
        return true;
    }
    for ((left, right), out) in left
        .chunks_exact(rows * depth)
        .zip(right.chunks_exact(depth * columns))
        .zip(out.chunks_exact_mut(rows * columns))
    {
        for (left, out) in left.chunks_exact(depth).zip(out.chunks_exact_mut(columns)) {
            for (&x, right) in left.iter().zip(right.chunks_exact(columns)) {
                for (sum, &y) in out.iter_mut().zip(right) {
                    *sum += x * y;
                }
            }
            // Infinity and NaN never become finite again.
            if !out.iter().all(&finite) {
                return false;
            }
        }
    }
    true
}

// SAFETY: a zero word is the integer 0.
unsafe impl Cell for i64 {
    fn encode(self) -> u64 {
        self as u64
    }
    fn integers(cells: &[Self]) -> Option<&[i64]> {
        Some(cells)
    }
    fn decode(bits: u64) -> Option<Self> {
        Some(bits as i64)
    }
    fn multiply(left: &[i64], right: &[i64], out: &mut [i64], dims: [usize; 3]) -> bool {
        let [rows, depth, columns] = dims;
        out.fill(0);
        if out.is_empty() || depth == 0 {
            return true;
        }
        // The bound covers every product and every partial sum.
        let largest = |cells: &[i64]| cells.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
        let (a, b) = (u128::from(largest(left)), u128::from(largest(right)));
        if a.saturating_mul(b).saturating_mul(depth as u128) > i64::MAX as u128 {
            return false;
        }
        let narrow = a.max(b) <= i32::MAX as u128;
        for ((left, right), out) in left
            .chunks_exact(rows * depth)
            .zip(right.chunks_exact(depth * columns))
            .zip(out.chunks_exact_mut(rows * columns))
        {
            dense_product(left, right, out, depth, columns, narrow, &mut ());
        }
        true
    }
}
// SAFETY: a zero word is +0, the default.
unsafe impl Cell for f32 {
    fn encode(self) -> u64 {
        u64::from(self.to_bits())
    }
    fn decode(bits: u64) -> Option<Self> {
        let value = Self::from_bits(u32::try_from(bits).ok()?);
        value.is_finite().then_some(value)
    }
    fn multiply(left: &[Self], right: &[Self], out: &mut [Self], dims: [usize; 3]) -> bool {
        float_product(left, right, out, dims, |x| x.is_finite())
    }
}
// SAFETY: a zero word is +0, the default.
unsafe impl Cell for f64 {
    fn encode(self) -> u64 {
        self.to_bits()
    }
    fn decode(bits: u64) -> Option<Self> {
        let value = Self::from_bits(bits);
        value.is_finite().then_some(value)
    }
    fn multiply(left: &[Self], right: &[Self], out: &mut [Self], dims: [usize; 3]) -> bool {
        float_product(left, right, out, dims, |x| x.is_finite())
    }
}

struct Value<'a, T: Cell> {
    cells: Cow<'a, [T]>,
    shape: Vec<usize>,
    /// What the cells hold, when a kernel says it is not `T`.
    kind: Cells,
}

fn protocol() -> Failure<'static> {
    Failure::internal("invalid private array kernel reply or metadata")
}

fn describe<'a>(site: &Diagnostic<'a>, class: &'static str, detail: &str) -> Failure<'a> {
    Failure {
        operation: Some(site.operation),
        declaration: site.declaration,
        call: site.call,
        related: site.related,
        ..Failure::new(class, "", format!("{}{detail}{}", site.before, site.after))
    }
}

fn tensor_failure<'a>(site: &Diagnostic<'a>, error: TensorFailure) -> Failure<'a> {
    let mut failure = describe(site, error.class().as_str(), &error.to_string());
    failure.counts = error
        .counts()
        .map(|(observed, permitted)| ("elements", observed, permitted));
    failure
}

pub(super) fn run(
    program: Array<'static>,
    options: Options<'_>,
) -> Result<String, Rejection<'static>> {
    if options.limited() {
        return Err(if options.dims.is_some() {
            Failure::unsupported(
                "run",
                "array",
                "execution contracts require a scalar entry without --dims",
            )
            .into()
        } else {
            Rejection::Static {
                message: program.limit_message,
                json: program.limit_json,
            }
        });
    }
    if program.vector && options.dims.is_some() {
        return Err(Failure::diagnostic("--dims requires an array signature").into());
    }
    let path = options.input.unwrap_or("-");
    let raw = read_input(path).map_err(|failure| Failure {
        class: "host_operation",
        operation: Some("input"),
        ..failure
    })?;
    let vector = program.vector || matches!(program.inputs.as_slice(), [axes] if axes.len() == 1);
    let raw = vector
        .then(|| vector_input::vector_words(&raw))
        .flatten()
        .unwrap_or(raw);
    let dims = options.dims.unwrap_or("");
    Ok(match program.element {
        Kind::I64 => evaluate::<i64>(&program, &raw, path, dims),
        Kind::F32 => evaluate::<f32>(&program, &raw, path, dims),
        Kind::F64 => evaluate::<f64>(&program, &raw, path, dims),
        Kind::Bool | Kind::String => Err(protocol()),
    }?)
}

fn evaluate<T: Cell>(
    program: &Array<'static>,
    raw: &str,
    path: &str,
    dims: &str,
) -> Result<String, Failure<'static>> {
    let mut flat = Vec::new();
    for (line, row) in raw.lines().enumerate() {
        for word in row.split_whitespace() {
            let cell = word.parse::<T>().map_err(|_| {
                let message = if matches!(program.element, Kind::I64) {
                    format!("input {path} line {}: expected i64, got '{word}'", line + 1)
                } else {
                    format!("expected {}, got '{word}'", program.element.stock_name())
                };
                Failure::new("precondition", "input", message)
            })?;
            if flat.len() == flat.capacity() {
                flat.try_reserve(1)
                    .map_err(|_| Failure::internal("host allocator refused native array input"))?;
            }
            flat.push(cell);
        }
    }
    let layouts = if program.vector {
        if let Some(expected) = program.vector_len
            && flat.len() != expected
        {
            let mut failure = describe(
                &program.input_error,
                "precondition",
                &format!("expected length {expected}, got {}", flat.len()),
            );
            failure.counts = Some(("elements", flat.len(), expected));
            return Err(failure);
        }
        if let Some((lo, hi, element)) = program.vector_range
            && T::integers(&flat)
                .ok_or_else(protocol)?
                .iter()
                .any(|cell| !(lo..=hi).contains(cell))
        {
            return Err(describe(
                &program.input_error,
                "precondition",
                &format!("expected {element} elements in {lo}..{hi}"),
            ));
        }
        vec![vec![flat.len()]]
    } else {
        let axes = program.inputs.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let env = bind_checked(&axes, flat.len(), dims)
            .map_err(|error| tensor_failure(&program.shape_error, error))?;
        axes.iter()
            .map(|axes| resolve(axes, &env))
            .collect::<TensorResult<Vec<_>>>()
            .map_err(|error| tensor_failure(&program.shape_error, error))?
    };
    let mut offset = 0;
    let inputs = layouts
        .into_iter()
        .map(|shape| {
            // `flat` verified the total count and every individual shape.
            let count = shape.iter().product::<usize>();
            let cells = &flat[offset..offset + count];
            offset += count;
            Value {
                cells: Cow::Borrowed(cells),
                shape,
                kind: Cells::Element,
            }
        })
        .collect::<Vec<_>>();
    let admit = |index: usize| -> Result<Value<'_, T>, Failure<'static>> {
        let value = inputs.get(index).ok_or_else(protocol)?;
        T::validate(value.cells.as_ref(), None)
            .map_err(|error| tensor_failure(&program.input_error, error))?;
        Ok(Value {
            cells: Cow::Borrowed(value.cells.as_ref()),
            shape: value.shape.clone(),
            kind: Cells::Element,
        })
    };
    let (reuse, refusal) =
        if std::env::var_os("TESSERA_NATIVE_REUSE").as_deref() == Some("1".as_ref()) {
            match super::reuse::plan(program) {
                Ok(plan) => (Some(plan), None),
                Err(reason) => (None, Some(reason)),
            }
        } else {
            (None, None)
        };
    let mut allocations = 0usize;
    let mut reuses = 0usize;
    let mut roots = vec![Some(admit(0)?)];
    // Preconditions follow input admission and precede every stage.
    check_requirements(program, &inputs[0].cells)?;
    let mut slots = vec![0usize];
    let mut shapes = vec![roots[0].as_ref().expect("admitted root").shape.clone()];
    let mut ranges = vec![0..roots[0].as_ref().expect("admitted root").cells.len()];
    let mut fusions = program.fusions.iter().peekable();
    let mut skip_until = 0;
    for (boundary_index, boundary) in program.boundaries.iter().enumerate() {
        if boundary_index < skip_until {
            continue;
        }
        for guard in &boundary.guards {
            let left = guard.left.resolve(&shapes).ok_or_else(protocol)?;
            let right = guard.right.resolve(&shapes).ok_or_else(protocol)?;
            if left != right {
                let detail = format!("{}: {left} conflicts with {right}", guard.detail);
                return Err(describe(&guard.diagnostic, "bounds", &detail));
            }
        }
        let Some(stage) = &boundary.stage else { break };
        if fusions
            .peek()
            .is_some_and(|region| region.start == boundary_index)
        {
            let region = fusions.next().unwrap();
            let views = region
                .operands
                .iter()
                .map(|&slot| {
                    Some(Value {
                        cells: Cow::Borrowed(
                            roots
                                .get(*slots.get(slot)?)?
                                .as_ref()?
                                .cells
                                .get(ranges.get(slot)?.clone())?,
                        ),
                        shape: shapes.get(slot)?.clone(),
                        kind: Cells::Element,
                    })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(protocol)?;
            let operands = views.iter().collect::<Vec<_>>();
            if let Some(value) = fuse(
                program.vector,
                region,
                &program.boundaries,
                &operands,
                &mut allocations,
            )? {
                // Preserve original slot numbering; no observer of these
                // intermediate slots exists outside the fused region.
                slots.resize(region.end, usize::MAX);
                shapes.resize(region.end, Vec::new());
                ranges.resize(region.end, 0..0);
                slots.push(roots.len());
                shapes.push(value.shape.clone());
                ranges.push(0..value.cells.len());
                roots.push(Some(value));
                skip_until = region.end;
                continue;
            }
        }
        if matches!(stage.action, Action::Alias) {
            slots.push(*slots.get(stage.index).ok_or_else(protocol)?);
            shapes.push(shapes.get(stage.index).ok_or_else(protocol)?.clone());
            ranges.push(ranges.get(stage.index).ok_or_else(protocol)?.clone());
            continue;
        }
        if matches!(stage.action, Action::Flatten) {
            let root = *slots.get(stage.index).ok_or_else(protocol)?;
            let range = ranges.get(stage.index).ok_or_else(protocol)?.clone();
            slots.push(root);
            shapes.push(vec![range.len()]);
            ranges.push(range);
            continue;
        }
        if let Some(layout) = &stage.layout {
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            for check in &layout.checks {
                if let Check::Equal(left, right) = *check {
                    let len = |slot: usize| shapes.get(slot)?.first().copied();
                    let m = len(left).ok_or_else(protocol)?;
                    let n = len(right).ok_or_else(protocol)?;
                    if m != n {
                        return Err(unequal(site, m, n));
                    }
                }
            }
            let bound = view_ops::bind_layout(layout, &shapes, program.vector)
                .ok_or_else(protocol)?
                .map_err(|error| tensor_failure(site, error))?;
            let mut args = vec![stage.index as u64];
            let mut longest = 1;
            for &slot in &stage.operands {
                let cells = slots
                    .get(slot)
                    .and_then(|&root| roots.get(root)?.as_ref())
                    .and_then(|root| root.cells.get(ranges.get(slot)?.clone()))
                    .ok_or_else(protocol)?;
                if shapes[slot].is_empty() {
                    args.push(cells.first().ok_or_else(protocol)?.encode());
                } else {
                    push_buffer(&mut args, cells.as_ptr(), cells.len())?;
                }
                longest = longest.max(cells.len());
            }
            // Every operand root stays in `roots`, so the kernel's read
            // loans outlive the call and later stages can still use them.
            let results = run_layout(stage, layout, bound, args, longest, &mut allocations)?;
            slots.push(roots.len());
            shapes.push(results[0].shape.clone());
            ranges.push(0..results[0].cells.len());
            roots.extend(results.into_iter().map(Some));
            continue;
        }
        if matches!(stage.action, Action::Result) {
            // Results of one stage occupy consecutive roots; the decoder
            // checked that the stage precedes this one and has this result.
            let first = *slots.get(stage.index + 1).ok_or_else(protocol)?;
            let root = first + stage.operands.first().ok_or_else(protocol)?;
            let value = roots
                .get(root)
                .and_then(Option::as_ref)
                .ok_or_else(protocol)?;
            slots.push(root);
            shapes.push(value.shape.clone());
            ranges.push(0..value.cells.len());
            continue;
        }
        if matches!(stage.action, Action::Reshape) {
            let root = *slots.get(stage.index).ok_or_else(protocol)?;
            let range = ranges.get(stage.index).ok_or_else(protocol)?.clone();
            let axes = stage.reshape.as_ref().ok_or_else(protocol)?;
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            let axes = view_ops::resolve_axes(axes, &shapes)
                .ok_or_else(protocol)?
                .map_err(|error| tensor_failure(site, error))?;
            let shape = view_ops::reshape_dimensions(range.len(), &axes)
                .map_err(|error| tensor_failure(site, error))?;
            slots.push(root);
            shapes.push(shape);
            ranges.push(range);
            continue;
        }
        if matches!(stage.action, Action::Take) {
            // Same check, message and counts as the stock `take`.
            let count = stage.count.ok_or_else(protocol)?;
            let root = *slots.get(stage.index).ok_or_else(protocol)?;
            let range = ranges.get(stage.index).ok_or_else(protocol)?.clone();
            let &[len] = shapes.get(stage.index).ok_or_else(protocol)?.as_slice() else {
                return Err(protocol());
            };
            if range.len() != len {
                return Err(protocol());
            }
            if len < count {
                let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
                let mut failure = describe(site, "bounds", &len.to_string());
                failure.counts = Some(("elements", len, count));
                return Err(failure);
            }
            slots.push(root);
            shapes.push(vec![count]);
            ranges.push(range.start..range.start + count);
            continue;
        }
        if matches!(stage.action, Action::Slice) {
            let [axis, start, end] = stage.operands.as_slice() else {
                return Err(protocol());
            };
            let root = *slots.get(stage.index).ok_or_else(protocol)?;
            let range = ranges.get(stage.index).ok_or_else(protocol)?.clone();
            let source = roots
                .get(root)
                .and_then(Option::as_ref)
                .ok_or_else(protocol)?;
            let cells = source.cells.get(range.clone()).ok_or_else(protocol)?;
            let shape = shapes.get(stage.index).ok_or_else(protocol)?;
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            let layout = view_ops::slice_layout(shape, *axis, *start, *end)
                .map_err(|error| tensor_failure(site, error))?;
            if cells.len() != volume_checked(shape).map_err(|error| tensor_failure(site, error))? {
                return Err(protocol());
            }
            if layout.contiguous() {
                let first = range
                    .start
                    .checked_add(layout.first())
                    .ok_or_else(protocol)?;
                let last = first.checked_add(layout.len()).ok_or_else(protocol)?;
                if last > range.end {
                    return Err(protocol());
                }
                slots.push(root);
                shapes.push(layout.shape);
                ranges.push(first..last);
            } else {
                let mut output = staging::<T>(layout.len())?;
                allocations += usize::from(!output.is_empty());
                let width = layout.selected * layout.inner;
                for outer in 0..layout.leading {
                    let from = (outer * layout.axis_extent + layout.start) * layout.inner;
                    let to = outer * width;
                    output[to..to + width]
                        .copy_from_slice(cells.get(from..from + width).ok_or_else(protocol)?);
                }
                slots.push(roots.len());
                ranges.push(0..output.len());
                shapes.push(layout.shape.clone());
                roots.push(Some(Value {
                    cells: Cow::Owned(output),
                    shape: layout.shape,
                    kind: Cells::Element,
                }));
            }
            continue;
        }
        let value = if matches!(stage.action, Action::Input) {
            admit(stage.index)?
        } else {
            let scratch = reuse
                .as_ref()
                .and_then(|plan| plan.candidates[boundary_index])
                .and_then(|slot| slots.get(slot).copied())
                .and_then(|root| roots.get_mut(root))
                .and_then(Option::take)
                .and_then(|value| match value.cells {
                    Cow::Owned(cells) => Some(cells),
                    Cow::Borrowed(_) => None,
                });
            let views = stage
                .operands
                .iter()
                .map(|&slot| {
                    Some(Value {
                        cells: Cow::Borrowed(
                            roots
                                .get(*slots.get(slot)?)?
                                .as_ref()?
                                .cells
                                .get(ranges.get(slot)?.clone())?,
                        ),
                        shape: shapes.get(slot)?.clone(),
                        kind: Cells::Element,
                    })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(protocol)?;
            let args = views.iter().collect::<Vec<_>>();
            invoke(
                program.vector,
                stage,
                &args,
                scratch,
                &mut allocations,
                &mut reuses,
            )?
        };
        slots.push(roots.len());
        shapes.push(value.shape.clone());
        ranges.push(0..value.cells.len());
        roots.push(Some(value));
    }
    // Every stage has succeeded. Check every promise, in declaration order,
    // before formatting any field.
    check_promises(program, &inputs[0].cells, |slot| {
        let root = roots.get(*slots.get(slot)?)?.as_ref()?;
        if root.kind != Cells::Element {
            return None;
        }
        Some((
            root.cells.get(ranges.get(slot)?.clone())?,
            shapes.get(slot)?.is_empty(),
        ))
    })?;
    // Format all fields, in source order, before returning anything for
    // publication; a protocol error publishes none.
    let mut rendered = String::from("⟨");
    for (position, &(name, slot)) in program.fields.iter().enumerate() {
        let result = roots
            .get(*slots.get(slot).ok_or_else(protocol)?)
            .and_then(Option::as_ref)
            .ok_or_else(protocol)?;
        let cells = result
            .cells
            .get(ranges.get(slot).ok_or_else(protocol)?.clone())
            .ok_or_else(protocol)?;
        let shape = shapes.get(slot).ok_or_else(protocol)?;
        if view_ops::cell_count(shape, program.vector).ok() != Some(cells.len()) {
            return Err(protocol());
        }
        if position != 0 {
            rendered.push_str(", ");
        }
        write!(rendered, "{name}: ").unwrap();
        match result.kind {
            _ if cells.is_empty() => rendered.push_str("[]"),
            Cells::Element => render(&mut rendered, shape, &mut cells.iter().copied()),
            Cells::Real => {
                let mut reals = cells.iter().map(|cell| f64::from_bits(cell.encode()));
                // As the reference prints them: `1` alone, but `[1.0]`.
                match (shape.as_slice(), reals.next()) {
                    ([], Some(value)) => write!(rendered, "{value}").unwrap(),
                    ([_], Some(value)) => {
                        write!(rendered, "[{value:?}").unwrap();
                        reals.for_each(|value| write!(rendered, ", {value:?}").unwrap());
                        rendered.push(']');
                    }
                    _ => return Err(protocol()),
                }
            }
            Cells::Counts => {
                let (rows, []) = cells.as_chunks::<2>() else {
                    return Err(protocol());
                };
                for (at, [key, count]) in rows.iter().enumerate() {
                    let open = if at == 0 { "[" } else { ", " };
                    write!(rendered, "{open}({key}, {count})").unwrap();
                }
                rendered.push(']');
            }
        }
    }
    rendered.push_str("⟩\n");
    if std::env::var_os("TESSERA_NATIVE_REUSE_STATS").as_deref() == Some("1".as_ref()) {
        if let Some(reason) = refusal {
            eprintln!("native-array-reuse refused={reason:?}");
        }
        let retained = roots
            .iter()
            .flatten()
            .map(|v| match &v.cells {
                Cow::Owned(cells) => cells.capacity() * size_of::<T>(),
                Cow::Borrowed(_) => 0,
            })
            .sum::<usize>();
        eprintln!(
            "native-array-staging allocations={allocations} reuses={reuses} retained_bytes={retained}"
        );
    }
    Ok(rendered)
}

/// Decode a clause's shared rule, rejecting any the interpreter's typing would
/// not allow on this target.
fn contract_rule(
    clause: &Contract<'static>,
    scalar: bool,
) -> Result<contract_rules::Rule, Failure<'static>> {
    contract_rules::Rule::decode(clause.tag, clause.param)
        .filter(|rule| {
            rule.admits(!clause.ensures, scalar)
                && (clause.ensures && rule.metric().is_some()) == clause.evaluation.is_some()
        })
        .ok_or_else(protocol)
}

/// Check `requires` clauses on the admitted input, in declaration order.
fn check_requirements<T: Cell>(
    program: &Array<'static>,
    input: &[T],
) -> Result<(), Failure<'static>> {
    for clause in program.contracts.iter().filter(|clause| !clause.ensures) {
        let rule = contract_rule(clause, false)?;
        let xs = T::integers(input).ok_or_else(protocol)?;
        if let Some(counts) = contract_rules::requires(rule, xs) {
            let mut failure = describe(&clause.diagnostic, "precondition", "");
            failure.counts = counts;
            return Err(failure);
        }
    }
    Ok(())
}

/// Check `ensures` clauses in declaration order against the original input.
/// `published` returns a slot's cells and whether it is a scalar.
fn check_promises<'v, T: Cell>(
    program: &Array<'static>,
    input: &[T],
    published: impl Fn(usize) -> Option<(&'v [T], bool)>,
) -> Result<(), Failure<'static>> {
    use contract_rules::{Output, Verdict};
    for clause in program.contracts.iter().filter(|clause| clause.ensures) {
        let (cells, scalar) = published(clause.slot).ok_or_else(protocol)?;
        let rule = contract_rule(clause, scalar)?;
        let xs = T::integers(input).ok_or_else(protocol)?;
        let output = match (scalar, T::integers(cells).ok_or_else(protocol)?) {
            (true, &[y]) => Output::Int(y),
            (true, _) => return Err(protocol()),
            (false, ys) => Output::Vector(ys),
        };
        match contract_rules::ensures(rule, xs, output) {
            Verdict::Holds => {}
            Verdict::Unevaluable => {
                let site = clause.evaluation.as_ref().ok_or_else(protocol)?;
                return Err(describe(site, "predicate_evaluation", ""));
            }
            Verdict::Fails(counts) => {
                let mut failure =
                    describe(&clause.diagnostic, "postcondition", &output.to_string());
                failure.counts = counts;
                return Err(failure);
            }
        }
    }
    Ok(())
}

fn render<T: Cell>(out: &mut String, shape: &[usize], cells: &mut impl Iterator<Item = T>) {
    let Some((&n, tail)) = shape.split_first() else {
        write!(out, "{}", cells.next().expect("checked output extent")).unwrap();
        return;
    };
    out.push('[');
    for i in 0..n {
        if i != 0 {
            out.push_str(", ");
        }
        render(out, tail, cells);
    }
    out.push(']');
}

fn push_buffer<T>(
    words: &mut Vec<u64>,
    data: *const T,
    len: usize,
) -> Result<(), Failure<'static>> {
    let count = buffer_count(len).ok_or_else(protocol)?;
    words.extend([
        if len == 0 {
            0
        } else {
            data.expose_provenance() as u64
        },
        count,
    ]);
    Ok(())
}

fn staging<T: Cell>(len: usize) -> Result<Vec<T>, Failure<'static>> {
    let refused = || Failure::internal("host allocator refused private array staging");
    let layout = std::alloc::Layout::array::<T>(len).map_err(|_| refused())?;
    let output = if len == 0 {
        Vec::new()
    } else {
        // Large requests come from the OS already zeroed, so asking for zeroed
        // memory avoids writing every page before the kernel fills it.
        // SAFETY: `len` is nonzero and no cell type is zero-sized.
        let cells = unsafe { std::alloc::alloc_zeroed(layout) }.cast::<T>();
        if cells.is_null() {
            return Err(refused());
        }
        // SAFETY: the global allocator returned room for exactly `len` cells
        // with this layout, and `Cell` makes zeroed memory initialized.
        unsafe { Vec::from_raw_parts(cells, len, len) }
    };
    #[cfg(tessera_launcher_test_allocations)]
    if len != 0 && std::env::var_os("TESSERA_TEST_ARRAY_ALLOCATIONS").is_some() {
        eprintln!("array staging: {len}");
    }
    Ok(output)
}

fn fuse<T: Cell>(
    vector: bool,
    region: &Fusion,
    boundaries: &[Boundary<'static>],
    operands: &[&Value<'_, T>],
    allocations: &mut usize,
) -> Result<Option<Value<'static, T>>, Failure<'static>> {
    let dense = operands
        .iter()
        .copied()
        .find(|input| !input.shape.is_empty())
        .ok_or_else(protocol)?;
    let mut args = vec![region.function as u64];
    for input in operands {
        if input.shape.is_empty() {
            args.push(input.cells.first().ok_or_else(protocol)?.encode());
        } else {
            // Different shapes can broadcast, or fail after an earlier
            // arithmetic error. Let the original schedule decide.
            if input.shape != dense.shape {
                return Ok(None);
            }
            push_buffer(&mut args, input.cells.as_ptr(), input.cells.len())?;
        }
    }
    let count = dense.cells.len();
    let mut output = Vec::new();
    let mut shape = Vec::new();
    if !region.reduce {
        output = staging(count)?;
        *allocations += usize::from(count != 0);
        push_buffer(&mut args, output.as_mut_ptr(), output.len())?;
        shape.clone_from(&dense.shape);
    }
    let mut scalar = 0;
    let mut failure = [0; 3];
    // SAFETY: the verified signature follows the ordered region's operands.
    // Dense inputs match the same shape; the destination, when present, is
    // private and disjoint, and all backing allocations remain live.
    match unsafe { tessera_launcher_entry_v1(args.as_ptr(), &mut scalar, failure.as_mut_ptr()) } {
        0 => {
            if region.reduce {
                output.push(T::decode(scalar).ok_or_else(protocol)?);
            }
            Ok(Some(Value {
                cells: Cow::Owned(output),
                shape,
                kind: Cells::Element,
            }))
        }
        1 => {
            let stage = boundaries[region.start..region.end]
                .iter()
                .filter_map(|boundary| boundary.stage.as_ref())
                .find(|stage| {
                    stage
                        .arithmetic
                        .iter()
                        .any(|(site, _)| *site as u64 == failure[0])
                })
                .ok_or_else(protocol)?;
            Err(arithmetic_failure(vector, stage, failure, count)?)
        }
        _ => Err(protocol()),
    }
}

fn arithmetic_failure(
    vector: bool,
    stage: &Stage<'static>,
    failure: [u64; 3],
    logical_limit: usize,
) -> Result<Failure<'static>, Failure<'static>> {
    let (_, diagnostic) = stage
        .arithmetic
        .iter()
        .find(|(site, _)| *site as u64 == failure[0])
        .ok_or_else(protocol)?;
    if failure[1] != 1 || failure[2] >= logical_limit as u64 {
        return Err(protocol());
    }
    // The only embedding site is a bad token ID, which names no position.
    if matches!(stage.action, Action::Embedding) {
        return Ok(describe(diagnostic, "bounds", ""));
    }
    // These reference diagnostics do not name a lane.
    let lane = if matches!(stage.action, Action::Matmul)
        || vector && matches!(stage.action, Action::Sum)
    {
        String::new()
    } else {
        failure[2].to_string()
    };
    Ok(describe(diagnostic, "arithmetic", &lane))
}

/// The reference diagnostic for vector operands of different lengths.
fn unequal<'a>(site: &Diagnostic<'a>, m: usize, n: usize) -> Failure<'a> {
    let mut failure = describe(site, "bounds", &format!("incompatible lengths {m} and {n}"));
    failure.counts = Some(("elements", n, m));
    failure
}

/// Run a kernel whose private buffers and extents its metadata describes.
/// `longest` bounds every index a failure can name.
/// Nothing is returned, and so nothing can be published, on failure.
fn run_layout<T: Cell>(
    stage: &Stage<'static>,
    layout: &Layout<'_>,
    bound: view_ops::BoundLayout,
    mut args: Vec<u64>,
    longest: usize,
    allocations: &mut usize,
) -> Result<Vec<Value<'static, T>>, Failure<'static>> {
    let mut buffers = bound
        .buffers
        .into_iter()
        .map(|shape| {
            let cells = staging::<T>(shape.iter().product())?;
            *allocations += usize::from(!cells.is_empty());
            Ok((cells, shape))
        })
        .collect::<Result<Vec<_>, Failure<'static>>>()?;
    for (cells, _) in &mut buffers {
        push_buffer(&mut args, cells.as_mut_ptr(), cells.len())?;
    }
    args.extend(bound.extents.iter().map(|&extent| extent as u64));
    let mut filled = 0u64;
    // A pair of failure indices uses the fourth word.
    let mut failure = [0; 4];
    // SAFETY: the metadata was emitted with the verified signature. Operands
    // stay live and unmodified in the caller, and each private buffer is a
    // separate allocation that no operand can alias.
    match unsafe { tessera_launcher_entry_v1(args.as_ptr(), &mut filled, failure.as_mut_ptr()) } {
        0 => {
            buffers.truncate(layout.results);
            if layout.measured {
                let (cells, shape) = &mut buffers[0];
                let rows = usize::try_from(filled)
                    .ok()
                    .filter(|&rows| rows <= shape[0])
                    .ok_or_else(protocol)?;
                shape[0] = rows;
                cells.truncate(shape.iter().product());
            }
            Ok(buffers
                .into_iter()
                .map(|(cells, shape)| Value {
                    cells: Cow::Owned(cells),
                    shape,
                    kind: layout.cells,
                })
                .collect())
        }
        1 => {
            let ((_, diagnostic), lanes) = stage
                .arithmetic
                .iter()
                .zip(&layout.lanes)
                .find(|((site, _), _)| *site as u64 == failure[0])
                .ok_or_else(protocol)?;
            let lanes = usize::from(*lanes);
            let [_, count, indices @ ..] = failure;
            if count != lanes as u64 || indices[..lanes].iter().any(|&i| i >= longest as u64) {
                return Err(protocol());
            }
            let detail = match lanes {
                0 => String::new(),
                1 => indices[0].to_string(),
                _ => format!("i={}, j={}", indices[0], indices[1]),
            };
            Err(describe(diagnostic, "arithmetic", &detail))
        }
        _ => Err(protocol()),
    }
}

fn invoke<T: Cell>(
    vector: bool,
    stage: &Stage<'static>,
    operands: &[&Value<'_, T>],
    scratch: Option<Vec<T>>,
    allocations: &mut usize,
    reuses: &mut usize,
) -> Result<Value<'static, T>, Failure<'static>> {
    // Private launcher shim consumes its function selector and forwards the
    // remaining words to the unmodified tessera_fn_N ABI.
    let mut args = vec![stage.index as u64];
    for source in operands {
        if source.shape.is_empty() {
            args.push(source.cells.first().ok_or_else(protocol)?.encode());
        } else {
            push_buffer(&mut args, source.cells.as_ptr(), source.cells.len())?;
        }
    }
    let mut output = Vec::<T>::new();
    let mut coordinates = Vec::new();
    let mut result_shape = Vec::new();
    let mut failure_limit = None;
    let logical_limit = match stage.action {
        Action::Pointwise => {
            let [left, right] = operands else {
                return Err(protocol());
            };
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            let (axes, [a, b]) = if vector {
                match (left.shape.as_slice(), right.shape.as_slice()) {
                    ([m], [n]) if m != n => return Err(unequal(site, *m, *n)),
                    ([m], [..]) => (
                        vec![*m],
                        [vec![1], vec![usize::from(!right.shape.is_empty())]],
                    ),
                    ([], [n]) => (vec![*n], [vec![0], vec![1]]),
                    _ => return Err(protocol()),
                }
            } else {
                broadcast_layout([
                    (&left.shape, &array_view::strides(&left.shape)),
                    (&right.shape, &array_view::strides(&right.shape)),
                ])
                .map_err(|error| tensor_failure(site, error))?
            };
            let count = axes.iter().product::<usize>();
            coordinates.extend([count, left.cells.len(), right.cells.len()].map(|n| n as u64));
            for ((&axis, a), b) in axes.iter().zip(a).zip(b) {
                coordinates.extend([axis, a, b].map(|n| n as u64));
            }
            result_shape = axes;
            count
        }
        Action::Embedding => {
            let [table, ids] = operands else {
                return Err(protocol());
            };
            let (&[rows, width], &[tokens]) = (table.shape.as_slice(), ids.shape.as_slice()) else {
                return Err(protocol());
            };
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            // The reference bounds the result before reading any ID.
            result_shape = vec![tokens, width];
            let count =
                volume_checked(&result_shape).map_err(|error| tensor_failure(site, error))?;
            coordinates.extend([rows, width, tokens].map(|n| n as u64));
            // Failure lanes are token positions, even for zero-width rows.
            failure_limit = Some(tokens);
            count
        }
        Action::Matmul => {
            let [left, right] = operands else {
                return Err(protocol());
            };
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            let mismatch = || describe(site, "bounds", "matmul dimension mismatch");
            let (Some((batch, &[rows, depth])), Some((rhs_batch, &[inner, columns]))) = (
                left.shape.split_last_chunk::<2>(),
                right.shape.split_last_chunk::<2>(),
            ) else {
                return Err(mismatch());
            };
            if batch != rhs_batch || depth != inner {
                return Err(mismatch());
            }
            result_shape.extend_from_slice(batch);
            result_shape.extend([rows, columns]);
            let count =
                volume_checked(&result_shape).map_err(|error| tensor_failure(site, error))?;
            let batches = volume_checked(batch).map_err(|error| tensor_failure(site, error))?;
            coordinates.extend([batches, rows, depth, columns].map(|n| n as u64));
            count
        }
        Action::SwapAxes => {
            let [input] = operands else {
                return Err(protocol());
            };
            let [a, b] = stage.axes.ok_or_else(protocol)?;
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            if a.max(b) >= input.shape.len() {
                return Err(protocol());
            }
            result_shape.clone_from(&input.shape);
            let mut steps = array_view::strides(&input.shape);
            result_shape.swap(a, b);
            steps.swap(a, b);
            let count =
                volume_checked(&result_shape).map_err(|error| tensor_failure(site, error))?;
            coordinates.push(count as u64);
            for (&extent, stride) in result_shape.iter().zip(steps) {
                coordinates.extend([extent as u64, stride as u64]);
            }
            count
        }
        Action::SumAxis => {
            let [input] = operands else {
                return Err(protocol());
            };
            let [axis, _] = stage.axes.ok_or_else(protocol)?;
            let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
            if input.shape.len() < 2 || axis >= input.shape.len() {
                return Err(protocol());
            }
            result_shape.clone_from(&input.shape);
            let depth = result_shape.remove(axis);
            let inner = volume_checked(&input.shape[axis + 1..])
                .map_err(|error| tensor_failure(site, error))?;
            let count =
                volume_checked(&result_shape).map_err(|error| tensor_failure(site, error))?;
            coordinates.extend([count, depth, inner].map(|n| n as u64));
            failure_limit = Some(input.cells.len());
            count
        }
        Action::Filter | Action::Sum | Action::LengthF32 => {
            let [source] = operands else {
                return Err(protocol());
            };
            source.cells.len()
        }
        Action::Exp => {
            let [source] = operands else {
                return Err(protocol());
            };
            if source.shape.is_empty() {
                return Err(protocol());
            }
            result_shape.clone_from(&source.shape);
            let count = source.cells.len();
            coordinates.push(count as u64);
            count
        }
        _ => 1,
    };
    if matches!(
        stage.action,
        Action::Pointwise
            | Action::Filter
            | Action::Matmul
            | Action::SwapAxes
            | Action::SumAxis
            | Action::Exp
            | Action::Embedding
    ) {
        if let Some(cells) = scratch.filter(|cells| cells.len() == logical_limit) {
            output = cells;
            *reuses += 1;
        } else {
            output = staging(logical_limit)?;
            *allocations += usize::from(logical_limit != 0);
        }
        output.resize(logical_limit, T::default());
        if let (Action::Matmul, [left, right], [.., rows, columns]) =
            (&stage.action, operands, &result_shape[..])
        {
            let depth = left.shape[left.shape.len() - 1];
            let dims = [*rows, depth, *columns];
            if T::multiply(&left.cells, &right.cells, &mut output, dims) {
                return Ok(Value {
                    cells: Cow::Owned(output),
                    shape: result_shape,
                    kind: Cells::Element,
                });
            }
        }
        push_buffer(&mut args, output.as_mut_ptr(), output.len())?;
        args.extend(coordinates);
    }
    if matches!(stage.action, Action::LengthF32) {
        args.extend([
            logical_limit as u64,
            u64::from((logical_limit as f32).to_bits()),
        ]);
    }
    let mut scalar = 0u64;
    let mut failure = [0; 3];
    // SAFETY: the verified stage signatures determine the flattened layout,
    // and buffers remain live and disjoint from output and failure words.
    match unsafe { tessera_launcher_entry_v1(args.as_ptr(), &mut scalar, failure.as_mut_ptr()) } {
        0 => match stage.action {
            Action::Filter => {
                let written = usize::try_from(scalar)
                    .ok()
                    .filter(|&n| n <= output.len())
                    .ok_or_else(protocol)?;
                output.truncate(written);
                result_shape = vec![written];
            }
            Action::Pointwise
            | Action::Matmul
            | Action::SwapAxes
            | Action::SumAxis
            | Action::Exp
            | Action::Embedding => {}
            _ => output.push(T::decode(scalar).ok_or_else(protocol)?),
        },
        1 => {
            return Err(arithmetic_failure(
                vector,
                stage,
                failure,
                failure_limit.unwrap_or(logical_limit),
            )?);
        }
        _ => return Err(protocol()),
    }
    Ok(Value {
        cells: Cow::Owned(output),
        shape: result_shape,
        kind: Cells::Element,
    })
}
