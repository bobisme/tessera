//! Standalone whole-buffer orchestration. Shape arithmetic, admission limits,
//! broadcast order, and validation are the same source as stock CPU.
#![allow(dead_code)] // Only the launcher-relevant subset of the shared runtime runs here.

use super::array_wire::{
    Action, Array, Boundary, Cells, Check, Contract, Diagnostic, Each, EmptyAxis, Extent, Fusion,
    Layout, Stage, ViewAxis, ViewFactor, buffer_count,
};
use super::wire::{INT_LIMIT, Kind};
use super::{Failure, Options, Rejection, read_input, tessera_launcher_entry_v1};
use std::{borrow::Cow, fmt::Write as _, str::FromStr};

#[path = "../../src/array_view.rs"]
pub(super) mod array_view;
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
unsafe trait Cell: Element + Copy + Default + FromStr + 'static {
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

macro_rules! products {
    ($($name:ident: $cell:ty;)*) => {$(
        /// `(left, right, out, batches, rows, depth, columns)` of a value
        /// program: [`Cell::multiply`]. The caller has compared the extents
        /// with the lengths of the buffers, and `out` lies in no other one.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
            let [left, a, right, b, result, c, _, rows, depth, columns] =
                unsafe { args.cast::<[u64; 10]>().read() };
            // An empty buffer need not have an address.
            let cells = |address: u64, len: u64| match len {
                0 => &[],
                len => unsafe { std::slice::from_raw_parts(address as *const $cell, len as usize) },
            };
            let result = match c {
                0 => &mut [],
                len => unsafe {
                    std::slice::from_raw_parts_mut(result as *mut $cell, len as usize)
                },
            };
            let dims = [rows, depth, columns].map(|extent| extent as usize);
            let proved = <$cell>::multiply(cells(left, a), cells(right, b), result, dims);
            unsafe { out.write(proved.into()) };
            0
        }
    )*};
}

products! {
    nc_array_product_i64_v1: i64;
    nc_array_product_f64_v1: f64;
    nc_array_product_f32_v1: f32;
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

/// The class of a step or formula that stopped in arithmetic. An Int only stops
/// at the limit of a build.
fn stopped(site: &Diagnostic<'_>, class: &'static str) -> &'static str {
    if [site.before, site.after]
        .iter()
        .any(|text| text.contains(INT_LIMIT))
    {
        "resource_limit"
    } else {
        class
    }
}

fn arithmetic(site: &Diagnostic<'_>) -> &'static str {
    stopped(site, "arithmetic")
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
    let path = options.input.unwrap_or("-");
    let raw = read_input(path).map_err(|failure| Failure {
        class: "host_operation",
        operation: Some("input"),
        ..failure
    })?;
    let axes = program.inputs.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let dims = options.dims.unwrap_or("");
    let (raw, dims) = match vector_input::list_cells(&raw, &axes, dims) {
        Some(list) => list.map_err(|why| describe(&program.input_error, "precondition", &why))?,
        None => (raw, dims.to_owned()),
    };
    let dims = dims.as_str();
    Ok(match program.element {
        Kind::I64 => evaluate::<i64>(&program, raw, path, dims),
        Kind::F32 => evaluate::<f32>(&program, raw, path, dims),
        Kind::F64 => evaluate::<f64>(&program, raw, path, dims),
        Kind::Bool | Kind::String => Err(protocol()),
    }?)
}

/// Buffers of finished items, for the next item of a map to use.
struct Pool<T>(Vec<Vec<T>>);

impl<T: Cell> Pool<T> {
    /// A buffer of `len` cells whose contents are unspecified but initialized.
    fn take(&mut self, len: usize, allocations: &mut usize) -> Result<Vec<T>, Failure<'static>> {
        let fit = (0..self.0.len())
            .filter(|&at| len != 0 && self.0[at].capacity() >= len)
            .min_by_key(|&at| self.0[at].capacity());
        if let Some(at) = fit {
            let mut cells = self.0.swap_remove(at);
            cells.resize(len, T::default());
            return Ok(cells);
        }
        *allocations += usize::from(len != 0);
        staging(len)
    }

    /// As `take`, with every cell zero.
    fn zeroed(&mut self, len: usize, allocations: &mut usize) -> Result<Vec<T>, Failure<'static>> {
        let reused = !self.0.is_empty();
        let mut cells = self.take(len, allocations)?;
        if reused {
            cells.fill(T::default());
        }
        Ok(cells)
    }

    /// Keep the owned buffers of values that no slot will read again.
    fn recycle<'a>(&mut self, values: impl Iterator<Item = Option<Value<'a, T>>>)
    where
        T: 'a,
    {
        self.0
            .extend(values.flatten().filter_map(|value| match value.cells {
                Cow::Owned(cells) if cells.capacity() != 0 => Some(cells),
                _ => None,
            }));
    }
}

/// Stages whose boundaries are numbered from `first`.
struct Schedule<'p> {
    boundaries: &'p [Boundary<'static>],
    first: usize,
    fusions: &'p [Fusion],
}

/// The values computed so far. Slot `n` is the result of boundary `n - 1`; it
/// is a range of the cells of one root. Root 0 has the cells of every input.
struct Run<'r, T: Cell> {
    program: &'r Array<'static>,
    /// The shape of each input, and its range of root 0.
    inputs: Vec<(Vec<usize>, std::ops::Range<usize>)>,
    env: Bindings,
    /// `None` once its cells are freed.
    roots: Vec<Option<Value<'static, T>>>,
    live: Live,
    slots: Vec<usize>,
    shapes: Vec<Vec<usize>>,
    ranges: Vec<std::ops::Range<usize>>,
    pool: Pool<T>,
    /// How many maps are running, one inside another.
    maps: usize,
    /// Blocks of items that a lifted body finished, and maps that left it
    /// because an item failed.
    blocks: usize,
    reruns: usize,
    /// Cells computed so far, which sizes the blocks of a map.
    produced: usize,
    allocations: usize,
}

/// Which roots are still needed, outside maps. See `launcher_lifetimes.rs`.
#[derive(Default)]
struct Live {
    /// The last boundary that reads each slot.
    last: Vec<usize>,
    /// How many slots with reads to come hold each root.
    holds: Vec<usize>,
    /// Slots that hold roots, and how many slots have been looked at.
    holding: Vec<usize>,
    seen: usize,
    freed: usize,
    /// Of all roots, now and at most.
    bytes: usize,
    peak: usize,
}

/// Aim for this many computed cells per block of items, so that a lifted body
/// works in cache and its buffers stay small.
const BLOCK_CELLS: usize = 16 * 1024;

fn views<'v, T: Cell>(
    roots: &'v [Option<Value<'_, T>>],
    slots: &[usize],
    shapes: &[Vec<usize>],
    ranges: &[std::ops::Range<usize>],
    operands: &[usize],
) -> Result<Vec<Value<'v, T>>, Failure<'static>> {
    operands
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
        .ok_or_else(protocol)
}

impl<'r, T: Cell> Run<'r, T> {
    fn admit(&mut self, index: usize) -> Result<(), Failure<'static>> {
        let (shape, range) = self.inputs.get(index).ok_or_else(protocol)?.clone();
        let bounds = *self.program.bounds.get(index).ok_or_else(protocol)?;
        let cells = self
            .roots
            .first()
            .and_then(Option::as_ref)
            .and_then(|root| root.cells.get(range.clone()))
            .ok_or_else(protocol)?;
        T::validate(cells, bounds)
            .map_err(|error| tensor_failure(&self.program.input_error, error))?;
        self.produced += range.len();
        self.slots.push(0);
        self.shapes.push(shape);
        self.ranges.push(range);
        Ok(())
    }

    /// The roots that a slot keeps alive: its own, and those of all results of
    /// its stage, which later stages pick by number.
    fn held(&self, slot: usize) -> std::ops::Range<usize> {
        let stage = slot
            .checked_sub(1)
            .and_then(|at| self.program.boundaries.get(at)?.stage.as_ref());
        let results = stage
            .and_then(|stage| stage.layout.as_ref())
            .map_or(1, |layout| layout.results);
        self.slots[slot]..self.slots[slot] + results
    }

    /// Free every root that no later stage reads. Inside a map nothing is
    /// freed: its body runs again for the next item.
    fn free(&mut self) {
        if self.maps != 0 {
            return;
        }
        let bytes = |root: &Option<Value<'_, T>>| {
            root.as_ref().map_or(0, |root| match &root.cells {
                Cow::Owned(cells) => cells.capacity() * size_of::<T>(),
                Cow::Borrowed(_) => 0,
            })
        };
        self.live.bytes += self.roots[self.live.holds.len()..]
            .iter()
            .map(bytes)
            .sum::<usize>();
        self.live.peak = self.live.peak.max(self.live.bytes);
        self.live.holds.resize(self.roots.len(), 0);
        for slot in self.live.seen..self.slots.len() {
            // Not a slot inside a map or a fused region.
            if self.slots[slot] != usize::MAX {
                for root in self.held(slot) {
                    self.live.holds[root] += 1;
                }
                self.live.holding.push(slot);
            }
        }
        self.live.seen = self.slots.len();
        let next = self.slots.len() - 1;
        let mut holding = std::mem::take(&mut self.live.holding);
        holding.retain(|&slot| {
            if self.live.last.get(slot).is_none_or(|&last| last >= next) {
                return true;
            }
            for root in self.held(slot) {
                self.live.holds[root] -= 1;
                if self.live.holds[root] == 0 {
                    let root = self.roots[root].take();
                    self.live.bytes -= bytes(&root);
                    self.live.freed += usize::from(root.is_some());
                }
            }
            false
        });
        self.live.holding = holding;
    }

    fn push(&mut self, value: Value<'static, T>) {
        self.produced += value.cells.len();
        self.slots.push(self.roots.len());
        self.shapes.push(value.shape.clone());
        self.ranges.push(0..value.cells.len());
        self.roots.push(Some(value));
    }

    /// Forget every slot from `slot` and recycle every root from `root`.
    fn rewind(&mut self, slot: usize, root: usize) {
        self.slots.truncate(slot);
        self.shapes.truncate(slot);
        self.ranges.truncate(slot);
        self.pool.recycle(self.roots.drain(root..));
    }

    fn cells(&self, slot: usize) -> Result<&[T], Failure<'static>> {
        let root = self.slots.get(slot).and_then(|&root| self.roots.get(root));
        root.and_then(Option::as_ref)
            .and_then(|root| root.cells.get(self.ranges.get(slot)?.clone()))
            .ok_or_else(protocol)
    }

    /// Run a map: every stage of the body for the first item, then for the
    /// second. The first failure is therefore the reference's.
    fn each(
        &mut self,
        schedule: &Schedule<'_>,
        index: usize,
        stage: &Stage<'static>,
        each: &Each<'static>,
    ) -> Result<(), Failure<'static>> {
        let site = stage.shape_error.as_ref().ok_or_else(protocol)?;
        let refuse = |error| tensor_failure(site, error);
        let [count, cell @ ..] = self
            .shapes
            .get(stage.index)
            .ok_or_else(protocol)?
            .as_slice()
        else {
            return Err(protocol());
        };
        let (count, cell) = (*count, cell.to_vec());
        let source = *self.slots.get(stage.index).ok_or_else(protocol)?;
        let range = self.ranges.get(stage.index).ok_or_else(protocol)?.clone();
        let width = volume_checked(&cell).map_err(refuse)?;
        if count.checked_mul(width) != Some(range.len()) {
            return Err(protocol());
        }
        let stack = schedule
            .boundaries
            .get(each.end - schedule.first)
            .and_then(|boundary| boundary.stage.as_ref())
            .ok_or_else(protocol)?;
        if count == 0 {
            // No item runs, so no guard or stage of the body does either.
            let axes = each.empty.as_ref().ok_or_else(|| {
                refuse(TensorFailure::bounds(
                    "cannot infer result axes of an empty map",
                ))
            })?;
            let mut shape = vec![0];
            for axis in axes {
                shape.push(match axis {
                    EmptyAxis::Extent(extent) => {
                        extent.resolve(&self.shapes).ok_or_else(protocol)?
                    }
                    EmptyAxis::Entry(axis) => resolve(&[*axis], &self.env).map_err(refuse)?[0],
                });
            }
            volume_checked(&shape).map_err(refuse)?;
            self.hide(each.end + 1);
            self.push(Value {
                cells: Cow::Owned(vec![]),
                shape,
                kind: Cells::Element,
            });
            return Ok(());
        }
        let first_slot = index + 1;
        let first_root = self.roots.len();
        let mut stacked: Option<(Vec<T>, Vec<usize>, usize)> = None;
        let mut lifted = each.lifted.as_ref();
        let mut block = 1;
        let mut item = 0;
        self.maps += 1;
        while item < count {
            let items = block.min(count - item);
            if items > 1
                && let Some(body) = lifted
            {
                let (cells, _, step) = stacked.as_mut().ok_or_else(protocol)?;
                let start = range.start + item * width;
                let view = (
                    source,
                    start..start + items * width,
                    [&[items], &cell[..]].concat(),
                );
                let out = &mut cells[item * *step..(item + items) * *step];
                if self.block(each.end, body, view, out)? {
                    item += items;
                    self.blocks += 1;
                    continue;
                }
                // Some item of this block fails. Only the ordered form knows
                // which failure comes first.
                lifted = None;
                block = 1;
                self.reruns += 1;
            }
            self.rewind(first_slot, first_root);
            let before = self.produced;
            let start = range.start + item * width;
            self.slots.push(source);
            self.shapes.push(cell.clone());
            self.ranges.push(start..start + width);
            self.execute(schedule, each.end)?;
            if stacked.is_none() {
                let mut shape = vec![count];
                shape.extend(self.shapes.get(stack.index).ok_or_else(protocol)?);
                let total = volume_checked(&shape).map_err(refuse)?;
                let cells = self.pool.take(total, &mut self.allocations)?;
                stacked = Some((cells, shape, total / count));
                if lifted.is_some_and(|body| {
                    // Item shapes are equal, so the first item decides.
                    body.nested.iter().any(|&slot| {
                        self.shapes
                            .get(slot)
                            .and_then(|shape| shape.first())
                            .is_none_or(|&n| n == 0)
                    })
                }) {
                    lifted = None;
                }
                if lifted.is_some() {
                    let work = width.max(self.produced - before).max(1);
                    block = (BLOCK_CELLS / work).max(1);
                }
            }
            let (cells, _, step) = stacked.as_mut().expect("the first item sets it");
            let result = self.cells(stack.index)?;
            if result.len() != *step {
                return Err(protocol());
            }
            cells[item * *step..(item + 1) * *step].copy_from_slice(result);
            item += 1;
        }
        self.maps -= 1;
        let (cells, shape, _) = stacked.ok_or_else(protocol)?;
        if self.maps == 0 {
            // No enclosing map will read this body or repeat it.
            self.rewind(first_slot, first_root);
            self.hide(each.end + 1);
            self.pool.0.clear();
        }
        self.push(Value {
            cells: Cow::Owned(cells),
            shape,
            kind: Cells::Element,
        });
        Ok(())
    }

    /// Number later slots as if the body's slots before `end` existed.
    fn hide(&mut self, end: usize) {
        self.slots.resize(end, usize::MAX);
        self.shapes.resize(end, vec![]);
        self.ranges.resize(end, 0..0);
    }

    /// Run a lifted body over some items and write their results to `out`.
    /// Return false if any of them fails.
    fn block(
        &mut self,
        end: usize,
        body: &super::array_wire::Lifted<'static>,
        (source, range, shape): (usize, std::ops::Range<usize>, Vec<usize>),
        out: &mut [T],
    ) -> Result<bool, Failure<'static>> {
        let root = self.roots.len();
        let base = end + 1;
        if self.slots.len() != base {
            return Err(protocol());
        }
        let items = shape[0];
        self.slots.push(source);
        self.shapes.push(shape);
        self.ranges.push(range);
        let schedule = Schedule {
            boundaries: &body.boundaries,
            first: base,
            fusions: &[],
        };
        let done = match self.execute(&schedule, base + body.boundaries.len()) {
            Ok(()) => true,
            Err(failure) if failure.class == "host_abort" => return Err(failure),
            Err(_) => false,
        };
        if done {
            let result = self.cells(body.result)?;
            if body.result < base {
                // Every item has the first item's value.
                if result.len() * items != out.len() {
                    return Err(protocol());
                }
                if !result.is_empty() {
                    for out in out.chunks_exact_mut(result.len()) {
                        out.copy_from_slice(result);
                    }
                }
            } else if result.len() == out.len() {
                out.copy_from_slice(result);
            } else {
                return Err(protocol());
            }
        }
        self.rewind(base, root);
        Ok(done)
    }

    /// Run the stages up to boundary `end`, whose guards are checked but whose
    /// stage does not run.
    fn execute(&mut self, schedule: &Schedule<'_>, end: usize) -> Result<(), Failure<'static>> {
        loop {
            self.free();
            let index = self.slots.len() - 1;
            let boundary = match schedule.boundaries.get(index - schedule.first) {
                Some(boundary) => boundary,
                None if index == end => return Ok(()),
                None => return Err(protocol()),
            };
            let Self {
                program,
                env,
                roots,
                slots,
                shapes,
                ranges,
                pool,
                produced,
                allocations,
                ..
            } = self;
            for guard in &boundary.guards {
                let left = guard.left.resolve(shapes).ok_or_else(protocol)?;
                let right = guard.right.resolve(shapes).ok_or_else(protocol)?;
                if left != right {
                    let detail = format!("{}: {left} conflicts with {right}", guard.detail);
                    return Err(describe(&guard.diagnostic, "bounds", &detail));
                }
            }
            if index == end {
                return Ok(());
            }
            let stage = boundary.stage.as_ref().ok_or_else(protocol)?;
            if let Some(region) = schedule.fusions.iter().find(|region| region.start == index) {
                let views = views(roots, slots, shapes, ranges, &region.operands)?;
                let operands = views.iter().collect::<Vec<_>>();
                if let Some(value) = fuse(
                    program.vector,
                    region,
                    schedule.boundaries,
                    &operands,
                    pool,
                    allocations,
                )? {
                    // Preserve original slot numbering; no observer of these
                    // intermediate slots exists outside the fused region.
                    slots.resize(region.end, usize::MAX);
                    shapes.resize(region.end, Vec::new());
                    ranges.resize(region.end, 0..0);
                    self.push(value);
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
            if let Some(each) = &stage.each {
                self.each(schedule, index, stage, each)?;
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
                let bound = view_ops::bind_layout(layout, shapes, program.vector)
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
                // Roots are freed only between stages, so the kernel's read
                // loans outlive the call.
                let results = run_layout(stage, layout, bound, args, longest, pool, allocations)?;
                *produced += results.iter().map(|value| value.cells.len()).sum::<usize>();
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
                let axes = view_ops::resolve_axes(axes, shapes, env)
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
                if cells.len()
                    != volume_checked(shape).map_err(|error| tensor_failure(site, error))?
                {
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
                    let mut output = pool.take(layout.len(), allocations)?;
                    let width = layout.selected * layout.inner;
                    for outer in 0..layout.leading {
                        let from = (outer * layout.axis_extent + layout.start) * layout.inner;
                        let to = outer * width;
                        output[to..to + width]
                            .copy_from_slice(cells.get(from..from + width).ok_or_else(protocol)?);
                    }
                    self.push(Value {
                        cells: Cow::Owned(output),
                        shape: layout.shape,
                        kind: Cells::Element,
                    });
                }
                continue;
            }
            if matches!(stage.action, Action::Input) {
                self.admit(stage.index)?;
                continue;
            }
            let views = views(roots, slots, shapes, ranges, &stage.operands)?;
            let args = views.iter().collect::<Vec<_>>();
            let value = invoke(program.vector, stage, &args, pool, allocations)?;
            self.push(value);
        }
    }
}

fn evaluate<T: Cell>(
    program: &Array<'static>,
    raw: String,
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
    // The cells replace the text, which can be as large.
    drop(raw);
    let mut env = Bindings::new();
    let layouts = if program.vector {
        let axes = program.inputs.iter().map(Vec::as_slice).collect::<Vec<_>>();
        vector_input::check_dims(flat.len(), &axes, dims)
            .map_err(|why| describe(&program.input_error, "precondition", &why))?;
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
        env = bind_checked(&axes, flat.len(), dims)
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
            let start = offset;
            offset += shape.iter().product::<usize>();
            (shape, start..offset)
        })
        .collect::<Vec<_>>();
    let last = super::lifetimes::last_reads(program);
    #[cfg(tessera_launcher_test_allocations)]
    let last = planted(last);
    let mut run = Run {
        program,
        inputs,
        env,
        roots: vec![Some(Value {
            cells: Cow::Owned(flat),
            shape: vec![],
            kind: Cells::Element,
        })],
        live: Live {
            last,
            ..Live::default()
        },
        slots: vec![],
        shapes: vec![],
        ranges: vec![],
        pool: Pool(vec![]),
        maps: 0,
        blocks: 0,
        reruns: 0,
        produced: 0,
        allocations: 0,
    };
    run.admit(0)?;
    // Preconditions follow input admission and precede every stage.
    check_requirements(program, run.cells(0)?)?;
    let schedule = Schedule {
        boundaries: &program.boundaries,
        first: 0,
        fusions: &program.fusions,
    };
    run.execute(&schedule, program.boundaries.len() - 1)?;
    let Run {
        roots,
        live,
        slots,
        shapes,
        ranges,
        allocations,
        blocks,
        reruns,
        ..
    } = run;
    // Every stage has succeeded. Check every promise, in declaration order,
    // before formatting any field.
    let input = roots
        .first()
        .and_then(Option::as_ref)
        .and_then(|root| root.cells.get(ranges.first()?.clone()));
    check_promises(program, input, |slot| {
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
    let mut rendered = String::new();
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
        match &program.around {
            Some(around) => rendered.push_str(around[position]),
            None => {
                let open = if position == 0 { "⟨" } else { ", " };
                write!(rendered, "{open}{name}: ").unwrap();
            }
        }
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
    let last = program.around.as_ref().and_then(|around| around.last());
    rendered.push_str(last.unwrap_or(&"⟩"));
    rendered.push('\n');
    if std::env::var_os("TESSERA_NATIVE_ARRAY_STATS").as_deref() == Some("1".as_ref()) {
        let Live {
            freed, bytes, peak, ..
        } = live;
        eprintln!(
            "native-array-staging allocations={allocations} freed={freed} peak_bytes={peak} retained_bytes={bytes}"
        );
        if program
            .boundaries
            .iter()
            .any(|boundary| matches!(&boundary.stage, Some(stage) if stage.each.is_some()))
        {
            eprintln!("native-array-maps blocks={blocks} reruns={reruns}");
        }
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
    input: Option<&[T]>,
    published: impl Fn(usize) -> Option<(&'v [T], bool)>,
) -> Result<(), Failure<'static>> {
    use contract_rules::{Output, Verdict};
    for clause in program.contracts.iter().filter(|clause| clause.ensures) {
        let (cells, scalar) = published(clause.slot).ok_or_else(protocol)?;
        let rule = contract_rule(clause, scalar)?;
        let xs = input.and_then(T::integers).ok_or_else(protocol)?;
        let output = match (scalar, T::integers(cells).ok_or_else(protocol)?) {
            (true, &[y]) => Output::Int(y),
            (true, _) => return Err(protocol()),
            (false, ys) => Output::Vector(ys),
        };
        match contract_rules::ensures(rule, xs, output) {
            Verdict::Holds => {}
            Verdict::Unevaluable => {
                let site = clause.evaluation.as_ref().ok_or_else(protocol)?;
                return Err(describe(site, stopped(site, "predicate_evaluation"), ""));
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

/// Wrong lifetimes for the tests: every read one stage too early, or no root
/// freed at all.
#[cfg(tessera_launcher_test_allocations)]
fn planted(mut last: Vec<usize>) -> Vec<usize> {
    use super::lifetimes::END;
    let last_stage = last.len().saturating_sub(2);
    match std::env::var("TESSERA_TEST_ARRAY_LIFETIMES").as_deref() {
        Ok("early") => {
            for (slot, last) in last.iter_mut().enumerate() {
                // A slot without a later read stays as it is.
                if *last == END {
                    *last = last_stage;
                } else if *last >= slot.max(1) {
                    *last -= 1;
                }
            }
        }
        Ok("never") => last.fill(END),
        _ => {}
    }
    last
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
    pool: &mut Pool<T>,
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
        output = pool.take(count, allocations)?;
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
    Ok(describe(diagnostic, arithmetic(diagnostic), &lane))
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
    pool: &mut Pool<T>,
    allocations: &mut usize,
) -> Result<Vec<Value<'static, T>>, Failure<'static>> {
    let mut buffers = bound
        .buffers
        .into_iter()
        .map(|shape| {
            let cells = pool.zeroed(shape.iter().product(), allocations)?;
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
            let (class, lanes) = match *lanes {
                Layout::TOKEN => ("bounds", 0),
                lanes => (arithmetic(diagnostic), usize::from(lanes)),
            };
            let [_, count, indices @ ..] = failure;
            if count != lanes as u64 || indices[..lanes].iter().any(|&i| i >= longest as u64) {
                return Err(protocol());
            }
            let detail = match lanes {
                0 => String::new(),
                1 => indices[0].to_string(),
                _ => format!("i={}, j={}", indices[0], indices[1]),
            };
            Err(describe(diagnostic, class, &detail))
        }
        _ => Err(protocol()),
    }
}

fn invoke<T: Cell>(
    vector: bool,
    stage: &Stage<'static>,
    operands: &[&Value<'_, T>],
    pool: &mut Pool<T>,
    allocations: &mut usize,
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
        output = pool.take(logical_limit, allocations)?;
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
