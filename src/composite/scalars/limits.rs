use super::integer::Integer;
use super::{
    Binary, Evaluation, Exit, Interpolation, Kind, Plan, Repetition, Scalar, ScalarOp, Step, Sum,
    TextOp, Unary,
};
use crate::{ExecutionFailure, ExecutionLimits, FailureClass, SourceSpan, modules::TaskOp};

#[derive(Default)]
pub(super) struct Meter {
    work: Option<Counter>,
    memory: Option<Counter>,
}

struct Counter {
    used: usize,
    limit: usize,
    exceeded: bool,
}

impl Counter {
    fn charge(&mut self, amount: usize, unit: &'static str) -> Result<(), ExecutionFailure> {
        let requested = self.used.checked_add(amount).ok_or_else(|| {
            ExecutionFailure::new(FailureClass::ResourceLimit, unit, "resource count overflow")
        })?;
        if requested > self.limit {
            self.exceeded = true;
            return Err(ExecutionFailure::new(
                FailureClass::ResourceLimit,
                unit,
                format!(
                    "{unit} limit exceeded: requested {requested}, permitted {}",
                    self.limit
                ),
            )
            .with_counts(unit, requested, self.limit));
        }
        self.used = requested;
        Ok(())
    }
}

fn at(mut failure: ExecutionFailure, step: &Step) -> ExecutionFailure {
    if failure.class == FailureClass::ResourceLimit {
        failure.operation = Some(step.op.name().into());
    }
    failure.declaration = step.origin.clone().map(Box::new);
    failure.call = step.call.clone().map(Box::new);
    failure
}

// A container costs one unit for its backing and one per field/element.
// A reference to an existing backing contributes only its containing slot.
pub(super) fn buffer(len: usize) -> usize {
    1 + len
}

impl Meter {
    pub(super) fn new(limits: ExecutionLimits) -> Self {
        let counter = |limit| Counter {
            used: 0,
            limit,
            exceeded: false,
        };
        Self {
            work: limits.work.map(counter),
            memory: limits.memory.map(counter),
        }
    }

    /// Whether the program has used up a limit, so nothing more can run.
    pub(super) fn exceeded(&self) -> bool {
        [&self.work, &self.memory]
            .into_iter()
            .flatten()
            .any(|counter| counter.exceeded)
    }

    pub(super) fn tracks_memory(&self) -> bool {
        self.memory.is_some()
    }

    pub(super) fn admit(
        &mut self,
        slots: usize,
        inputs: &[Scalar],
        site: Option<&SourceSpan>,
    ) -> Result<(), ExecutionFailure> {
        if let Some(memory) = &mut self.memory {
            let located = |mut failure: ExecutionFailure| {
                failure.declaration = site.cloned().map(Box::new);
                failure
            };
            memory
                .charge(buffer(slots), "memory_units")
                .map_err(located)?;
            memory
                .charge(buffer(inputs.len()), "memory_units")
                .map_err(located)?;
            // Launcher decoding constructs a tree, so there are no shared
            // backing allocations among these roots. Slot zero aliases it.
            for input in inputs {
                input_memory(memory, input).map_err(located)?;
            }
        }
        Ok(())
    }

    pub(super) fn step(
        &mut self,
        step: &Step,
        slots: usize,
        values: &[Scalar],
    ) -> Result<(), ExecutionFailure> {
        self.work(step)?;
        if self.work.is_some() || self.memory.is_some() {
            self.large(step, values)?;
        }
        if self.memory.is_some() {
            let allocation = match &step.op {
                ScalarOp::Collection(items) => buffer(items.len()),
                ScalarOp::Product(layout, _) => product_memory(layout),
                ScalarOp::Construct(ctor, args) => buffer(args.len()) + buffer(ctor.case.len()),
                // A range has a length without being a list.
                ScalarOp::Map { .. } => buffer(super::value_ops::linear_len(&values[step.src])),
                // Bound a full sparse capture/parked slot set and the dense
                // working slots used on resume. The reservation is for the
                // job's lifetime, even if it is cancelled without dispatch.
                ScalarOp::Task(TaskOp::Spawn, _) => 2 * buffer(slots),
                ScalarOp::Task(TaskOp::Join, _)
                | ScalarOp::MapErr { .. }
                | ScalarOp::PairInput(_)
                | ScalarOp::TryFold { .. }
                | ScalarOp::Transition { .. }
                | ScalarOp::Text(TextOp::BadSegmentOffset, _)
                | ScalarOp::Sum(Sum::Some | Sum::Ok | Sum::Err) => buffer(1),
                // Reserve room for the Result and the longest error text.
                ScalarOp::Binary(Binary::QuotientResult, _) => {
                    buffer(1) + buffer(super::runtime::DIVISION_BY_ZERO.len())
                }
                ScalarOp::Repeat(repeat) if repeat.kind == Repetition::LoopFuel => buffer(1),
                // A loop can double these on every pass.
                ScalarOp::Text(TextOp::ConcatSeq, _) => match &values[step.src] {
                    Scalar::Seq(parts) => buffer(parts.iter().map(payload).sum()),
                    _ => 0,
                },
                ScalarOp::Text(TextOp::JoinLiteral, args) => match &values[step.src] {
                    Scalar::Seq(pieces) => {
                        let separator = args[0].map_or(0, |id| payload(&values[id]));
                        buffer(pieces.iter().map(|piece| payload(piece) + separator).sum())
                    }
                    _ => 0,
                },
                ScalarOp::Interpolate(parts) => buffer(
                    parts
                        .iter()
                        .map(|part| match part {
                            Interpolation::Text(text) => text.len(),
                            Interpolation::Value(id) => payload(&values[*id]),
                        })
                        .sum(),
                ),
                _ => 0,
            };
            self.allocate(step, allocation)?;
        }
        Ok(())
    }

    pub(super) fn enter_call(&mut self, step: &Step, slots: usize) -> Result<(), ExecutionFailure> {
        self.work(step)?;
        self.allocate(step, buffer(slots))
    }

    fn work(&mut self, step: &Step) -> Result<(), ExecutionFailure> {
        if let Some(work) = &mut self.work {
            work.charge(1, "work_steps")
                .map_err(|error| at(error, step))?;
        }
        Ok(())
    }

    /// Arithmetic on Ints beyond 64 bits, before it is done: a step of work for
    /// each word read, more for × and `quotient`, and the words of the result.
    /// Programs with a limit have no list arithmetic (`check_execution_limits`).
    #[inline(always)] // Before each step of a program with a limit.
    fn large(&mut self, step: &Step, values: &[Scalar]) -> Result<(), ExecutionFailure> {
        if !matches!(step.op, ScalarOp::Binary(..) | ScalarOp::Unary(Unary::Neg)) {
            return Ok(());
        }
        let Scalar::Int(left) = &values[step.src] else {
            return Ok(());
        };
        let (op, right) = match &step.op {
            ScalarOp::Binary(op, right) => match &values[*right] {
                Scalar::Int(right) => (*op, right),
                _ => return Ok(()),
            },
            ScalarOp::Unary(Unary::Neg) => (Binary::Sub, left),
            _ => return Ok(()),
        };
        if super::integer::stays_word(op, left, right) {
            return Ok(());
        }
        self.charge_large(step, op, left, right)
    }

    #[cold]
    fn charge_large(
        &mut self,
        step: &Step,
        op: Binary,
        left: &Integer,
        right: &Integer,
    ) -> Result<(), ExecutionFailure> {
        if let Some(work) = &mut self.work {
            work.charge(super::integer::work(op, left, right), "work_steps")
                .map_err(|error| at(error, step))?;
        }
        self.allocate(step, super::integer::result_words(op, left, right))
    }

    pub(super) fn allocate(&mut self, step: &Step, units: usize) -> Result<(), ExecutionFailure> {
        if let Some(memory) = &mut self.memory {
            memory
                .charge(units, "memory_units")
                .map_err(|error| at(error, step))?;
        }
        Ok(())
    }
}

/// Items or bytes copied when `value` is joined to another.
fn payload(value: &Scalar) -> usize {
    match value {
        Scalar::Seq(items) => items.len(),
        Scalar::Bytes(bytes) => bytes.len(),
        Scalar::String(text) => text.len(),
        // A word has at most 20 digits.
        Scalar::Int(value) => 1 + 20 * value.extra_words(),
        _ => 1,
    }
}

impl Evaluation<'_, '_, '_> {
    pub(super) fn enter_iteration(&mut self, step: &Step) -> Result<(), Exit> {
        if self.meter.work.is_some() || self.meter.memory.is_some() {
            self.tasks.check_cancelled()?;
            self.meter.work(step)?;
        }
        Ok(())
    }
}

fn input_memory(memory: &mut Counter, value: &Scalar) -> Result<(), ExecutionFailure> {
    match value {
        Scalar::String(text) => memory.charge(buffer(text.len()), "memory_units")?,
        Scalar::Bytes(bytes) => memory.charge(buffer(bytes.len()), "memory_units")?,
        Scalar::Seq(_) | Scalar::Tuple(_) => {
            let items: &[Scalar] = match value {
                Scalar::Seq(items) => items,
                Scalar::Tuple(items) => items,
                _ => unreachable!("matched above"),
            };
            memory.charge(buffer(items.len()), "memory_units")?;
            for item in items {
                input_memory(memory, item)?;
            }
        }
        Scalar::Record(fields) => {
            memory.charge(buffer(fields.len()), "memory_units")?;
            for (name, item) in fields.iter() {
                memory.charge(buffer(name.len()), "memory_units")?;
                input_memory(memory, item)?;
            }
        }
        Scalar::Option(Some(item)) | Scalar::Result(Ok(item) | Err(item)) => {
            memory.charge(buffer(1), "memory_units")?;
            input_memory(memory, item)?;
        }
        Scalar::Option(None)
        | Scalar::Unit
        | Scalar::Int(_)
        | Scalar::Real(_)
        | Scalar::F32(_)
        | Scalar::Bool(_)
        | Scalar::Rune(_) => {}
        _ => return Err(unsupported("input")),
    }
    Ok(())
}

fn product_memory(layout: &crate::products::Layout<usize>) -> usize {
    use crate::products::Layout;
    match layout {
        Layout::Leaf(_) => 0,
        Layout::Tuple(items) => {
            buffer(items.len()) + items.iter().map(product_memory).sum::<usize>()
        }
        Layout::Record(fields) => {
            buffer(fields.len())
                + fields
                    .iter()
                    .map(|(name, field)| buffer(name.len()) + product_memory(field))
                    .sum::<usize>()
        }
    }
}

fn supported_kind(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(item) | Kind::Option(item) | Kind::Task(item) => supported_kind(item),
        Kind::Result(ok, err) | Kind::Transition(ok, err) => {
            supported_kind(ok) && supported_kind(err)
        }
        Kind::Tuple(items) => items.iter().all(supported_kind),
        Kind::Record(fields) => fields.iter().all(|(_, kind)| supported_kind(kind)),
        Kind::Applied(_, args) => args.iter().all(supported_kind),
        Kind::Int(_)
        | Kind::I64
        | Kind::U8
        | Kind::Real
        | Kind::F32
        | Kind::Bool
        | Kind::Unit
        | Kind::Rune
        | Kind::Bottom
        | Kind::String
        | Kind::Bytes
        | Kind::Nominal(_) => true,
        _ => false,
    }
}

fn unsupported(operation: &str) -> ExecutionFailure {
    ExecutionFailure::unsupported_target(
        operation,
        "scalar execution contracts",
        format!("{operation} is outside scalar execution contract support"),
    )
}

impl Plan {
    pub(crate) fn check_execution_limits(
        &self,
        limits: ExecutionLimits,
    ) -> Result<(), ExecutionFailure> {
        if !limits.enabled() {
            return Ok(());
        }
        if !self.inputs.iter().all(supported_kind) {
            let mut failure = unsupported("input");
            failure.declaration = self.signature.clone().map(Box::new);
            return Err(failure);
        }
        for (i, step) in self.steps.iter().enumerate() {
            let supported = match &step.op {
                ScalarOp::Argument(_)
                | ScalarOp::Constant(..)
                | ScalarOp::Collection(_)
                | ScalarOp::Product(..)
                | ScalarOp::Construct(..)
                | ScalarOp::Ascribe(..)
                | ScalarOp::ToSeq
                | ScalarOp::Field(_)
                | ScalarOp::MatchProject(_)
                | ScalarOp::Match(_)
                | ScalarOp::Unary(_)
                | ScalarOp::Binary(..)
                | ScalarOp::Sum(_)
                | ScalarOp::Text(TextOp::Length | TextOp::IsOk | TextOp::BadSegmentOffset, _)
                | ScalarOp::Boundary(_)
                | ScalarOp::Contract { .. }
                | ScalarOp::MapErrInput
                | ScalarOp::PairInput(_)
                | ScalarOp::MapErr { .. }
                | ScalarOp::Map {
                    parallel: false, ..
                }
                | ScalarOp::MapItem
                | ScalarOp::FoldItem
                | ScalarOp::FoldState
                | ScalarOp::TryFold { .. }
                | ScalarOp::Select { .. }
                | ScalarOp::Logical { .. }
                | ScalarOp::Chain(_)
                | ScalarOp::Repeat(_)
                | ScalarOp::Recurse(..)
                | ScalarOp::LoopInput { .. }
                | ScalarOp::Shrinks(_)
                | ScalarOp::Transition { .. } => true,
                ScalarOp::Text(TextOp::Index, _) => matches!(self.slots[step.src], Kind::Seq(_)),
                ScalarOp::TaskPair(pair) if !pair.op.serves() => true,
                ScalarOp::Task(..) | ScalarOp::TaskGroup(_) | ScalarOp::TaskPair(_)
                    if limits.require_termination =>
                {
                    return Err(at(
                        ExecutionFailure::new(
                            FailureClass::Precondition,
                            "termination",
                            "static termination is unavailable for task scheduling",
                        ),
                        step,
                    ));
                }
                ScalarOp::Task(..) | ScalarOp::TaskPair(_) => true,
                // Groups require separate reservations for recycled frames,
                // active tickets, and ordered output; the spawn meter
                // cannot account for their allocations.
                ScalarOp::TaskGroup(_) => false,
                _ => false,
            };
            if !supported || !supported_kind(&self.slots[i + 1]) {
                return Err(at(unsupported(step.op.name()), step));
            }
        }
        for function in &self.recursive {
            function.check_execution_limits(limits)?;
        }
        if limits.require_termination {
            let unresolved = self
                .refinement_obligations(|span| Some(span.clone()))
                .into_iter()
                .find(|fact| {
                    (fact.predicate == "loop terminates successfully"
                        || fact.predicate == "loop reaches Stop before fuel runs out")
                        && fact.status != crate::modules::RefinementStatus::Proved
                });
            if let Some(fact) = unresolved {
                let mut failure = ExecutionFailure::new(
                    FailureClass::Precondition,
                    "termination",
                    format!(
                        "cannot establish static termination for {}: {}",
                        fact.operation, fact.reason
                    ),
                );
                failure.declaration = fact.site.map(Box::new);
                failure.call = fact.call.map(Box::new);
                return Err(failure);
            }
        }
        Ok(())
    }
}
