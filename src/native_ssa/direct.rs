//! Write a new text into the rows that take it.
//!
//! A map that makes a text for each row has it allocated, copied into the arena
//! of the rows and freed. If the store is the only use of the text, a helper
//! can write it into the arena in the first place. This finds the calls by the
//! branches on their flags, so `branches.rs` comes first.
use super::{
    branches::compact,
    copy::{edges, operands, reads},
    rows::Helper,
    storage::Contracts,
    *,
};

/// Helpers that make a text, and those that store it in rows as well. The
/// second kind takes the rows, a row, its words, the first word of the lane and
/// then what the first kind takes.
const PAIRS: [(Helper, Helper); 1] = [(Helper::Replace, Helper::SetReplaced)];

/// The block that makes a text, the one that stores it, and the text.
struct Pair {
    from: usize,
    to: usize,
    text: ValueId,
    into: Helper,
}

pub(crate) fn simplify(module: &mut Module, contracts: &mut Contracts) -> Result<(), Error> {
    let named = |name: &str| module.functions.iter().position(|f| f.name == name);
    let [store, release] = [Helper::SetText.name(), "nc_utf8_release_v1"].map(named);
    let makers: Vec<_> = PAIRS
        .iter()
        .filter_map(|&(make, into)| Some((named(make.name())?, into)))
        .collect();
    let (Some(store), false) = (store, makers.is_empty()) else {
        return Ok(());
    };
    for index in 0..module.functions.len() {
        let Some(body) = &module.functions[index].body else {
            continue;
        };
        // The verifier reports an unfinished body.
        if body.blocks.iter().any(|block| block.exit.is_none()) {
            continue;
        }
        let pairs = find(body, store, release, &makers);
        if pairs.is_empty() {
            continue;
        }
        for pair in pairs {
            let into = pair.into.declare(module, contracts)?;
            let body = module.functions[index].body.as_mut().expect("a body");
            join(body, &pair, into, release);
        }
        compact(module.functions[index].body.as_mut().expect("a body"));
    }
    Ok(())
}

fn find(
    body: &Body,
    store: usize,
    release: Option<usize>,
    makers: &[(usize, Helper)],
) -> Vec<Pair> {
    let count = body.value_types.len();
    let mut uses = vec![0; count];
    let mut releases = vec![0; count];
    let mut entered = vec![0; body.blocks.len()];
    for block in &body.blocks {
        for instruction in &block.instructions {
            operands(&mut instruction.op.clone(), |value| uses[value.1] += 1);
            if let Op::Call(callee, args) = &instruction.op
                && Some(callee.0) == release
            {
                releases[args[0].1] += 1;
            }
        }
        let mut term = block.exit.as_ref().expect("an exit").term.clone();
        reads(&mut term, |value| uses[value.1] += 1);
        edges(&mut term, |edge| {
            edge.args.iter().for_each(|value| uses[value.1] += 1);
        });
        for target in term.successors() {
            entered[target.1] += 1;
        }
    }

    let pair = |from: usize| {
        let block = &body.blocks[from];
        let last = block.instructions.last()?;
        let Op::Call(maker, _) = &last.op else {
            return None;
        };
        let &(_, into) = makers.iter().find(|(id, _)| *id == maker.0)?;
        let &[text, failed] = &last.results[..] else {
            return None;
        };
        let Terminator::Branch(cond, _, next) = &block.exit.as_ref()?.term else {
            return None;
        };
        let to = next.target.1;
        // Nothing else may read the flag, or lead to the store.
        if *cond != failed || uses[failed.1] != 1 || entered[to] != 1 {
            return None;
        }
        // Only constants come between, so the texts that the helper reads are
        // as they were, and a failure leaves as many owners.
        let (last, before) = body.blocks[to].instructions.split_last()?;
        let Op::Call(callee, args) = &last.op else {
            return None;
        };
        let stored = callee.0 == store
            && args[3] == text
            && before.iter().all(|i| matches!(i.op, Op::Const(_)))
            && uses[text.1] == 1 + releases[text.1];
        let tested = matches!(
            &body.blocks[to].exit.as_ref()?.term,
            Terminator::Branch(cond, ..) if *cond == last.results[0]
        );
        (stored && tested && uses[last.results[0].1] == 1).then_some(Pair {
            from,
            to,
            text,
            into,
        })
    };
    (0..body.blocks.len()).filter_map(pair).collect()
}

fn join(body: &mut Body, pair: &Pair, into: FunctionId, release: Option<usize>) {
    let made = body.blocks[pair.from].instructions.pop().expect("a maker");
    let Op::Call(_, given) = made.op else {
        unreachable!("found above");
    };
    let term = &mut body.blocks[pair.from].exit.as_mut().expect("an exit").term;
    let Terminator::Branch(_, refused, next) = term else {
        unreachable!("found above");
    };
    // Either call only fails if there is no memory. The first one's way out
    // does not release the text, which nothing owns any more.
    let refused = refused.clone();
    *term = Terminator::Jump(next.clone());

    let block = &mut body.blocks[pair.to];
    let last = block.instructions.last_mut().expect("a store");
    let Op::Call(callee, args) = &mut last.op else {
        unreachable!("found above");
    };
    *callee = into;
    let [rows, row, _, _, width, at] = args[..] else {
        unreachable!("the arguments of a store");
    };
    *args = [rows, row, width, at].into_iter().chain(given).collect();
    last.metadata = made.metadata;
    let Terminator::Branch(_, _, failed) = &mut block.exit.as_mut().expect("an exit").term else {
        unreachable!("found above");
    };
    *failed = refused;
    for block in &mut body.blocks {
        block.instructions.retain(|instruction| {
            !matches!(&instruction.op, Op::Call(callee, args)
                if Some(callee.0) == release && args[0] == pair.text)
        });
    }
}
