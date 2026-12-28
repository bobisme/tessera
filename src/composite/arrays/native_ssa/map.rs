//! Lift the body of a map over a leading axis of items.
//!
//! A map runs its body's ordinary stages once per item, in item order. That
//! ordered form defines the first failure and works for every body. When all
//! operations of a body also apply to a block of items at once, the launcher
//! runs whole blocks instead, and reruns a block that fails item by item. A
//! lifted value holds the same cells as the ordered values it replaces, so
//! this changes speed only.
use super::*;

/// The values of a zero-item map's cell axes.
#[derive(Clone)]
pub(super) enum EmptyAxis {
    Extent(calls::Extent),
    /// A dimension of the entry signature.
    Entry(String),
}

pub(super) struct Each {
    pub(super) source: usize,
    /// The `Stack` step that closes this map.
    pub(super) end: usize,
    pub(super) empty: Option<Vec<EmptyAxis>>,
    pub(super) lifted: Option<Lifted>,
}

pub(super) struct Lifted {
    /// Mapped slots of nested maps. A lifted body assumes they have items.
    pub(super) nested: Vec<usize>,
    /// Stages after the block of items, which is slot `end + 1`.
    pub(super) stages: Vec<StepAction>,
    pub(super) result: usize,
    /// Slots of the ordered form that these stages read.
    pub(super) uses: Vec<usize>,
}

/// How a value of the body depends on the items.
#[derive(Clone)]
enum Value {
    /// It does not: the first item's value serves every item.
    Fixed(usize),
    /// Its shape is the extents of `levels`, outermost map first, followed by
    /// the cell axes that the ordered slot `cell` has.
    Block {
        slot: usize,
        levels: Vec<usize>,
        cell: usize,
    },
}

enum Pending {
    Run(usize, Kernel, Vec<usize>),
    View(StepAction),
}

struct Lift<'a> {
    plan: &'a Plan,
    start: usize,
    /// Slot of the block of items.
    base: usize,
    /// One value per body slot after `start`.
    values: Vec<Value>,
    /// The number of items at each level.
    extents: Vec<ViewAxis>,
    stages: Vec<Pending>,
}

impl Lift<'_> {
    fn rank(&self, slot: usize) -> usize {
        self.plan.slots[slot].len()
    }

    fn value(&self, slot: usize) -> Value {
        match slot.checked_sub(self.start + 1) {
            Some(index) => self.values[index].clone(),
            None => Value::Fixed(slot),
        }
    }

    fn push(&mut self, stage: Pending) -> usize {
        self.stages.push(stage);
        self.base + self.stages.len()
    }

    fn view(&mut self, source: usize, axes: Vec<ViewAxis>) -> usize {
        self.push(Pending::View(StepAction::Reshape { source, axes }))
    }

    fn cells(&self, slot: usize) -> Vec<ViewAxis> {
        (0..self.rank(slot))
            .map(|axis| ViewAxis::Slot(slot, axis))
            .collect()
    }

    fn prefix(&self, levels: &[usize]) -> Vec<ViewAxis> {
        levels.iter().map(|&at| self.extents[at].clone()).collect()
    }

    /// The operand slot whose axes line up from the right with a result over
    /// `levels` and `rank` cell axes. An absent axis gets extent one, unless
    /// only leading ones are absent.
    fn align(&mut self, value: &Value, levels: &[usize], rank: usize) -> usize {
        let (slot, own, cell) = match value {
            Value::Fixed(slot) => return *slot,
            Value::Block { slot, levels, cell } => (*slot, levels, *cell),
        };
        let padding = rank - self.rank(cell);
        if padding == 0 && levels.ends_with(own) {
            return slot;
        }
        let mut axes: Vec<_> = levels
            .iter()
            .map(|level| match own.contains(level) {
                true => self.extents[*level].clone(),
                false => ViewAxis::Fixed(1),
            })
            .collect();
        axes.extend(std::iter::repeat_n(ViewAxis::Fixed(1), padding));
        axes.extend(self.cells(cell));
        self.view(slot, axes)
    }

    /// Lift one operation, or return `None` if only the ordered form has it.
    fn step(&mut self, index: usize, kernel: Option<Kernel>) -> Option<Value> {
        let step = &self.plan.steps[index];
        let out = index + 1;
        if let Some(slot) = step.shared_forward {
            return Some(self.value(slot));
        }
        let operands = match step.op {
            // A length depends on the shape, which every item shares.
            Literal(_) | IntLiteral(_) | Length => vec![],
            Binary(_, rhs) | Matmul(rhs) => {
                vec![step.src, rhs]
            }
            Contract(_, _, rhs) => [step.src].into_iter().chain(rhs).collect(),
            Attention(key, value) => vec![step.src, key, value],
            Unary(_) | Sum | Reduce(_) | Swap(..) | Compact | Slice(..) | Flatten | Reshape(_)
            | Normalize(..) | Causal => vec![step.src],
            Argument(_) | MapInput { .. } | Map { .. } | Transpose => return None,
        };
        let operands: Vec<_> = operands.iter().map(|&slot| self.value(slot)).collect();
        let mut levels: Vec<_> = operands
            .iter()
            .flat_map(|value| match value {
                Value::Fixed(_) => [].as_slice(),
                Value::Block { levels, .. } => levels,
            })
            .copied()
            .collect();
        levels.sort_unstable();
        levels.dedup();
        if levels.is_empty() {
            return Some(Value::Fixed(out));
        }
        let depth = levels.len();
        if depth + self.rank(out).max(self.rank(step.src)) > 8 {
            return None;
        }
        let slot = match (&step.op, operands.as_slice()) {
            (Binary(..), [left, right]) => {
                let rank = self.rank(out);
                let Some(Kernel::Binary { math, .. }) = kernel else {
                    return None;
                };
                let slots = [left, right].map(|value| self.align(value, &levels, rank));
                let dense = [left, right].map(|value| match value {
                    Value::Fixed(slot) => self.rank(*slot) != 0,
                    Value::Block { .. } => true,
                });
                let rank = depth + rank;
                let kernel = Kernel::Binary { math, dense, rank };
                self.push(Pending::Run(index, kernel, slots.into()))
            }
            (Matmul(_), [left, right]) => {
                // Batches never broadcast, so both sides need every level.
                let mut slots = vec![];
                for value in [left, right] {
                    match value {
                        Value::Block {
                            slot, levels: own, ..
                        } if *own == levels => slots.push(*slot),
                        _ => return None,
                    }
                }
                self.push(Pending::Run(index, Kernel::Matmul, slots))
            }
            (op, [Value::Block { slot, cell, .. }]) => {
                let (slot, cell) = (*slot, *cell);
                let rank = self.rank(cell);
                let kernel = match *op {
                    Unary(_) => match kernel? {
                        Kernel::Exp { .. } => Kernel::Exp { rank: depth + rank },
                        Kernel::Abs { .. } => Kernel::Abs { rank: depth + rank },
                        Kernel::Sign => Kernel::Sign,
                        Kernel::Sqrt { .. } => Kernel::Sqrt { rank: depth + rank },
                        _ => return None,
                    },
                    // The sum of a scalar turns -0 into +0.
                    Sum if rank == 0 => return None,
                    Sum | Reduce(_) => {
                        let axis = match *op {
                            Reduce(axis) => axis,
                            _ => 0,
                        };
                        let kernel = Kernel::SumAxis {
                            axis: depth + axis,
                            places: 0,
                        };
                        if matches!(op, Sum) && rank > 1 {
                            let mut axes = self.prefix(&levels);
                            let factors = (0..rank).map(|axis| ViewFactor::Slot(cell, axis));
                            axes.push(ViewAxis::Product(factors.collect()));
                            let flat = self.view(slot, axes);
                            let slot = self.push(Pending::Run(index, kernel, vec![flat]));
                            return Some(Value::Block {
                                slot,
                                levels,
                                cell: out,
                            });
                        }
                        kernel
                    }
                    Swap(a, b) => Kernel::SwapAxes {
                        axes: [depth + a, depth + b],
                        rank: depth + rank,
                    },
                    // Lifted values are dense already.
                    Compact => return Some(operands[0].clone()),
                    Slice(axis, start, end) => {
                        let slot = self.push(Pending::View(StepAction::Slice {
                            source: slot,
                            axis: depth + axis,
                            start,
                            end,
                        }));
                        return Some(Value::Block {
                            slot,
                            levels,
                            cell: out,
                        });
                    }
                    Flatten | Reshape(_) => {
                        let mut axes = self.prefix(&levels);
                        axes.extend(self.cells(out));
                        let slot = self.view(slot, axes);
                        return Some(Value::Block {
                            slot,
                            levels,
                            cell: out,
                        });
                    }
                    _ => return None,
                };
                self.push(Pending::Run(index, kernel, vec![slot]))
            }
            _ => return None,
        };
        Some(Value::Block {
            slot,
            levels,
            cell: out,
        })
    }

    /// Lift the whole body and return its result with the nested sources.
    fn body(&mut self, end: usize, element: ssa::Scalar) -> Option<(usize, Vec<usize>)> {
        let mut open = vec![0];
        let mut nested = vec![];
        for index in self.start + 1..end {
            let step = &self.plan.steps[index];
            let value = match step.op {
                MapInput { .. } => {
                    // The items of a nested map are the first cell axis of
                    // its source, which already follows the outer levels.
                    let level = self.extents.len();
                    open.push(level);
                    nested.push(step.src);
                    self.extents.push(ViewAxis::Slot(step.src, 0));
                    let (slot, mut levels) = match self.value(step.src) {
                        Value::Fixed(slot) => (slot, vec![]),
                        Value::Block { slot, levels, .. } => (slot, levels),
                    };
                    levels.push(level);
                    Value::Block {
                        slot,
                        levels,
                        cell: index + 1,
                    }
                }
                Map { result, .. } => {
                    let level = open.pop();
                    match self.value(result) {
                        Value::Fixed(_) => Value::Fixed(index + 1),
                        Value::Block {
                            slot, mut levels, ..
                        } => {
                            if levels.pop() != level {
                                // The same cells for every nested item.
                                return None;
                            }
                            if levels.is_empty() {
                                Value::Fixed(index + 1)
                            } else {
                                Value::Block {
                                    slot,
                                    levels,
                                    cell: index + 1,
                                }
                            }
                        }
                    }
                }
                _ => {
                    let kernel = ranked_kernel(self.plan, index, element).ok();
                    self.step(index, kernel.map(|(kernel, _)| kernel))?
                }
            };
            self.values.push(value);
        }
        let Map { result, .. } = self.plan.steps[end].op else {
            unreachable!("a map interval ends at its result")
        };
        let result = match self.value(result) {
            Value::Fixed(slot) | Value::Block { slot, .. } => slot,
        };
        Some((result, nested))
    }
}

impl NativeArray<'_> {
    pub(super) fn each(
        &mut self,
        plan: &Plan,
        index: usize,
        end: usize,
    ) -> Result<Each, ExecutionFailure> {
        let empty = plan.steps[end].map_axes.as_ref().map(|axes| {
            axes.iter()
                .map(|axis| match axis {
                    MapExtent::Witness(extent) => EmptyAxis::Extent(*extent),
                    MapExtent::Entry(axis) => EmptyAxis::Entry(axis.clone()),
                })
                .collect()
        });
        Ok(Each {
            source: plan.steps[index].src,
            end,
            empty,
            lifted: self.lift(plan, index, end)?,
        })
    }

    fn lift(
        &mut self,
        plan: &Plan,
        start: usize,
        end: usize,
    ) -> Result<Option<Lifted>, ExecutionFailure> {
        let base = end + 1;
        let mut lift = Lift {
            plan,
            start,
            base,
            values: vec![Value::Block {
                slot: base,
                levels: vec![0],
                cell: start + 1,
            }],
            extents: vec![ViewAxis::Slot(base, 0)],
            stages: vec![],
        };
        let Some((result, nested)) = lift.body(end, self.element) else {
            return Ok(None);
        };
        let mut uses = nested.clone();
        uses.push(result);
        // Nested maps lift some steps once per enclosing map.
        let suffix = format!("_items{}", start + 1);
        let mut stages = Vec::with_capacity(lift.stages.len());
        for stage in lift.stages {
            stages.push(match stage {
                Pending::Run(index, kernel, operands) => {
                    uses.extend(&operands);
                    StepAction::Run(self.stage(index, kernel, operands, false, &suffix)?)
                }
                Pending::View(action) => {
                    match &action {
                        StepAction::Reshape { source, axes } => {
                            uses.push(*source);
                            uses.extend(axes.iter().flat_map(axis_slots));
                        }
                        StepAction::Slice { source, .. } => uses.push(*source),
                        _ => unreachable!("lifted views reshape or slice"),
                    }
                    action
                }
            });
        }
        uses.retain(|&slot| slot < base);
        Ok(Some(Lifted {
            nested,
            stages,
            result,
            uses,
        }))
    }
}

/// The slots whose extents a view axis reads.
pub(super) fn axis_slots(axis: &ViewAxis) -> Vec<usize> {
    match axis {
        ViewAxis::Infer | ViewAxis::Fixed(_) | ViewAxis::Entry(_) => vec![],
        ViewAxis::Slot(slot, _) => vec![*slot],
        ViewAxis::Product(factors) => factors
            .iter()
            .filter_map(|factor| match factor {
                ViewFactor::Slot(slot, _) => Some(*slot),
                ViewFactor::Fixed(_) | ViewFactor::Entry(_) => None,
            })
            .collect(),
    }
}
