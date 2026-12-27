use super::{Interval, Proof, prefix};
use crate::native_ssa::*;
use std::collections::VecDeque;

type State = Vec<Interval>;

/// No proofs are read from a partial fixed point. Widen after a few merges
/// to keep induction and cyclic CFGs bounded; budget exhaustion discards
/// the whole function's candidate.
pub(super) fn prove(
    body: &Body,
    function: FunctionId,
    state_cells: usize,
    work: &mut usize,
) -> Option<Vec<(Location, Proof)>> {
    let values = body.value_types.len();
    let cells = values.checked_mul(body.blocks.len())?;
    if cells > state_cells {
        return None;
    }
    spend(work, cells)?;
    // Charge graph/definition discovery separately, including functions with
    // very few SSA values but large effect-only CFGs.
    for block in &body.blocks {
        spend(work, 1 + block.instructions.len())?;
    }
    let definitions = definitions(body);
    let model = Model { body, definitions };
    let mut entries: Vec<Option<State>> = vec![None; body.blocks.len()];
    entries[0] = Some(body.value_types.iter().copied().map(unknown).collect());
    let mut merges = vec![0u8; body.blocks.len()];
    let mut queued = vec![false; body.blocks.len()];
    let mut pending = VecDeque::from([0]);
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let block = &body.blocks[index];
        spend(work, values + 1 + block.instructions.len())?;
        let mut state = entries[index]
            .as_ref()
            .expect("queued reached block")
            .clone();
        for instruction in &block.instructions {
            model.transfer(instruction, &mut state);
        }
        let term = &block.exit.as_ref().expect("verified block").term;
        for successor in term.successors() {
            spend(work, values + body.blocks[successor.1].params.len() + 1)?;
        }
        model.outgoing(term, state, |target, incoming| {
            let entry = &mut entries[target];
            let changed = match entry {
                None => {
                    *entry = Some(incoming);
                    true
                }
                Some(prior) => {
                    let mut changed = false;
                    for (old, new) in prior.iter_mut().zip(incoming) {
                        let enlarged = if merges[target] < 4 {
                            old.join(new)
                        } else {
                            old.widen(new)
                        };
                        changed |= *old != enlarged;
                        *old = enlarged;
                    }
                    changed
                }
            };
            if changed {
                merges[target] = merges[target].saturating_add(1);
                if !queued[target] {
                    queued[target] = true;
                    pending.push_back(target);
                }
            }
        });
    }

    let loops = prefix::discover(body, &model.definitions, work)?;
    let mut exits = entries.clone();
    for (block, exit) in body.blocks.iter().zip(&mut exits) {
        spend(work, 1 + block.instructions.len())?;
        if let Some(exit) = exit {
            for instruction in &block.instructions {
                model.transfer(instruction, exit);
            }
        }
    }
    let mut proven = Vec::new();
    for (block, entry) in entries.into_iter().enumerate() {
        let Some(mut state) = entry else { continue };
        for (index, instruction) in body.blocks[block].instructions.iter().enumerate() {
            spend(work, 1)?;
            if let Op::Checked(math, lhs, rhs) = instruction.op
                && model.ty(lhs) == Type::I64
            {
                let (left, right) = (state[lhs.1], state[rhs.1]);
                let proof = left
                    .arithmetic(math, right)
                    .map(|result| Proof::Operands {
                        lhs: left,
                        rhs: right,
                        result,
                    })
                    .or_else(|| {
                        loops
                            .get(&instruction.results[0])
                            .and_then(|prefix| prefix.prove(&exits, &state))
                    });
                if let Some(proof) = proof {
                    proven.push((
                        Location::instruction(BlockId(function, block), index),
                        proof,
                    ));
                }
            }
            model.transfer(instruction, &mut state);
        }
    }
    Some(proven)
}

pub(super) fn spend(work: &mut usize, cost: usize) -> Option<()> {
    if cost <= *work {
        *work -= cost;
        Some(())
    } else {
        *work = 0;
        None
    }
}

pub(super) type Definitions<'a> = Vec<Option<(usize, &'a Op)>>;

fn definitions(body: &Body) -> Definitions<'_> {
    let mut definitions = vec![None; body.value_types.len()];
    for (block, instructions) in body.blocks.iter().enumerate() {
        for instruction in &instructions.instructions {
            for &result in &instruction.results {
                definitions[result.1] = Some((block, &instruction.op));
            }
        }
    }
    definitions
}

struct Model<'a> {
    body: &'a Body,
    definitions: Definitions<'a>,
}

fn unknown(ty: Type) -> Interval {
    if matches!(ty, Type::Buffer(_)) {
        Interval::LENGTH
    } else {
        Interval::FULL
    }
}

impl Model<'_> {
    fn ty(&self, id: ValueId) -> Type {
        self.body.value_types[id.1]
    }

    fn transfer(&self, instruction: &Instruction, state: &mut [Interval]) {
        let range = |id: ValueId| state[id.1];
        let math = |op, a, b| range(a).arithmetic(op, range(b)).unwrap_or(Interval::FULL);
        let output = match instruction.op {
            Op::Const(Constant::I64(value)) => Interval::point(value),
            // Buffers carry only an interval for immutable logical length.
            Op::Len(buffer) => range(buffer),
            Op::Checked(op, a, b) if self.ty(a) == Type::I64 => math(op, a, b),
            Op::WrapAdd(a, b) => math(Math::Add, a, b),
            Op::WrapSub(a, b) => math(Math::Sub, a, b),
            Op::WrapMul(a, b) => math(Math::Mul, a, b),
            Op::BitAnd(a, b) => range(a).bit_and(range(b)),
            Op::Select(_, a, b) => range(a).join(range(b)),
            _ => instruction
                .results
                .first()
                .map_or(Interval::FULL, |&id| unknown(self.ty(id))),
        };
        if let Some((first, rest)) = instruction.results.split_first() {
            state[first.1] = output;
            for result in rest {
                state[result.1] = unknown(self.ty(*result));
            }
        }
    }

    fn outgoing(&self, term: &Terminator, state: State, mut send: impl FnMut(usize, State)) {
        let mut edge = |edge: &Edge, mut incoming: State| {
            // Snapshot every edge argument before assigning parallel phis.
            let values: Vec<_> = edge.args.iter().map(|id| incoming[id.1]).collect();
            for (param, value) in self.body.blocks[edge.target.1].params.iter().zip(values) {
                incoming[param.1] = value;
            }
            send(edge.target.1, incoming);
        };
        match term {
            Terminator::Jump(target) => edge(target, state),
            Terminator::Branch(cond, yes, no) => {
                if let Some((_, Op::Compare(cmp, lhs, rhs))) = self.definitions[cond.1]
                    && self.ty(*lhs) == Type::I64
                {
                    for (taken, target) in [(true, yes), (false, no)] {
                        if let Some((left, right)) =
                            state[lhs.1].constrain(*cmp, state[rhs.1], taken)
                        {
                            let mut narrowed = state.clone();
                            if self.record(*lhs, left, &mut narrowed)
                                && self.record(*rhs, right, &mut narrowed)
                            {
                                edge(target, narrowed);
                            }
                        }
                    }
                } else {
                    edge(yes, state.clone());
                    edge(no, state);
                }
            }
            Terminator::TryCall {
                success, cleanup, ..
            } => {
                if let Some(cleanup) = cleanup {
                    edge(cleanup, state.clone());
                }
                let mut state = state;
                for param in &self.body.blocks[success.1].params {
                    state[param.1] = unknown(self.ty(*param));
                }
                send(success.1, state);
            }
            Terminator::Unwind { cleanup, .. } => edge(cleanup, state),
            Terminator::Return(_)
            | Terminator::Fail { .. }
            | Terminator::FailLanes { .. }
            | Terminator::Resume => {}
        }
    }

    fn record(&self, id: ValueId, range: Interval, state: &mut [Interval]) -> bool {
        let Some(narrowed) = state[id.1].intersect(range) else {
            return false;
        };
        state[id.1] = narrowed;
        if let Some((_, Op::Len(buffer))) = self.definitions[id.1]
            && self.body.blocks[0].params.contains(buffer)
        {
            let Some(length) = state[buffer.1].intersect(narrowed) else {
                return false;
            };
            state[buffer.1] = length;
        }
        true
    }
}
