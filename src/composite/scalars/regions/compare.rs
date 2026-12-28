//! Whether two expanded bodies are the same steps, apart from the slots they
//! read from outside and the place of their call.
use super::{
    super::{Kind, Plan, Scalar, parser::ScalarClosure},
    Region,
    facts::{Part, Space, step},
};
use crate::{SourceSpan, products::Layout};
use std::{collections::HashMap, ops::Range};

#[derive(Clone, Copy)]
pub(super) struct Body<'a> {
    pub plan: &'a Plan,
    pub region: &'a Region,
}

/// What the plan says about a body apart from its steps.
struct Tables<'a> {
    slots: &'a [Kind],
    /// Steps that read an array as a sequence.
    array_reads: Vec<usize>,
    durable_names: Vec<(usize, &'a String)>,
    closures: Vec<(usize, &'a ScalarClosure)>,
}

impl<'a> Body<'a> {
    pub fn steps(self) -> Range<usize> {
        self.region.body..self.region.end
    }

    /// Whether a step of the body makes this slot.
    fn makes(self, slot: usize) -> bool {
        slot > self.region.body && slot <= self.region.end
    }

    fn relative(self, step: usize) -> i64 {
        step as i64 - self.region.body as i64
    }

    fn tables(self) -> Tables<'a> {
        let Plan {
            slots,
            array_reads,
            durable_names,
            closures,
            steps: _, // compared one by one
            // About the whole plan.
            inputs: _,
            extent_signature: _,
            outputs: _,
            output_kinds: _,
            result_layout: _,
            structured: _,
            has_secret_data: _,
            signature: _,
            durable_output: _,
            strict_optimization: _,
            lints: _,
            measured: _,
            recursive: _,
            regions: _,
            names: _,
            // Follow from the steps, and only the interpreter reads them.
            ordering: _,
            data: _,
            growing: _,
            ranges: _,
            // Follow from the steps. Native builds read these for tasks, which
            // are effects, so such a body is not shared.
            continuations: _,
            folds: _,
            #[cfg(debug_assertions)]
                equal_lengths: _, // `run` compares them, not native code
        } = self.plan;
        let steps = self.steps();
        Tables {
            slots,
            array_reads: array_reads
                .range(steps.clone())
                .map(|i| i - steps.start)
                .collect(),
            durable_names: durable_names
                .iter()
                .filter(|(slot, _)| self.makes(**slot))
                .map(|(slot, name)| (slot - steps.start, name))
                .collect(),
            closures: closures
                .iter()
                // A lambda around the body can end with it.
                .filter(|(slot, closure)| {
                    self.makes(**slot) && closure.body.steps.start >= steps.start
                })
                .map(|(slot, closure)| (slot - steps.start, closure))
                .collect(),
        }
    }
}

/// If the bodies differ, returns the first field that does.
pub(super) fn compare(a: Body<'_>, b: Body<'_>) -> Result<(), &'static str> {
    let mut pairs = Pairs {
        bodies: [a, b],
        tables: [a.tables(), b.tables()],
        numbers: [HashMap::new(), HashMap::new()],
    };
    for (i, j) in a.steps().zip(b.steps()) {
        let [left, right] =
            [(a, i), (b, j)].map(|(body, i)| step(&body.plan.steps[i], &body.plan.slots[i + 1]));
        // The parts of an operation follow its name, so a difference in the
        // number of parts comes after a difference in one of them.
        for ((field, left), (_, right)) in left.iter().zip(&right) {
            if !pairs.same(left, right) {
                return Err(*field);
            }
        }
        if left.len() != right.len() {
            return Err("number of fields");
        }
    }
    if a.steps().len() != b.steps().len() {
        return Err("number of steps");
    }
    let [left, right] = &pairs.tables;
    if left.array_reads != right.array_reads {
        return Err("array read as a sequence");
    }
    if left.durable_names != right.durable_names {
        return Err("durable names");
    }
    if !pairs.same_closures() {
        return Err("closures");
    }
    Ok(())
}

struct Pairs<'a> {
    bodies: [Body<'a>; 2],
    tables: [Tables<'a>; 2],
    /// What each number from outside a body is in the other one.
    numbers: [HashMap<(Space, usize), usize>; 2],
}

impl Pairs<'_> {
    fn same(&mut self, left: &Part<'_>, right: &Part<'_>) -> bool {
        match (left, right) {
            (Part::Name(a), Part::Name(b)) => a == b,
            (Part::Fact(a), Part::Fact(b)) => a.same(*b),
            (Part::Bits(a), Part::Bits(b)) => a == b,
            (Part::Literal(a), Part::Literal(b)) => same_literal(a, b),
            (Part::Pointer(a), Part::Pointer(b)) => a == b,
            (Part::Number(space, a), Part::Number(other, b)) => {
                space == other && self.same_number(*space, *a, *b)
            }
            (Part::Steps(a), Part::Steps(b)) => self.same_steps(a, b),
            (Part::Place(a), Part::Place(b)) => self.same_place(a, b),
            (Part::Shape(a), Part::Shape(b)) => same_shape(a, b),
            (Part::Calls(a), Part::Calls(b)) => self.same_calls(a, b),
            _ => false,
        }
    }

    /// A slot that a step makes has the same position in both bodies. Any other
    /// number stands for one number of the other body.
    fn same_number(&mut self, space: Space, a: usize, b: usize) -> bool {
        let [left, right] = self.bodies;
        if space == Space::Slot {
            match (left.makes(a), right.makes(b)) {
                (true, true) => return left.relative(a) == right.relative(b),
                (false, false) => {}
                _ => return false,
            }
            if self.tables[0].slots[a] != self.tables[1].slots[b] {
                return false;
            }
        }
        let [forward, back] = &mut self.numbers;
        *forward.entry((space, a)).or_insert(b) == b && *back.entry((space, b)).or_insert(a) == a
    }

    fn same_steps(&self, a: &Range<usize>, b: &Range<usize>) -> bool {
        let [left, right] = self.bodies;
        left.relative(a.start) == right.relative(b.start) && a.len() == b.len()
    }

    /// The same place in the source, or the place of the call in each.
    fn same_place(&self, a: &SourceSpan, b: &SourceSpan) -> bool {
        let [left, right] = self.bodies;
        match (*a == left.region.site, *b == right.region.site) {
            (true, true) => true,
            (false, false) => a == b,
            _ => false,
        }
    }

    /// The calls inside the body. The ones around it differ.
    fn same_calls(&self, a: &[usize], b: &[usize]) -> bool {
        let [left, right] = self.bodies;
        let inside = |lines: &[usize], region: &Region| {
            let count = lines.len().checked_sub(region.depth);
            lines[..count.expect("a step of the body is in its call")].to_vec()
        };
        inside(a, left.region) == inside(b, right.region)
    }

    fn same_closures(&mut self) -> bool {
        let [left, right] = [0, 1].map(|i| std::mem::take(&mut self.tables[i].closures));
        left.len() == right.len()
            && left.iter().zip(&right).all(|((i, a), (j, b))| {
                let ScalarClosure { body, environment } = a;
                i == j
                    && self.same_steps(&body.steps, &b.body.steps)
                    && self.same_number(Space::Slot, body.result, b.body.result)
                    && environment.len() == b.environment.len()
                    && environment
                        .iter()
                        .zip(&b.environment)
                        .all(|(&a, &b)| self.same_number(Space::Slot, a, b))
            })
    }
}

/// Equal down to the bits of a float. Other values are not literals, and count
/// as different.
fn same_literal(a: &Scalar, b: &Scalar) -> bool {
    match (a, b) {
        (Scalar::Int(a), Scalar::Int(b)) => a == b,
        (Scalar::Real(a), Scalar::Real(b)) => a.to_bits() == b.to_bits(),
        (Scalar::F32(a), Scalar::F32(b)) => a.to_bits() == b.to_bits(),
        (Scalar::Bool(a), Scalar::Bool(b)) => a == b,
        (Scalar::Unit, Scalar::Unit) => true,
        (Scalar::Rune(a), Scalar::Rune(b)) => a == b,
        (Scalar::String(a), Scalar::String(b)) => a == b,
        _ => false,
    }
}

fn same_shape(a: &Layout<usize>, b: &Layout<usize>) -> bool {
    match (a, b) {
        (Layout::Leaf(_), Layout::Leaf(_)) => true,
        (Layout::Tuple(a), Layout::Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_shape(a, b))
        }
        (Layout::Record(a), Layout::Record(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((name, a), (other, b))| name == other && same_shape(a, b))
        }
        _ => false,
    }
}
