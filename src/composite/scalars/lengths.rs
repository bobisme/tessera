//! Which lengths are equal although no type says how long they are (bn-3hurw).
//!
//! Every axis of an array, and every `Seq`, has a [`Witness`]: the place where
//! its length first appeared. Two places with the same witness have the same
//! length. Different witnesses say nothing. An operation that is not listed in
//! [`Walk::step`] makes a witness of its own, so one that is forgotten refuses
//! a program and never accepts a wrong one.
//!
//! What a user of the table compares is a [`Term`]: the number, if some type says
//! it, or else the witness. Two equal terms are the same length in every run. All
//! checks ask [`Lengths::term`], so they agree about what is known.
//!
//! The table is computed from the finished plan and not stored in it, so no
//! pass can leave it stale. A slot inside the body of a loop has one value in
//! each turn; its witness is about that turn, and never leaves the loop.
use super::{
    Kind, Plan, ScalarOp, Step, TextOp, context, patterns::Projection, repetition::Repetition,
};
use crate::{SourceSpan, products::Layout};
use std::collections::{BTreeMap, BTreeSet};

/// The tuple and record fields that lead to a value, and one of its axes.
pub(super) type Place = (Vec<usize>, usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Witness {
    /// A name in the signature of the entry, which compares all its inputs.
    Named(String),
    Input(usize, Place),
    /// The value of a slot.
    Slot(usize, Place),
}

/// A length, as far as the plan says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Term {
    Fixed(usize),
    /// Unknown. It is equal only to a length that first appeared there too.
    Of(Witness),
}

impl Kind {
    /// The type at the end of these tuple and record fields.
    pub(super) fn at(&self, path: &[usize]) -> Option<&Self> {
        path.iter().try_fold(self, |kind, &at| match kind {
            Self::Tuple(items) => items.get(at),
            Self::Record(items) => items.get(at).map(|(_, kind)| kind),
            _ => None,
        })
    }
}

impl Witness {
    /// The type of the axis where the length first appeared: the length, or
    /// `None` if it is unknown there. There is no axis if it was a `Seq`.
    fn axis(&self, plan: &Plan) -> Option<Option<usize>> {
        let (kind, (path, axis)) = match self {
            // Only arrays have names for their lengths.
            Self::Named(_) => return Some(None),
            Self::Input(argument, place) => (&plan.inputs[*argument], place),
            Self::Slot(slot, place) => (&plan.slots[*slot], place),
        };
        let Kind::Dense(_, shape) = kind.at(path)? else {
            return None;
        };
        shape.get(*axis).copied()
    }
}

/// The places of a slot whose length first appeared elsewhere.
type Kept = BTreeMap<Place, Witness>;

pub(super) struct Lengths<'a> {
    plan: &'a Plan,
    slots: Vec<Kept>,
}

#[cfg(test)]
thread_local! {
    /// How many tables this thread made.
    pub(super) static TABLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Make a wrong table, in which `filter` keeps every item.
    pub(super) static WRONG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl<'a> Lengths<'a> {
    pub(super) fn of(plan: &'a Plan) -> Self {
        #[cfg(test)]
        TABLES.set(TABLES.get() + 1);
        let mut walk = Walk {
            plan,
            slots: Vec::with_capacity(plan.slots.len()),
            changed: BTreeMap::new(),
            // Enough for any real program. Past it, no state keeps a length.
            assumptions: 64 * plan.steps.len(),
        };
        walk.slots.push(walk.input(0));
        let mut index = 0;
        while let Some(step) = plan.steps.get(index) {
            index = match walk.step(index, step) {
                Ok(kept) => {
                    walk.slots.push(kept);
                    index + 1
                }
                Err(state) => {
                    // What the body derived from the assumption is void.
                    walk.slots.truncate(state);
                    walk.changed.retain(|&slot, _| slot <= state);
                    state - 1
                }
            };
        }
        let slots = walk.slots;
        Self { plan, slots }
    }

    /// The type of the slot can say the length, or the type of the place where it
    /// first appeared.
    pub(super) fn term(&self, slot: usize, place: &Place) -> Term {
        let (path, axis) = place;
        let own = match self.plan.slots[slot].at(path) {
            Some(Kind::Dense(_, shape)) => shape[*axis],
            _ => None,
        };
        let length = witness(&self.slots, slot, place);
        match own.or_else(|| length.axis(self.plan).flatten()) {
            Some(n) => Term::Fixed(n),
            None => Term::Of(length),
        }
    }

    /// Whether the length first appeared in an array, and not in a `Seq`.
    pub(super) fn from_array(&self, slot: usize, place: &Place) -> bool {
        witness(&self.slots, slot, place).axis(self.plan).is_some()
    }

    /// Name a length for a message. A step has a line of the linked text, for
    /// which `line` gives the line of the source.
    pub(super) fn describe(
        &self,
        length: &Term,
        line: impl Fn(&SourceSpan) -> Option<usize>,
    ) -> String {
        let length = match length {
            Term::Fixed(n) => return n.to_string(),
            Term::Of(length) => length,
        };
        match length {
            Witness::Named(name) => format!("'{name}'"),
            Witness::Input(argument, _) => format!("the length of argument {}", argument + 1),
            Witness::Slot(slot, _) => {
                let step = slot.checked_sub(1).map(|index| &self.plan.steps[index]);
                let Some(step) = step else {
                    return "the length of argument 1".into();
                };
                let what = match step.op {
                    ScalarOp::LoopInput { item: false } | ScalarOp::FoldState => {
                        "a loop state".into()
                    }
                    ScalarOp::LoopInput { item: true } | ScalarOp::MapItem | ScalarOp::FoldItem => {
                        "a loop item".into()
                    }
                    ref op => format!("the result of '{}'", op.name()),
                };
                let line = step.origin.as_ref().and_then(line);
                let line = line.map(|line| format!(" on line {line}"));
                format!("the length of {what}{}", line.unwrap_or_default())
            }
        }
    }
}

fn witness(slots: &[Kept], slot: usize, place: &Place) -> Witness {
    let kept = slots[slot].get(place).cloned();
    kept.unwrap_or_else(|| Witness::Slot(slot, place.clone()))
}

/// The axes of the arrays and sequences in a value, through its products.
fn places(kind: &Kind) -> Vec<Place> {
    fn collect(kind: &Kind, path: &mut Vec<usize>, found: &mut Vec<Place>) {
        let mut fields = |kinds: &mut dyn Iterator<Item = &Kind>| {
            for (at, kind) in kinds.enumerate() {
                path.push(at);
                collect(kind, path, found);
                path.pop();
            }
        };
        match kind {
            Kind::Tuple(items) => fields(&mut items.iter()),
            Kind::Record(items) => fields(&mut items.iter().map(|(_, kind)| kind)),
            Kind::Seq(_) => found.push((path.clone(), 0)),
            Kind::Dense(_, shape) => {
                found.extend((0..shape.len()).map(|axis| (path.clone(), axis)));
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    collect(kind, &mut Vec::new(), &mut found);
    found
}

struct Walk<'a> {
    plan: &'a Plan,
    slots: Vec<Kept>,
    /// The places of a loop state that some turn may change.
    changed: BTreeMap<usize, BTreeSet<Place>>,
    /// How many steps may still run under an assumption.
    assumptions: usize,
}

impl Walk<'_> {
    fn kind(&self, slot: usize) -> &Kind {
        &self.plan.slots[slot]
    }

    fn input(&self, argument: usize) -> Kept {
        let Some(kind) = self.plan.inputs.get(argument) else {
            return Kept::new();
        };
        let mut kept: Kept = places(kind)
            .into_iter()
            .map(|place| (place.clone(), Witness::Input(argument, place)))
            .collect();
        if let Some(signature) = &self.plan.extent_signature
            && let Some(names) = signature.input_names().into_iter().nth(argument)
        {
            for extent in names {
                let place = (extent.path, extent.axis);
                kept.insert(place, Witness::Named(extent.name));
            }
        }
        kept
    }

    /// Each place of a result that has the length of a place of `slot`.
    fn from(&self, slot: usize, of: impl Fn(&Place) -> Option<Place>, result: usize) -> Kept {
        let given = places(self.kind(slot));
        places(self.kind(result))
            .into_iter()
            .filter_map(|place| {
                let source = of(&place).filter(|source| given.contains(source))?;
                Some((place, witness(&self.slots, slot, &source)))
            })
            .collect()
    }

    fn field(&self, src: usize, key: &str, result: usize) -> Kept {
        let Some((at, _)) = self.kind(src).field(key) else {
            return Kept::new();
        };
        let inside = |(path, axis): &Place| {
            let path = std::iter::once(at).chain(path.iter().copied()).collect();
            Some((path, *axis))
        };
        self.from(src, inside, result)
    }

    /// The lengths of a new slot, or the loop state from which to walk again.
    fn step(&mut self, index: usize, step: &Step) -> Result<Kept, usize> {
        let result = index + 1;
        let same = |place: &Place| Some(place.clone());
        // The rows of an array all have its remaining axes.
        let row = |(path, axis): &Place| Some((path.clone(), axis + 1));
        let is_array = |slot: usize| matches!(self.kind(slot), Kind::Dense(..));
        let is_items = |slot: usize| matches!(self.kind(slot), Kind::Dense(..) | Kind::Seq(_));
        let first = |place: &Place| (*place == (vec![], 0)).then(|| place.clone());
        Ok(match &step.op {
            #[cfg(test)]
            ScalarOp::Text(TextOp::Filter, _) if WRONG.get() => self.from(step.src, first, result),
            ScalarOp::Argument(argument) => self.input(*argument),
            ScalarOp::Ascribe(..) | ScalarOp::ToSeq | ScalarOp::Text(TextOp::Reverse, _) => {
                self.from(step.src, same, result)
            }
            ScalarOp::Product(layout, _) => {
                let mut kept = Kept::new();
                self.product(layout, &mut Vec::new(), &mut kept);
                kept
            }
            ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => {
                self.field(step.src, key, result)
            }
            ScalarOp::Map { .. } | ScalarOp::Text(TextOp::Sort | TextOp::SortBy, _)
                if is_items(step.src) =>
            {
                self.from(step.src, first, result)
            }
            ScalarOp::Text(TextOp::Stack, _) if is_items(step.src) => {
                self.from(step.src, first, result)
            }
            ScalarOp::Text(TextOp::Index, [Some(at), None])
                if is_array(step.src) && self.kind(*at).whole() =>
            {
                self.from(step.src, row, result)
            }
            ScalarOp::MapItem | ScalarOp::LoopInput { item: true } if is_array(step.src) => {
                self.from(step.src, row, result)
            }
            // The names in the signature of the helper say which are equal.
            ScalarOp::ArrayCall(call, args) => places(self.kind(result))
                .into_iter()
                .filter_map(|(path, axis)| {
                    let (argument, from) = call.length_of(&path, axis)?;
                    let kept = witness(&self.slots, args[argument], &(vec![], from));
                    Some(((path, axis), kept))
                })
                .collect(),
            ScalarOp::Elementwise(_, rhs) => self.broadcast([step.src, *rhs], result),
            ScalarOp::Select { .. } | ScalarOp::Match(_) => {
                self.join(&context::branch_results(&step.op), result)
            }
            ScalarOp::LoopInput { item: false } => self.state(result, step.src),
            ScalarOp::Repeat(repeat) => {
                let (Some(state), Some(seed)) = (repeat.state, repeat.seed) else {
                    return Ok(Kept::new());
                };
                let next = repeat.body.result;
                let assumed = self.slots[state].clone();
                let broken: Vec<_> = assumed
                    .iter()
                    .filter(|(place, kept)| witness(&self.slots, next, place) != **kept)
                    .map(|(place, _)| place.clone())
                    .collect();
                if !broken.is_empty() {
                    self.changed.entry(state).or_default().extend(broken);
                    return Err(state);
                }
                // Every turn returns the lengths of the seed, and so does a
                // loop without any turn.
                debug_assert!(assumed.is_empty() || keeps_state(repeat.kind));
                if matches!(repeat.kind, Repetition::Fold | Repetition::Iterate) {
                    self.from(
                        seed,
                        |place| assumed.get(place).map(|_| place.clone()),
                        result,
                    )
                } else {
                    Kept::new()
                }
            }
            _ => Kept::new(),
        })
    }

    fn product(&self, layout: &Layout<usize>, path: &mut Vec<usize>, kept: &mut Kept) {
        let mut fields = |items: &mut dyn Iterator<Item = &Layout<usize>>| {
            for (at, item) in items.enumerate() {
                path.push(at);
                self.product(item, path, kept);
                path.pop();
            }
        };
        match layout {
            Layout::Tuple(items) => fields(&mut items.iter()),
            Layout::Record(items) => fields(&mut items.iter().map(|(_, item)| item)),
            Layout::Leaf(slot) => {
                for (inner, axis) in places(self.kind(*slot)) {
                    let outer = path.iter().chain(&inner).copied().collect();
                    let found = witness(&self.slots, *slot, &(inner, axis));
                    kept.insert((outer, axis), found);
                }
            }
        }
    }

    /// An axis of an array meets the same length, or a length of one.
    fn broadcast(&self, operands: [usize; 2], result: usize) -> Kept {
        let Kind::Dense(_, shape) = self.kind(result) else {
            return Kept::new();
        };
        // `None` stretches to any length. Axes align from the last one.
        let length = |slot: usize, from_last: usize| {
            let Kind::Dense(_, shape) = self.kind(slot) else {
                return None;
            };
            let axis = shape.len().checked_sub(from_last + 1)?;
            (shape[axis] != Some(1)).then(|| witness(&self.slots, slot, &(vec![], axis)))
        };
        (0..shape.len())
            .filter_map(|axis| {
                let kept = match operands.map(|slot| length(slot, shape.len() - 1 - axis)) {
                    [Some(a), Some(b)] => (a == b).then_some(a),
                    [a, b] => a.or(b),
                }?;
                Some(((vec![], axis), kept))
            })
            .collect()
    }

    /// A length that every arm returns.
    fn join(&self, arms: &[usize], result: usize) -> Kept {
        let Some((&first, others)) = arms.split_first() else {
            return Kept::new();
        };
        let mut kept = self.from(first, |place| Some(place.clone()), result);
        kept.retain(|place, length| {
            (others.iter()).all(|&arm| witness(&self.slots, arm, place) == *length)
        });
        kept
    }

    /// Assume that no turn changes the lengths of the seed. The loop checks it.
    fn state(&mut self, state: usize, seed: usize) -> Kept {
        let repeat = self.plan.steps[state..].iter().find_map(|step| {
            let ScalarOp::Repeat(repeat) = &step.op else {
                return None;
            };
            (repeat.state == Some(state)).then_some(repeat)
        });
        let Some(repeat) = repeat.filter(|repeat| keeps_state(repeat.kind)) else {
            return Kept::new();
        };
        let Some(left) = self.assumptions.checked_sub(repeat.body.steps.len()) else {
            return Kept::new();
        };
        self.assumptions = left;
        let changed = self.changed.get(&state);
        places(self.kind(seed))
            .into_iter()
            .filter(|place| changed.is_none_or(|changed| !changed.contains(place)))
            .map(|place| (place.clone(), witness(&self.slots, seed, &place)))
            .collect()
    }
}

/// Whether each turn returns the next state and nothing can stop the loop.
fn keeps_state(kind: Repetition) -> bool {
    matches!(
        kind,
        Repetition::Fold | Repetition::Scan | Repetition::Iterate
    )
}
