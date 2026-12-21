//! A narrow structural rule for the ordered sum loop used by array lowering.
//! A final sum in range is insufficient: bound every prefix from the seed.

use super::{
    Interval, Proof,
    analysis::{Definitions, spend},
};
use crate::native_ssa::*;
use std::collections::BTreeMap;

pub(super) struct Prefix {
    head: usize,
    limit: ValueId,
    initial_block: usize,
    initial: ValueId,
    term: ValueId,
}

impl Prefix {
    pub(super) fn prove(
        &self,
        exits: &[Option<Vec<Interval>>],
        state: &[Interval],
    ) -> Option<Proof> {
        let initial = exits[self.initial_block].as_ref()?[self.initial.1];
        let iterations = exits[self.head].as_ref()?[self.limit.1].high.max(0);
        let term = state[self.term.1];
        Some(Proof::Prefix {
            initial,
            term,
            iterations,
            all_prefixes: initial.prefixes(term, iterations)?,
        })
    }
}

pub(super) fn discover(
    body: &Body,
    definitions: &Definitions<'_>,
    work: &mut usize,
) -> Option<BTreeMap<ValueId, Prefix>> {
    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    for (index, block) in body.blocks.iter().enumerate() {
        spend(work, 1)?;
        for target in block
            .exit
            .as_ref()
            .expect("verified block")
            .term
            .successors()
        {
            predecessors[target.1].push(index);
        }
    }
    let pattern = Pattern {
        body,
        definitions,
        predecessors,
    };
    let mut prefixes = BTreeMap::new();
    for head in 0..body.blocks.len() {
        spend(work, 1)?;
        if let Some((value, prefix)) = pattern.recognize(head, work) {
            prefixes.insert(value, prefix);
        } else if *work == 0 {
            return None;
        }
    }
    Some(prefixes)
}

struct Pattern<'a> {
    body: &'a Body,
    definitions: &'a Definitions<'a>,
    predecessors: Vec<Vec<usize>>,
}

impl Pattern<'_> {
    fn term(&self, block: usize) -> &Terminator {
        &self.body.blocks[block]
            .exit
            .as_ref()
            .expect("verified block")
            .term
    }

    fn constant(&self, id: ValueId, expected: i64) -> bool {
        matches!(self.definitions[id.1], Some((_, Op::Const(Constant::I64(value)))) if *value == expected)
    }

    fn exits(&self, block: usize) -> bool {
        matches!(
            self.term(block),
            Terminator::Return(_) | Terminator::Fail { .. } | Terminator::FailPair { .. }
        )
    }

    fn recognize(&self, head: usize, work: &mut usize) -> Option<(ValueId, Prefix)> {
        let [cursor, acc] = self.body.blocks[head].params[..] else {
            return None;
        };
        if self.body.value_types[acc.1] != Type::I64 || self.predecessors[head].len() != 2 {
            return None;
        }
        let Terminator::Branch(cond, stay, exit) = self.term(head) else {
            return None;
        };
        let Some((_, Op::Compare(Compare::Lt, lhs, limit))) = self.definitions[cond.1] else {
            return None;
        };
        if *lhs != cursor || !self.exits(exit.target.1) {
            return None;
        }

        // The true edge enters an exclusive chain to the sole backedge.
        // Internal guards may take other edges only to immediate exits.
        let mut chain = Vec::new();
        let mut previous = head;
        let mut current = stay.target.1;
        let update = loop {
            spend(work, 1)?;
            if self.predecessors[current] != [previous] {
                return None;
            }
            chain.push(current);
            let next = match self.term(current) {
                Terminator::Jump(edge) if edge.target.1 == head => break edge,
                Terminator::Jump(edge) => edge,
                Terminator::Branch(_, yes, no) if self.exits(yes.target.1) => no,
                Terminator::Branch(_, yes, no) if self.exits(no.target.1) => yes,
                _ => return None,
            };
            (previous, current) = (current, next.target.1);
        };
        let initial_block = self.predecessors[head]
            .iter()
            .copied()
            .find(|&pre| pre != current)?;
        let Terminator::Jump(first) = self.term(initial_block) else {
            return None;
        };
        let [zero, initial] = first.args[..] else {
            return None;
        };
        let [next, updated] = update.args[..] else {
            return None;
        };
        let Some((_, Op::WrapAdd(index, unit))) = self.definitions[next.1] else {
            return None;
        };
        if *index != cursor || !self.constant(*unit, 1) || !self.constant(zero, 0) {
            return None;
        }
        let Some((update_block, Op::Checked(Math::Add, x, y))) = self.definitions[updated.1] else {
            return None;
        };
        let term = if *x == acc {
            *y
        } else if *y == acc {
            *x
        } else {
            return None;
        };
        if !chain.contains(&update_block) {
            return None;
        }
        // `updated` must be the numeric result, not the Boolean failure flag.
        // The header's i64 accumulator parameter enforces this through SSA typing.
        Some((
            updated,
            Prefix {
                head,
                limit: *limit,
                initial_block,
                initial,
                term,
            },
        ))
    }
}
