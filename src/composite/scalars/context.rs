//! Give a literal the type its surroundings need, after both are known.
use super::*;

/// How often one loop may widen its starting state. A step such as
/// `state ↦ Some(state)` would otherwise widen it forever.
const MAX_WIDENINGS: usize = 8;

/// How many steps and outputs read each slot. Names do not count, and neither
/// does a loop's own view of its starting state.
pub(super) fn readers(steps: &[Step], outputs: &[(String, usize)]) -> Vec<usize> {
    let mut readers = vec![0; steps.len() + 1];
    for step in steps {
        if !matches!(step.op, ScalarOp::LoopInput { .. } | ScalarOp::FoldState) {
            readers[step.src] += 1;
        }
        for id in step.op.operands() {
            readers[id] += 1;
        }
    }
    for (_, id) in outputs {
        readers[*id] += 1;
    }
    readers
}

/// Whether `id` is a value built in place, and read once, that can have type
/// `kind`. Values read elsewhere keep the type those readers already saw.
fn adoptable(id: usize, kind: &Kind, readers: &[usize], steps: &[Step], slots: &[Kind]) -> bool {
    if kind.accepts(&slots[id]) {
        return true;
    }
    let Some(step) = id.checked_sub(1).and_then(|i| steps.get(i)) else {
        return false;
    };
    let part = |id: usize, kind: &Kind| adoptable(id, kind, readers, steps, slots);
    readers[id] == 1
        && match (&step.op, kind) {
            // Its Ints with known bounds have the sized type already.
            (ScalarOp::Collection(_), Kind::Seq(item))
                if item.sized() && slots[id].element().as_ref() == Some(&**item) =>
            {
                true
            }
            (ScalarOp::Collection(items), Kind::Seq(item)) => {
                items.iter().all(|&id| part(id, item))
            }
            (ScalarOp::Product(layout, _), _) => product_parts(layout, kind)
                .is_some_and(|parts| parts.iter().all(|(id, kind)| part(*id, kind))),
            (ScalarOp::Sum(Sum::Some), Kind::Option(item))
            | (ScalarOp::Transition { stop: false }, Kind::Transition(item, _))
            | (ScalarOp::Transition { stop: true }, Kind::Transition(_, item)) => {
                part(step.src, item)
            }
            (ScalarOp::Sum(Sum::Ok), Kind::Result(item, _))
            | (ScalarOp::Sum(Sum::Err), Kind::Result(_, item)) => part(step.src, item),
            _ => false,
        }
}

pub(super) fn product_parts<'a>(layout: &Layout<usize>, kind: &'a Kind) -> Option<Vec<(usize, &'a Kind)>> {
    let mut parts = Vec::new();
    match (layout, kind) {
        (Layout::Leaf(id), kind) => parts.push((*id, kind)),
        (Layout::Tuple(items), Kind::Tuple(kinds)) if items.len() == kinds.len() => {
            for (item, kind) in items.iter().zip(kinds.iter()) {
                parts.extend(product_parts(item, kind)?);
            }
        }
        (Layout::Record(fields), Kind::Record(kinds)) if fields.len() == kinds.len() => {
            for ((name, item), (key, kind)) in fields.iter().zip(kinds.iter()) {
                if name != key {
                    return None;
                }
                parts.extend(product_parts(item, kind)?);
            }
        }
        _ => return None,
    }
    Some(parts)
}

/// Give the value built at `id` type `kind`, but only the lengths that the value
/// itself proves. Nothing compares them here (bn-143g0).
fn adopt(id: usize, kind: &Kind, readers: &[usize], steps: &[Step], slots: &mut [Kind]) {
    let Some(step) = id.checked_sub(1).and_then(|i| steps.get(i)) else {
        return;
    };
    if readers[id] != 1 {
        return;
    }
    match (&step.op, kind) {
        (ScalarOp::Collection(items), Kind::Seq(item)) => {
            for &id in items {
                adopt(id, item, readers, steps, slots);
            }
        }
        (ScalarOp::Product(layout, _), _) => {
            for (id, kind) in product_parts(layout, kind).into_iter().flatten() {
                adopt(id, kind, readers, steps, slots);
            }
        }
        (ScalarOp::Sum(Sum::None), Kind::Option(_)) => {}
        (ScalarOp::Sum(Sum::Some), Kind::Option(item))
        | (ScalarOp::Transition { stop: false }, Kind::Transition(item, _))
        | (ScalarOp::Transition { stop: true }, Kind::Transition(_, item))
        | (ScalarOp::Sum(Sum::Ok), Kind::Result(item, _))
        | (ScalarOp::Sum(Sum::Err), Kind::Result(_, item)) => {
            adopt(step.src, item, readers, steps, slots);
        }
        _ => return,
    }
    slots[id] = kind.proved_by(&slots[id]);
}

/// A number written where a U8 is needed is one if it fits, and a list of
/// such numbers is Bytes where Bytes are needed.
pub(super) fn byte_literal(
    op: &mut ScalarOp,
    index: usize,
    uses: &[usize],
    steps: &[Step],
    hint: Option<&Kind>,
) -> Option<Kind> {
    let byte = |op: &ScalarOp| match op {
        ScalarOp::Constant(Scalar::Int(value), _) => u8::try_from(value.word_or_error().ok()?).ok(),
        _ => None,
    };
    match (&*op, hint?) {
        (ScalarOp::Constant(..), Kind::U8) if uses[index + 1] == 1 => {
            byte(op).map(|_| Kind::U8)
        }
        (ScalarOp::Collection(items), Kind::Bytes) => {
            let bytes = items
                .iter()
                .map(|&id| byte(&steps.get(id.checked_sub(1)?)?.op))
                .collect::<Option<Vec<u8>>>()?;
            *op = ScalarOp::Constant(Scalar::Bytes(bytes.into()), None);
            Some(Kind::Bytes)
        }
        _ => None,
    }
}

pub(super) fn branch_results(op: &ScalarOp) -> Vec<usize> {
    match op {
        ScalarOp::Select { arms, .. } => arms.iter().map(|arm| arm.result).collect(),
        ScalarOp::Match(branch) => branch
            .blocks
            .iter()
            .skip(1)
            .step_by(2)
            .map(|body| body.result)
            .collect(),
        _ => vec![],
    }
}

/// The type of the value built at `id` if every list literal in it is a `Seq`.
fn loosened(id: usize, readers: &[usize], steps: &[Step], slots: &[Kind]) -> Kind {
    let kind = &slots[id];
    let Some(step) = id.checked_sub(1).and_then(|i| steps.get(i)) else {
        return kind.clone();
    };
    if readers[id] != 1 {
        return kind.clone();
    }
    let part = |id: usize| loosened(id, readers, steps, slots);
    match (&step.op, kind) {
        (ScalarOp::Collection(items), Kind::Dense(..)) => items
            .iter()
            .try_fold(Kind::Bottom, |kind, &id| kind.common(&part(id)))
            .map_or_else(|| kind.clone(), Kind::seq),
        (ScalarOp::Product(layout, _), _) => {
            Kind::from_layout(layout, |&id| Some(part(id))).unwrap_or_else(|| kind.clone())
        }
        (ScalarOp::Sum(Sum::Some), Kind::Option(_)) => Kind::Option(part(step.src).into()),
        _ => kind.clone(),
    }
}

/// Where branches meet, or beside other items of a list, a list literal takes
/// its `Seq` type from the others. So does a fallback or a new map value.
pub(super) fn match_siblings(
    op: &ScalarOp,
    src: usize,
    readers: &[usize],
    steps: &[Step],
    slots: &mut [Kind],
) {
    let beside = match (op, &slots[src]) {
        (ScalarOp::Sum(Sum::GetOr(id)), Kind::Option(kind) | Kind::Result(kind, _)) => {
            Some((*id, kind))
        }
        (
            ScalarOp::Text(TextOp::Table(tables::TableOp::MapInsert), [_, Some(id)]),
            Kind::Map(_, kind),
        ) => Some((*id, kind)),
        _ => None,
    };
    if let Some((id, kind)) = beside {
        let kind = kind.as_ref().clone();
        if !kind.accepts(&slots[id]) && adoptable(id, &kind, readers, steps, slots) {
            adopt(id, &kind, readers, steps, slots);
        }
        return;
    }
    if let ScalarOp::Collection(items) = op {
        let Some(kind) = items
            .iter()
            .map(|&id| &slots[id])
            .find(|kind| kind.mentions_sequence())
            .cloned()
        else {
            return;
        };
        for &id in items {
            if slots[id].common(&kind).is_none() && adoptable(id, &kind, readers, steps, slots) {
                adopt(id, &kind, readers, steps, slots);
            }
        }
        return;
    }
    let results = branch_results(op);
    for &id in &results {
        for &other in &results {
            let (own, kind) = (one_state(&slots[id]), one_state(&slots[other]));
            if kind.mentions_sequence()
                && own.common(&kind).is_none()
                && adoptable(id, &kind, readers, steps, slots)
            {
                adopt(id, &kind, readers, steps, slots);
            }
        }
    }
}

/// `Continue(names)` says nothing about what `Stop` holds. Assume the same type,
/// so that a literal in the other branch is read that way if it can be.
fn one_state(kind: &Kind) -> Kind {
    match kind {
        Kind::Transition(state, stop) if **state == Kind::Bottom => {
            Kind::transition(stop.as_ref().clone())
        }
        Kind::Transition(state, stop) if **stop == Kind::Bottom => {
            Kind::transition(state.as_ref().clone())
        }
        kind => kind.clone(),
    }
}

/// The type a branch or inner loop probably has, although part of it could not
/// be checked. `None → Some(x)` gives the type of a match on its own.
fn guess(op: &ScalarOp, slots: &[Kind]) -> Option<Kind> {
    if let Some((seed, _)) = loop_state(op) {
        let state = slots[seed].common(next_state(op, slots)?)?;
        return Some(match op {
            ScalarOp::Repeat(repeat) if repeat.kind.collects() => Kind::seq(state),
            ScalarOp::Repeat(repeat) if repeat.kind == Repetition::LoopFuel => {
                match &slots[repeat.body.result] {
                    Kind::Transition(_, stop) => Kind::result(state.stopped(stop), state),
                    _ => Kind::result(state.clone(), state),
                }
            }
            ScalarOp::Repeat(repeat) if repeat.kind == Repetition::LoopDecreasing => {
                match &slots[repeat.body.result] {
                    Kind::Transition(_, stop) => state.stopped(stop),
                    _ => state,
                }
            }
            ScalarOp::TryFold { .. } => Kind::result(state, Kind::Bottom),
            _ => state,
        });
    }
    branch_results(op)
        .into_iter()
        .try_fold(Kind::Bottom, |kind, id| kind.common(&slots[id]))
}

/// The slots of a loop's starting state and of the state its body reads.
fn loop_state(op: &ScalarOp) -> Option<(usize, usize)> {
    match op {
        ScalarOp::Repeat(repeat) => Some((repeat.seed?, repeat.state?)),
        ScalarOp::TryFold {
            seed, arguments, ..
        } => Some((*seed, arguments[0])),
        _ => None,
    }
}

/// The type of the state that a loop's step returns.
fn next_state<'a>(op: &ScalarOp, slots: &'a [Kind]) -> Option<&'a Kind> {
    match op {
        ScalarOp::Repeat(repeat) => Some(match &slots[repeat.body.result] {
            Kind::Transition(state, stop) if repeat.kind.takes_transition() => {
                if **state == Kind::Bottom { stop } else { state }
            }
            next => next,
        }),
        ScalarOp::TryFold { body, .. } => match &slots[body.result] {
            Kind::Result(next, _) => Some(next),
            _ => None,
        },
        _ => None,
    }
}

struct Loop {
    seed: usize,
    /// The first step of the body, which reads the state.
    start: usize,
    end: usize,
    widened: usize,
    /// The first problem that appeared while the starting state held a `Vec`
    /// literal, and the step that had it.
    loosened: Option<(usize, String)>,
}

/// Loops can start from `None()` or `Ok(0)`, whose type is not complete until
/// the step's result is known. Check such a body once with what is known, and
/// take the state's type from its result. Then check it again.
pub(super) struct Loops {
    loops: Vec<Loop>,
    /// The first problem found while a state's type was incomplete.
    deferred: Option<(usize, String)>,
}

impl Loops {
    pub(super) fn new(steps: &[Step]) -> Self {
        let mut loops = Vec::new();
        for (end, step) in steps.iter().enumerate() {
            if let Some((seed, state)) = loop_state(&step.op) {
                loops.push(Loop {
                    seed,
                    start: state - 1,
                    end,
                    widened: 0,
                    loosened: None,
                });
            }
        }
        Self {
            loops,
            deferred: None,
        }
    }

    fn incomplete(&self, index: usize, slots: &[Kind]) -> bool {
        self.loops.iter().any(|each| {
            each.start <= index && index < each.end && slots[each.seed].has_unresolved_component()
        })
    }

    /// A list literal in a starting state is a `Vec` of that length. If the step
    /// at `index` cannot use it, read the literal as a `Seq` and return the
    /// first step to check again.
    pub(super) fn loosen_state(
        &mut self,
        index: usize,
        readers: &[usize],
        steps: &[Step],
        slots: &mut [Kind],
        error: &mut String,
    ) -> Option<usize> {
        // Inner loops end first, so they come first.
        for each in &mut self.loops {
            if index < each.start || each.end < index {
                continue;
            }
            if let Some((step, first)) = &each.loosened {
                // It got no further, so report the problem as it first appeared.
                if index <= *step {
                    error.clone_from(first);
                }
                continue;
            }
            let kind = loosened(each.seed, readers, steps, slots);
            if kind == slots[each.seed] || !adoptable(each.seed, &kind, readers, steps, slots) {
                continue;
            }
            adopt(each.seed, &kind, readers, steps, slots);
            each.loosened = Some((index, error.clone()));
            if matches!(self.deferred, Some((step, _)) if step >= each.start) {
                self.deferred = None;
            }
            return Some(each.start);
        }
        None
    }

    /// Steps from `start` on are checked again because a loop now works on a
    /// sized type, so the starting states among them are literals again.
    pub(super) fn restart(&mut self, start: usize) {
        for each in &mut self.loops {
            if each.seed > start {
                each.loosened = None;
                each.widened = 0;
            }
        }
        if matches!(self.deferred, Some((step, _)) if step >= start) {
            self.deferred = None;
        }
    }

    /// Put a problem aside while the state's type is incomplete.
    pub(super) fn defer(
        &mut self,
        index: usize,
        op: &ScalarOp,
        slots: &[Kind],
        error: String,
    ) -> Result<Kind, String> {
        if !self.incomplete(index, slots) {
            return Err(error);
        }
        self.deferred.get_or_insert((index, error));
        Ok(guess(op, slots).unwrap_or(Kind::Bottom))
    }

    /// Report a problem that completing the state's type did not solve.
    pub(super) fn report(&mut self, index: usize, slots: &[Kind]) -> Result<(), String> {
        if self.deferred.is_some() && !self.incomplete(index, slots) {
            return Err(self.deferred.take().expect("checked problem").1);
        }
        Ok(())
    }

    /// Complete the type of the state of the loop at `index`, and return the
    /// first step to check again.
    pub(super) fn widen_state(
        &mut self,
        index: usize,
        readers: &[usize],
        steps: &[Step],
        slots: &mut [Kind],
    ) -> Result<Option<usize>, String> {
        let Ok(at) = self.loops.binary_search_by_key(&index, |each| each.end) else {
            return Ok(None);
        };
        let each = &mut self.loops[at];
        let step = &steps[index];
        let Some(next) = next_state(&step.op, slots) else {
            return Ok(None);
        };
        let seed = &slots[each.seed];
        if !seed.has_unresolved_component() || seed.accepts(next) {
            return Ok(None);
        }
        let plain = || seed.completed(&sized::lowered(next, seed)?);
        let Some(wider) = seed.completed(next).or_else(plain) else {
            return Ok(None);
        };
        if each.widened == MAX_WIDENINGS {
            return Err(format!(
                "line {}: the type of the {} state grows with every step",
                step.line,
                step.op.name()
            ));
        }
        each.widened += 1;
        adopt(each.seed, &wider, readers, steps, slots);
        if slots[each.seed] != wider {
            return Ok(None);
        }
        if matches!(self.deferred, Some((step, _)) if step >= each.start) {
            self.deferred = None;
        }
        Ok(Some(each.start))
    }
}
