//! Checks that need one test instead of two.
//!
//! An operation that can fail gives a flag, and zero for the values that it
//! could not compute. Nearly always, the flag only decides the branch that ends
//! the block, and nothing reads the values once it has failed. Then the
//! operation can take that branch itself and leave the values undefined.
use super::{
    super::{
        Instruction,
        copy::{operands, reads},
        verify::{Dominance, reverse_postorder},
    },
    *,
};

/// The edges of a check, in place of the branch that would test its flag.
#[derive(Clone, Copy)]
pub(super) struct Check<'a> {
    pub(super) failed: &'a Edge,
    pub(super) passed: &'a Edge,
}

/// For each block, the check that its last instruction can take itself.
pub(super) fn find<'a>(
    body: &'a Body,
    function: FunctionId,
    names: &[&str],
) -> Vec<Option<Check<'a>>> {
    let mut found: Vec<_> = body
        .blocks
        .iter()
        .map(|block| {
            let instruction = block.instructions.last()?;
            let flag = instruction.results.last()?;
            let polarity = polarity(instruction, names)?;
            match &block.exit.as_ref()?.term {
                Terminator::Branch(cond, yes, no) if cond == flag && yes.target != no.target => {
                    let (failed, passed) = if polarity { (yes, no) } else { (no, yes) };
                    Some(Check { failed, passed })
                }
                _ => None,
            }
        })
        .collect();
    if found.iter().all(Option::is_none) {
        return found;
    }

    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    // The block whose check gives each value.
    let mut checked = vec![None; body.value_types.len()];
    for (at, block) in body.blocks.iter().enumerate() {
        for target in block.exit.as_ref().expect("an exit").term.successors() {
            predecessors[target.1].push(at);
        }
        if found[at].is_some() {
            for result in &block.instructions.last().expect("a check").results {
                checked[result.1] = Some(at);
            }
        }
    }
    let order = reverse_postorder(body, function).expect("verified blocks");
    let dominance = Dominance::compute(&order, &predecessors);

    for (at, block) in body.blocks.iter().enumerate() {
        let mut values = Vec::new();
        for instruction in &block.instructions {
            operands(&mut instruction.op.clone(), |value| values.push(*value));
        }
        let mut term = block.exit.as_ref().expect("an exit").term.clone();
        reads(&mut term, |value| values.push(*value));
        for edge in term.edges() {
            values.extend(&edge.args);
        }
        for value in values {
            let Some(from) = checked[value.1].filter(|&from| from != at) else {
                continue;
            };
            let after = found[from].is_some_and(|check| {
                let passed = check.passed.target.1;
                predecessors[passed] == [from] && dominance.contains(passed, at)
            });
            if !after {
                found[from] = None;
            }
        }
        // The flag is known on each edge, but a failed check has no values.
        if let Some(check) = found[at] {
            let results = &block.instructions.last().expect("a check").results;
            let values = &results[..results.len() - 1];
            if check.failed.args.iter().any(|arg| values.contains(arg)) {
                found[at] = None;
            }
        }
    }
    found
}

/// How many branches before a block may show that an index is inside a buffer.
const BRANCHES: usize = 8;

/// The branches that lead to each block, to find what they have checked.
pub(super) struct Before<'a> {
    body: &'a Body,
    definitions: Vec<Option<&'a Op>>,
    /// The only block that leads to each block.
    only: Vec<Option<usize>>,
}

impl<'a> Before<'a> {
    pub(super) fn new(body: &'a Body) -> Self {
        let mut definitions = vec![None; body.value_types.len()];
        let mut predecessors = vec![Vec::new(); body.blocks.len()];
        for (at, block) in body.blocks.iter().enumerate() {
            for instruction in &block.instructions {
                for result in &instruction.results {
                    definitions[result.1] = Some(&instruction.op);
                }
            }
            for target in block.exit.as_ref().expect("an exit").term.successors() {
                predecessors[target.1].push(at);
            }
        }
        let only = predecessors
            .iter()
            .map(|from| {
                if let [from] = from[..] {
                    Some(from)
                } else {
                    None
                }
            })
            .collect();
        Self {
            body,
            definitions,
            only,
        }
    }

    fn natural(&self, value: ValueId) -> bool {
        matches!(self.definitions[value.1], Some(&Op::Const(Constant::I64(n))) if n >= 0)
    }

    fn length(&self, value: ValueId, buffer: ValueId) -> bool {
        matches!(self.definitions[value.1], Some(&Op::Len(of)) if of == buffer)
    }

    /// Whether an index that `block` reads was found to be neither negative
    /// nor past the end. A length is never negative.
    pub(super) fn inside(&self, mut block: usize, buffer: ValueId, index: ValueId) -> bool {
        let (mut low, mut high) = (self.natural(index), false);
        for _ in 0..BRANCHES {
            let Some(from) = self.only[block] else {
                break;
            };
            let term = &self.body.blocks[from].exit.as_ref().expect("an exit").term;
            if let Terminator::Branch(cond, yes, _) = term
                && let Some(&Op::Compare(compare, a, b)) = self.definitions[cond.1]
                && a == index
            {
                match (compare, yes.target.1 == block) {
                    (Compare::Lt, false) | (Compare::Ge, true) => low |= self.natural(b),
                    (Compare::Lt, true) | (Compare::Ge, false) => high |= self.length(b, buffer),
                    _ => {}
                }
            }
            if low && high {
                return true;
            }
            block = from;
        }
        false
    }
}

/// What the flag of a check is if it fails. None if this is not a check that
/// can take its own branch.
fn polarity(instruction: &Instruction, names: &[&str]) -> Option<bool> {
    match &instruction.op {
        Op::Checked(..) | Op::Load(..) | Op::Store(..) => Some(true),
        Op::Call(callee, _) => {
            let name = names[callee.0];
            (name == super::super::bytes::GET || LaneAccess::of(name).is_some()).then_some(false)
        }
        _ => None,
    }
}

impl<'a> Lowering<'a, '_> {
    /// Go on in a new block unless `failed`, or with `polarity` false, unless
    /// not `flag`. Return the block where both paths meet, with `types` as its
    /// parameters. There is none if the check takes its own branch, or if the
    /// branches before it leave nothing to check.
    pub(super) fn check(
        &mut self,
        flag: Value,
        polarity: bool,
        id: ValueId,
        types: &[cranelift_codegen::ir::Type],
    ) -> Option<Block> {
        if self.inside {
            self.values[id.1] = Some(self.known(!polarity));
            self.passed = self.own.take().map(|check| check.passed);
            return None;
        }
        let access = self.builder.create_block();
        let (outside, outside_args, done) = if let Some(check) = self.own.take() {
            self.values[id.1] = Some(self.known(polarity));
            if self.trial.apart {
                self.keep(&[id]);
            }
            let args = self.edge_args(check.failed);
            self.values[id.1] = Some(self.known(!polarity));
            self.passed = Some(check.passed);
            (self.dest(check.failed.target.1), args, None)
        } else {
            self.values[id.1] = Some(Repr::Scalar(flag));
            let done = self.builder.create_block();
            let mut args = Vec::new();
            for &ty in types {
                self.builder.append_block_param(done, ty);
                args.push(zero(&mut self.builder, ty).into());
            }
            (done, args, Some(done))
        };
        if polarity {
            self.builder
                .ins()
                .brif(flag, outside, &outside_args, access, &[]);
        } else {
            self.builder
                .ins()
                .brif(flag, access, &[], outside, &outside_args);
        }
        self.builder.switch_to_block(access);
        done
    }

    /// End what [`Self::check`] began. Return the values, or zeros if the check
    /// failed.
    pub(super) fn checked(&mut self, done: Option<Block>, values: Vec<Value>) -> Vec<Value> {
        let Some(done) = done else {
            return values;
        };
        let args: Vec<BlockArg> = values.into_iter().map(Into::into).collect();
        self.builder.ins().jump(done, &args);
        self.builder.switch_to_block(done);
        self.builder.block_params(done).to_vec()
    }

    pub(super) fn known(&mut self, flag: bool) -> Repr {
        Repr::Scalar(constant(&mut self.builder, Constant::Bool(flag)))
    }
}
