//! Remove scalar block parameters that only repeat another value.
//!
//! A conditional passes every lane of its result to its join, and a loop every
//! lane of its state to its header. Most of them are one value that dominates
//! the block, merged with itself or with the padding of alternatives that are
//! not selected. Each one costs a copy, often between two stack slots.
//!
//! Padding can be any value where nothing reads it. Operations read only the
//! lanes of the selected alternative, except for those that take a value as a
//! whole: equality, and any call, store or return that may keep it. A
//! parameter that may reach one of these keeps its padding, which is zero.
//!
//! Buffers are left alone, because edges transfer their owners.
use super::{
    copy::{edges, operands, reads, remap},
    verify::{Dominance, reverse_postorder},
    *,
};

/// Passes after which a parameter that still changes is kept.
const PASSES: usize = 64;

pub(crate) fn simplify(module: &mut Module) -> Result<(), Error> {
    for (index, function) in module.functions.iter_mut().enumerate() {
        let function_id = FunctionId(index);
        let Some(body) = &mut function.body else {
            continue;
        };
        // The verifier reports an unfinished body.
        if body.blocks.iter().all(|block| block.exit.is_some()) {
            simplify_body(body, function_id)?;
        }
    }
    Ok(())
}

/// What defines each value.
struct Values {
    block: Vec<usize>,
    padding: Vec<bool>,
    /// The operands of each `Select`. The condition is one of them, because a
    /// Bool lane becomes a word of a row by choosing between 1 and 0.
    choices: Vec<Option<[ValueId; 3]>>,
    /// What the edges pass to each parameter that may be removed.
    incoming: Vec<Option<Vec<ValueId>>>,
}

impl Values {
    fn of(body: &Body) -> Self {
        let count = body.value_types.len();
        let mut values = Self {
            block: vec![0; count],
            padding: vec![false; count],
            choices: vec![None; count],
            incoming: vec![None; count],
        };
        for (at, block) in body.blocks.iter().enumerate() {
            for &param in &block.params {
                values.block[param.1] = at;
                if at != 0 && matches!(body.value_types[param.1], Type::Scalar(_)) {
                    values.incoming[param.1] = Some(Vec::new());
                }
            }
            for instruction in &block.instructions {
                for &result in &instruction.results {
                    values.block[result.1] = at;
                    values.padding[result.1] = matches!(instruction.op, Op::Padding(_));
                    if let Op::Select(condition, yes, no) = instruction.op {
                        values.choices[result.1] = Some([condition, yes, no]);
                    }
                }
            }
        }
        for block in &body.blocks {
            let term = &block.exit.as_ref().expect("an exit").term;
            if let Terminator::TryCall { success, .. } = term {
                // These are the results of the call.
                for param in &body.blocks[success.1].params {
                    values.incoming[param.1] = None;
                }
            }
            for edge in term.edges() {
                for (&param, &arg) in body.blocks[edge.target.1].params.iter().zip(&edge.args) {
                    if let Some(incoming) = &mut values.incoming[param.1] {
                        incoming.push(arg);
                    }
                }
            }
        }
        values
    }

    /// The values that reach an operation which reads more than the selected
    /// alternative.
    fn observed(&self, body: &Body) -> Vec<bool> {
        let mut pending = Vec::new();
        for block in &body.blocks {
            for instruction in &block.instructions {
                match &instruction.op {
                    Op::Call(_, args) => pending.extend(args),
                    Op::Compare(Compare::Eq | Compare::Ne, a, b) => pending.extend([a, b]),
                    Op::Store(_, _, value) => pending.push(*value),
                    _ => {}
                }
            }
            match &block.exit.as_ref().expect("an exit").term {
                Terminator::Return(values) => pending.extend(values),
                Terminator::TryCall { args, .. } => pending.extend(args),
                _ => {}
            }
        }
        let mut observed = vec![false; body.value_types.len()];
        while let Some(value) = pending.pop() {
            if !std::mem::replace(&mut observed[value.1], true) {
                pending.extend(self.choices[value.1].iter().flatten());
                pending.extend(self.incoming[value.1].iter().flatten());
            }
        }
        observed
    }
}

fn simplify_body(body: &mut Body, function: FunctionId) -> Result<(), Error> {
    let order = reverse_postorder(body, function)?;
    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    for (at, block) in body.blocks.iter().enumerate() {
        for target in block.exit.as_ref().expect("an exit").term.successors() {
            predecessors[target.1].push(at);
        }
    }
    let dominance = Dominance::compute(&order, &predecessors);
    let values = Values::of(body);
    let observed = values.observed(body);

    // What stands for each parameter: itself once `kept`, or a value whose
    // definition dominates it. Nothing yet if only padding has reached it.
    let count = body.value_types.len();
    let all = |at: usize| ValueId(function, at);
    let mut stands: Vec<_> = (0..count)
        .map(|at| values.incoming[at].is_none().then_some(all(at)))
        .collect();
    let mut kept: Vec<_> = stands.iter().map(Option::is_some).collect();
    for pass in 0.. {
        let mut changed = false;
        for &block in &order {
            for &param in &body.blocks[block].params {
                if kept[param.1] {
                    continue;
                }
                let args = values.incoming[param.1].as_ref().expect("a merge");
                let ignored = |arg: &ValueId| values.padding[arg.1] && !observed[param.1];
                let mut found = args
                    .iter()
                    .filter(|arg| !ignored(arg))
                    .filter_map(|arg| stands[arg.1]);
                let Some(first) = found.next() else {
                    continue;
                };
                let from = values.block[first.1];
                let new = if found.all(|other| other == first)
                    && from != block
                    && dominance.contains(from, block)
                    && (pass < PASSES || stands[param.1] == Some(first))
                {
                    first
                } else {
                    kept[param.1] = true;
                    param
                };
                changed |= stands[param.1] != Some(new);
                stands[param.1] = Some(new);
            }
        }
        if !changed {
            break;
        }
    }
    // One that only ever holds padding stays if anything uses it.
    let stands: Vec<_> = (0..count).map(|at| stands[at].unwrap_or(all(at))).collect();

    // Keep what an operation or another kept parameter uses.
    let mut pending = Vec::new();
    for block in &mut body.blocks {
        for instruction in &mut block.instructions {
            operands(&mut instruction.op, |value| pending.push(*value));
        }
        let term = &mut block.exit.as_mut().expect("an exit").term;
        reads(term, |value| pending.push(*value));
    }
    // Buffers and the parameters of the entry always stay.
    let buffer = |at: &usize| values.incoming[*at].is_none();
    pending.extend((0..count).filter(buffer).map(all));
    let mut used = vec![false; count];
    while let Some(value) = pending.pop() {
        let value = stands[value.1];
        if !std::mem::replace(&mut used[value.1], true) {
            pending.extend(values.incoming[value.1].iter().flatten());
        }
    }
    let stays = |at: usize| values.incoming[at].is_none() || used[at] && stands[at] == all(at);

    let params: Vec<_> = body.blocks.iter().map(|b| b.params.clone()).collect();
    let mut new = vec![None; count];
    let mut types = Vec::with_capacity(count);
    for at in (0..count).filter(|&at| stays(at)) {
        new[at] = Some(types.len());
        types.push(body.value_types[at]);
    }
    for block in &mut body.blocks {
        block.params.retain(|param| stays(param.1));
        edges(&mut block.exit.as_mut().expect("an exit").term, |edge| {
            let mut kept = params[edge.target.1].iter().map(|param| stays(param.1));
            edge.args.retain(|_| kept.next().unwrap_or(true));
        });
        let rename = |value: &mut ValueId| {
            value.1 = new[stands[value.1].1].expect("a value in use stays");
        };
        remap(block, rename, |_| {});
    }
    body.value_types = types;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            builder::Builder,
            tests::{end, one, plain},
        },
        *,
    };

    /// The blocks of one function of two integers and a flag, before and
    /// after, by the number of their parameters.
    fn params(
        results: usize,
        build: impl FnOnce(&mut Builder<'_>, BlockId, [ValueId; 3]) -> Result<(), Error>,
    ) -> [Vec<usize>; 2] {
        let mut module = Module::default();
        let signature = Signature {
            params: vec![Type::I64, Type::I64, Type::BOOL],
            results: vec![Type::I64; results],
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
        let count = |module: &Module| {
            let blocks = &module.functions[id.0].body.as_ref().unwrap().blocks;
            blocks.iter().map(|block| block.params.len()).collect()
        };
        module.verify().unwrap();
        let before = count(&module);
        simplify(&mut module).unwrap();
        module.verify().unwrap();
        [before, count(&module)]
    }

    /// `if flag then x else padding`, and how the join uses the result.
    fn padded(use_it: impl FnOnce(&mut Builder<'_>, BlockId, ValueId) -> ValueId) -> usize {
        let [_, after] = params(1, |b, entry, [x, _, flag]| {
            let [yes, no] = [b.block(&[], plain())?, b.block(&[], plain())?];
            let join = b.block(&[Type::I64], plain())?;
            let branch = Terminator::Branch(flag, Edge::new(yes, []), Edge::new(no, []));
            end(b, entry, branch)?;
            end(b, yes, Terminator::Jump(Edge::new(join, [x])))?;
            let padding = one(b, no, Op::Padding(Scalar::I64))?;
            end(b, no, Terminator::Jump(Edge::new(join, [padding])))?;
            let merged = b.params(join)?[0];
            let result = use_it(b, join, merged);
            end(b, join, Terminator::Return(vec![result]))
        });
        after[3]
    }

    #[test]
    fn padding_gives_way_unless_a_whole_value_is_read() {
        let add = |b: &mut Builder<'_>, at, v| one(b, at, Op::WrapAdd(v, v)).unwrap();
        assert_eq!(padded(add), 0);
        assert_eq!(padded(|_, _, v| v), 1);
        let through_a_select = |b: &mut Builder<'_>, at, v| {
            let zero = one(b, at, Op::Const(Constant::I64(0))).unwrap();
            let less = one(b, at, Op::Compare(Compare::Lt, v, zero)).unwrap();
            one(b, at, Op::Select(less, zero, v)).unwrap()
        };
        assert_eq!(padded(through_a_select), 1);
        let equal = |b: &mut Builder<'_>, at, v| {
            let same = one(b, at, Op::Compare(Compare::Eq, v, v)).unwrap();
            let one_or_two = [1, 2].map(|n| one(b, at, Op::Const(Constant::I64(n))).unwrap());
            one(b, at, Op::Select(same, one_or_two[0], one_or_two[1])).unwrap()
        };
        assert_eq!(padded(equal), 1);
    }

    #[test]
    fn a_flag_that_is_returned_as_a_word_keeps_its_padding() {
        let [_, after] = params(1, |b, entry, [_, _, flag]| {
            let [yes, no] = [b.block(&[], plain())?, b.block(&[], plain())?];
            let join = b.block(&[Type::BOOL], plain())?;
            let branch = Terminator::Branch(flag, Edge::new(yes, []), Edge::new(no, []));
            end(b, entry, branch)?;
            end(b, yes, Terminator::Jump(Edge::new(join, [flag])))?;
            let padding = one(b, no, Op::Padding(Scalar::Bool))?;
            end(b, no, Terminator::Jump(Edge::new(join, [padding])))?;
            let merged = b.params(join)?[0];
            let [set, clear] = [1, 0].map(|n| one(b, join, Op::Const(Constant::I64(n))).unwrap());
            let word = one(b, join, Op::Select(merged, set, clear))?;
            end(b, join, Terminator::Return(vec![word]))
        });
        assert_eq!(after[3], 1);
    }

    #[test]
    fn a_loop_keeps_only_the_state_that_changes_and_is_read() {
        let [before, after] = params(1, |b, entry, [x, y, _]| {
            // `old` holds the previous `n`, which is another value although
            // both edges pass a definition that dominates the loop's end.
            let head = b.block(&[Type::I64; 5], plain())?;
            let [body, exit] = [b.block(&[], plain())?, b.block(&[], plain())?];
            end(b, entry, Terminator::Jump(Edge::new(head, [x, y, x, x, x])))?;
            let [n, fixed, old, unread, swapped] = b.params(head)?.try_into().expect("five");
            let more = one(b, head, Op::Compare(Compare::Lt, n, fixed))?;
            let branch = Terminator::Branch(more, Edge::new(body, []), Edge::new(exit, []));
            end(b, head, branch)?;
            let next = one(b, body, Op::WrapAdd(n, fixed))?;
            let more = one(b, body, Op::WrapAdd(unread, next))?;
            let args = [next, fixed, n, more, swapped];
            end(b, body, Terminator::Jump(Edge::new(head, args)))?;
            let sum = one(b, exit, Op::WrapAdd(old, swapped))?;
            end(b, exit, Terminator::Return(vec![sum]))
        });
        assert_eq!(before, [3, 5, 0, 0]);
        // `n`, `old` and `unread`, which an addition still reads.
        assert_eq!(after, [3, 3, 0, 0]);
    }
}
