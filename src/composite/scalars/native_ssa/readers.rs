//! Which steps read each slot of a plan. Built once, because a search of the
//! whole plan for every question takes time that grows with its square.
use super::super::{Plan, flow};

pub(in super::super) struct Readers {
    /// Whether the slot is part of the program's result, and the steps that
    /// read it in order. The result of a region is read by the step that
    /// evaluates the region.
    slots: Vec<(bool, Vec<usize>)>,
}

impl Readers {
    pub(in super::super) fn new(plan: &Plan) -> Self {
        let mut slots = vec![(false, Vec::new()); plan.slots.len()];
        for (index, step) in plan.steps.iter().enumerate() {
            let results = step.op.nested().iter().map(|block| block.result);
            for slot in flow::operands(step).chain(results) {
                let readers: &mut Vec<usize> = &mut slots[slot].1;
                if readers.last() != Some(&index) {
                    readers.push(index);
                }
            }
        }
        for &(_, slot) in &plan.outputs {
            slots[slot].0 = true;
        }
        Self { slots }
    }

    /// Whether nothing but such steps reads a slot. The program's result is
    /// read by its caller.
    pub(in super::super) fn all(&self, slot: usize, reader: impl Fn(usize) -> bool) -> bool {
        let (published, readers) = &self.slots[slot];
        !published && readers.iter().all(|&index| reader(index))
    }

    /// The same, for a slot that has a reader.
    pub(in super::super) fn only(&self, slot: usize, reader: impl Fn(usize) -> bool) -> bool {
        !self.slots[slot].1.is_empty() && self.all(slot, reader)
    }
}
