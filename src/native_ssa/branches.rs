//! Remove branches that repeat what an earlier one has decided.
//!
//! `a or b` gives its result to a block that may only branch on it, although
//! the edge from `a` knows the answer. A check of a flag may first compare it
//! with `false`. Neither changes what a function does, but the emitters would
//! have to compute the flag as a word and then test it.
use super::{
    copy::{edges, operands, reads, remap},
    verify::reached,
    *,
};
use std::ops::Range;

pub(crate) fn simplify(module: &mut Module) {
    for function in &mut module.functions {
        let Some(body) = &mut function.body else {
            continue;
        };
        // The verifier reports an unfinished body.
        if body.blocks.iter().any(|block| block.exit.is_none()) {
            continue;
        }
        // Each round removes an operation or a block, or is the last one.
        while decide(body) | thread(body) {
            compact(body);
        }
    }
    fit(module);
}

/// Let each call rename only the sites that its callee can still return. A
/// branch that is gone may have had the first or the last of them.
fn fit(module: &mut Module) {
    let common = module.common_sites;
    let join = |a: Option<Range<usize>>, b: Option<Range<usize>>| match (a, b) {
        (Some(a), Some(b)) => Some(a.start.min(b.start)..a.end.max(b.end)),
        (a, b) => a.or(b),
    };
    let mut returned: Vec<Option<Range<usize>>> = vec![None; module.functions.len()];
    // What a function returns follows from what it calls. Nothing calls deeper
    // than there are functions, and most modules need two rounds.
    loop {
        let mut changed = false;
        for index in 0..module.functions.len() {
            let Some(body) = &mut module.functions[index].body else {
                continue;
            };
            let mut all = None;
            for block in &mut body.blocks {
                let Some(exit) = &mut block.exit else {
                    return;
                };
                let found = match &mut exit.term {
                    Terminator::TryCall { callee, sites, .. } => match sites {
                        Some(shift) => {
                            let to = shift.delta();
                            let target = returned[callee.0].clone().map(|range| {
                                let start = range.start.checked_add_signed(to as isize);
                                let start = start.expect("a site of the caller");
                                start..start + range.len()
                            });
                            // As in the verifier, nobody renames a named site.
                            target.filter(|to| to.start >= common)
                        }
                        None => returned[callee.0].clone(),
                    },
                    term => {
                        let site = term.failure().map(|(site, _)| site.0);
                        site.filter(|&site| site >= common)
                            .map(|site| site..site + 1)
                    }
                };
                all = join(all, found);
            }
            if returned[index] != all {
                returned[index] = all;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for body in module.functions.iter_mut().filter_map(|f| f.body.as_mut()) {
        for exit in body.blocks.iter_mut().filter_map(|b| b.exit.as_mut()) {
            if let Terminator::TryCall { callee, sites, .. } = &mut exit.term
                && let Some(shift) = *sites
            {
                *sites = returned[callee.0].clone().map(|range| SiteShift {
                    from: SiteId(range.start),
                    to: SiteId((range.start as i64 + shift.delta()) as usize),
                    count: range.len(),
                });
            }
        }
    }
}

/// What is known about a Bool.
#[derive(Clone, Copy)]
enum Flag {
    Known(bool),
    Same(ValueId),
    Not(ValueId),
}

fn flags(body: &Body) -> Vec<Option<Flag>> {
    let mut flags = vec![None; body.value_types.len()];
    let instructions = body.blocks.iter().flat_map(|block| &block.instructions);
    for instruction in instructions.clone() {
        match instruction.op {
            Op::Const(Constant::Bool(flag)) => {
                flags[instruction.results[0].1] = Some(Flag::Known(flag));
            }
            Op::Padding(Scalar::Bool) => {
                flags[instruction.results[0].1] = Some(Flag::Known(false));
            }
            _ => {}
        }
    }
    for instruction in instructions {
        let Op::Compare(compare @ (Compare::Eq | Compare::Ne), a, b) = instruction.op else {
            continue;
        };
        let found = match [flags[a.1], flags[b.1]] {
            [_, Some(Flag::Known(flag))] => Some((a, flag)),
            [Some(Flag::Known(flag)), _] => Some((b, flag)),
            _ => None,
        };
        flags[instruction.results[0].1] = found.map(|(other, flag)| {
            if flag == (compare == Compare::Eq) {
                Flag::Same(other)
            } else {
                Flag::Not(other)
            }
        });
    }
    flags
}

/// Branch on a flag itself, not on what it says about another one.
fn decide(body: &mut Body) -> bool {
    let flags = flags(body);
    let mut changed = false;
    for block in &mut body.blocks {
        let term = &mut block.exit.as_mut().expect("an exit").term;
        while let Terminator::Branch(cond, yes, no) = term {
            match flags[cond.1] {
                Some(Flag::Known(true)) => *term = Terminator::Jump(yes.clone()),
                Some(Flag::Known(false)) => *term = Terminator::Jump(no.clone()),
                Some(Flag::Same(other)) => *cond = other,
                Some(Flag::Not(other)) => {
                    *cond = other;
                    std::mem::swap(yes, no);
                }
                None => break,
            }
            changed = true;
        }
    }
    changed
}

/// Remove each block that only branches on one of its parameters. What leads to
/// it takes the branch.
fn thread(body: &mut Body) -> bool {
    let order = reached(body);
    let mut rank = vec![usize::MAX; body.blocks.len()];
    for (at, &block) in order.iter().enumerate() {
        rank[block] = at;
    }
    let flags = flags(body);
    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    let mut home = vec![0; body.value_types.len()];
    for &at in &order {
        let block = &body.blocks[at];
        for target in block.exit.as_ref().expect("an exit").term.successors() {
            if predecessors[target.1].last() != Some(&at) {
                predecessors[target.1].push(at);
            }
        }
        for &param in &block.params {
            home[param.1] = at;
        }
    }
    // Moving a branch never adds a use outside the block of a parameter that
    // has none, so this stays true.
    let mut outside = vec![false; body.value_types.len()];
    for &at in &order {
        read(&mut body.blocks[at], |value| {
            outside[value.1] |= home[value.1] != at;
        });
    }

    let mut changed = false;
    for &at in order.iter().skip(1) {
        let block = &body.blocks[at];
        let exit = block.exit.clone().expect("an exit");
        let Terminator::Branch(cond, yes, no) = &exit.term else {
            continue;
        };
        let Some(place) = block.params.iter().position(|param| param == cond) else {
            continue;
        };
        // Leading to both edges of the head would give a loop two entries.
        let head = predecessors[at].iter().any(|&from| rank[from] >= rank[at]);
        if head
            || !block.instructions.is_empty()
            || block.params.iter().any(|param| outside[param.1])
        {
            continue;
        }
        // The flag that an edge from a branch on `on` passes.
        let passed = |edge: &Edge, on: ValueId, taken: bool| match flags[edge.args[place].1] {
            Some(Flag::Known(flag)) => Some(flag),
            _ => (edge.args[place] == on).then_some(taken),
        };
        let ready = predecessors[at].iter().all(|&from| {
            match &body.blocks[from].exit.as_ref().expect("an exit").term {
                Terminator::Jump(_) => true,
                Terminator::Branch(on, yes, no) => {
                    [(yes, true), (no, false)].iter().all(|&(edge, taken)| {
                        edge.target.1 != at || passed(edge, *on, taken).is_some()
                    })
                }
                _ => false,
            }
        });
        if !ready {
            continue;
        }

        let params = block.params.clone();
        let along = |next: &Edge, from: &Edge| {
            let mut next = next.clone();
            for arg in &mut next.args {
                if let Some(at) = params.iter().position(|param| param == arg) {
                    *arg = from.args[at];
                }
            }
            next
        };
        for from in std::mem::take(&mut predecessors[at]) {
            let own = body.blocks[from].exit.as_mut().expect("an exit");
            match &mut own.term {
                Terminator::Jump(edge) => {
                    let edges = [yes, no].map(|next| along(next, edge));
                    let [yes, no] = edges;
                    own.term = Terminator::Branch(edge.args[place], yes, no);
                    own.metadata = exit.metadata.clone();
                }
                Terminator::Branch(on, first, second) => {
                    for (edge, taken) in [(first, true), (second, false)] {
                        if edge.target.1 == at {
                            let flag = passed(edge, *on, taken).expect("checked above");
                            *edge = along(if flag { yes } else { no }, edge);
                        }
                    }
                }
                _ => unreachable!("checked above"),
            }
            for next in own.term.successors() {
                let into = &mut predecessors[next.1];
                if !into.contains(&from) {
                    into.push(from);
                }
            }
        }
        for next in [yes, no] {
            predecessors[next.target.1].retain(|&from| from != at);
        }
        changed = true;
    }
    changed
}

fn read(block: &mut Block, mut value: impl FnMut(ValueId)) {
    for instruction in &mut block.instructions {
        operands(&mut instruction.op, |id| value(*id));
    }
    let term = &mut block.exit.as_mut().expect("an exit").term;
    reads(term, |id| value(*id));
    edges(term, |edge| edge.args.iter().for_each(|id| value(*id)));
}

/// Drop the blocks that nothing leads to, and the flags and constants that
/// nothing reads any more.
pub(super) fn compact(body: &mut Body) {
    let mut kept = vec![false; body.blocks.len()];
    for block in reached(body) {
        kept[block] = true;
    }
    let mut targets = vec![None; body.blocks.len()];
    for (new, old) in (0..kept.len()).filter(|&at| kept[at]).enumerate() {
        targets[old] = Some(new);
    }
    let mut kept = kept.into_iter();
    body.blocks.retain(|_| kept.next().expect("a block"));

    let idle = |op: &Op| matches!(op, Op::Const(_) | Op::Padding(_) | Op::Compare(..));
    let count = body.value_types.len();
    let mut needs = vec![Vec::new(); count];
    let mut pending = Vec::new();
    for block in &mut body.blocks {
        for instruction in &mut block.instructions {
            let into = if idle(&instruction.op) {
                &mut needs[instruction.results[0].1]
            } else {
                &mut pending
            };
            operands(&mut instruction.op, |value| into.push(*value));
        }
        let term = &mut block.exit.as_mut().expect("an exit").term;
        reads(term, |value| pending.push(*value));
        edges(term, |edge| pending.extend(&edge.args));
    }
    let mut used = vec![false; count];
    while let Some(value) = pending.pop() {
        if !std::mem::replace(&mut used[value.1], true) {
            pending.append(&mut needs[value.1]);
        }
    }

    let mut values = vec![None; count];
    let mut types = Vec::with_capacity(count);
    for block in &mut body.blocks {
        block
            .instructions
            .retain(|instruction| !idle(&instruction.op) || used[instruction.results[0].1]);
        let results = block.instructions.iter().flat_map(|i| &i.results);
        for value in block.params.iter().chain(results) {
            values[value.1] = Some(types.len());
            types.push(body.value_types[value.1]);
        }
    }
    for block in &mut body.blocks {
        remap(
            block,
            |value| value.1 = values[value.1].expect("a value in use stays"),
            |target| target.1 = targets[target.1].expect("a block that is reached stays"),
        );
    }
    body.value_types = types;
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            builder::Builder,
            eval::{self, Limits},
            tests::{end, one, plain},
        },
        *,
    };

    /// Build a function of three flags, and require the same result for every
    /// input after the pass. Return the number of its blocks before and after.
    fn blocks(
        build: impl FnOnce(&mut Builder<'_>, BlockId, [ValueId; 3]) -> Result<(), Error>,
    ) -> [usize; 2] {
        let mut module = Module::default();
        let signature = Signature {
            params: vec![Type::BOOL; 3],
            results: vec![Type::I64],
            ..Signature::default()
        };
        let id = module.declare("f", signature).unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let given = b.params(entry)?.try_into().expect("three");
                build(b, entry, given)
            })
            .unwrap();
        let results = |module: &Module| {
            let module = module.verify().unwrap();
            [0, 1, 2, 3, 4, 5, 6, 7].map(|input| {
                let args = [1, 2, 4].map(|bit| Constant::Bool(input & bit != 0).into());
                let run = eval::execute(module, id, &args, &mut [], Limits::default());
                run.outcome.unwrap()
            })
        };
        let count = |module: &Module| module.functions[id.0].body.as_ref().unwrap().blocks.len();
        let expected = results(&module);
        let before = count(&module);
        simplify(&mut module);
        assert_eq!(results(&module), expected);
        [before, count(&module)]
    }

    fn number(b: &mut Builder<'_>, at: BlockId, n: i64) -> Result<ValueId, Error> {
        one(b, at, Op::Const(Constant::I64(n)))
    }

    /// Two blocks that return 1 and 2.
    fn ends(b: &mut Builder<'_>) -> Result<[Edge; 2], Error> {
        let mut edges = Vec::new();
        for n in [1, 2] {
            let block = b.block(&[], plain())?;
            let result = number(b, block, n)?;
            end(b, block, Terminator::Return(vec![result]))?;
            edges.push(Edge::new(block, []));
        }
        Ok(edges.try_into().expect("two"))
    }

    /// `x or y`, then `and z` through a comparison with `false`.
    #[test]
    fn a_choice_of_flags_becomes_branches() {
        let [before, after] = blocks(|b, entry, [x, y, z]| {
            let [either, both] = [0; 2].map(|_| b.block(&[Type::BOOL], plain()).unwrap());
            let [second, third] = [0; 2].map(|_| b.block(&[], plain()).unwrap());
            let to = |block, args: &[ValueId]| Edge::new(block, args.to_vec());
            end(
                b,
                entry,
                Terminator::Branch(x, to(either, &[x]), to(second, &[])),
            )?;
            end(b, second, Terminator::Jump(to(either, &[y])))?;
            let first = b.params(either)?[0];
            let branch = Terminator::Branch(first, to(third, &[]), to(both, &[first]));
            end(b, either, branch)?;
            end(b, third, Terminator::Jump(to(both, &[z])))?;
            let given = b.params(both)?[0];
            let no = one(b, both, Op::Const(Constant::Bool(false)))?;
            let not = one(b, both, Op::Compare(Compare::Eq, given, no))?;
            let [yes, no] = ends(b)?;
            end(b, both, Terminator::Branch(not, yes, no))
        });
        // Each flag has the block that tests it.
        assert_eq!([before, after], [7, 5]);
    }

    #[test]
    fn a_flag_that_something_else_reads_keeps_its_block() {
        let [before, after] = blocks(|b, entry, [x, y, _]| {
            let either = b.block(&[Type::BOOL], plain())?;
            let second = b.block(&[], plain())?;
            let branch = Terminator::Branch(x, Edge::new(either, [x]), Edge::new(second, []));
            end(b, entry, branch)?;
            end(b, second, Terminator::Jump(Edge::new(either, [y])))?;
            let first = b.params(either)?[0];
            let [yes, no] = [b.block(&[], plain())?, b.block(&[], plain())?];
            let branch = Terminator::Branch(first, Edge::new(yes, []), Edge::new(no, []));
            end(b, either, branch)?;
            for block in [yes, no] {
                let [one_, two] = [number(b, block, 1)?, number(b, block, 2)?];
                let result = one(b, block, Op::Select(first, one_, two))?;
                end(b, block, Terminator::Return(vec![result]))?;
            }
            Ok(())
        });
        assert_eq!(before, after);
    }

    /// Each block of a loop is still entered only through its head.
    #[test]
    fn the_head_of_a_loop_keeps_its_branch() {
        let [before, after] = blocks(|b, entry, [x, y, _]| {
            let head = b.block(&[Type::BOOL], plain())?;
            let turn = b.block(&[], plain())?;
            let out = b.block(&[], plain())?;
            let no = one(b, entry, Op::Const(Constant::Bool(false)))?;
            end(b, entry, Terminator::Jump(Edge::new(head, [x])))?;
            let more = b.params(head)?[0];
            let branch = Terminator::Branch(more, Edge::new(turn, []), Edge::new(out, []));
            end(b, head, branch)?;
            end(b, turn, Terminator::Jump(Edge::new(head, [no])))?;
            let [yes, no] = ends(b)?;
            end(b, out, Terminator::Branch(y, yes, no))
        });
        assert_eq!(before, after);
    }
}
