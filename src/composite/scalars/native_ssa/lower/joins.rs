//! Ownership across conditional regions. A join passes an owner as a block
//! parameter only if its edges disagree about it, because some arm updated or
//! took it. Every other owner dominates the join and keeps its name. The arms
//! decide, so a join records its edges and writes them when it is finished.
//! Owners that an arm acquired either leave as a result lane or end with the
//! arm.
//!
//! In the general value profile an update or a join also takes an older owner
//! that nothing reads again. An update leaves its result in the owner's place;
//! a join leaves an empty owner there. Slots that named the taken owner keep
//! the dead name, so a read that `Uses` missed fails storage verification. The
//! other arms of the join release that owner, and it has no parameter.
//!
//! A conditional whose arms all view the same older owner, or a constant, lends
//! that view onward instead of a copy, unless a later step might update the
//! owner in place.
use super::{Builder, Lowering, is_empty, moves::Moves, sequence};
use crate::composite::scalars::native_ssa::uses::{Point, Uses};
use crate::native_ssa::{
    BlockId, Edge, Error, Metadata, Op, Terminator, Type, ValueId,
    storage::{Contracts, ResultMode},
};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
thread_local! {
    /// Let regions take the owners that `hold` keeps for the next iteration.
    pub(in crate::composite::scalars::native_ssa) static MISS_HOLDS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[derive(Clone)]
pub(super) struct Join {
    pub(super) block: BlockId,
    /// Owners that were live before the conditional.
    pub(super) owners: usize,
    /// The identity of each of those owners.
    before: Vec<ValueId>,
    types: Vec<Type>,
    /// Present when a result lane is a span: every arm then supplies an
    /// independent owner, copying a borrowed value.
    copy: Option<sequence::Publication>,
    /// Whether a result lane may be a view of an older owner. A loop owns its
    /// state.
    lends: bool,
}

impl Join {
    pub(super) fn lending(mut self) -> Self {
        self.lends = self.copy.is_some();
        self
    }
}

/// What a lane would view if its join lends it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loan {
    Constant,
    /// The position of an owner that is older than the join.
    Owner(usize),
    /// An argument that a shared body borrows.
    Argument(ValueId),
}

#[derive(Default)]
pub(super) struct Ownership<'a> {
    /// Present in the profile whose updates and joins take owners.
    pub(super) uses: Option<&'a Uses>,
    contracts: Option<&'a Contracts>,
    /// The first name of an owner that an edge renamed.
    identity: BTreeMap<ValueId, ValueId>,
    /// The slot lanes that hold each owner or a view of it, by the owner's
    /// identity. A slot that was defined again leaves earlier entries behind.
    holders: BTreeMap<ValueId, Vec<(usize, usize)>>,
    /// Owners below this position belong to an enclosing region that needs
    /// them unchanged, such as the next iteration of a loop.
    pub(super) floor: usize,
    /// The values that a join could have lent.
    pub(super) asked: std::cell::RefCell<std::collections::BTreeSet<ValueId>>,
    /// Tables that a value was moved out of; see `moves.rs`.
    pub(super) moves: Moves,
    /// The identity of the owner that a lent join result views, or nothing for
    /// a constant.
    pub(super) lent: BTreeMap<ValueId, Option<ValueId>>,
    /// The arguments that a shared body borrows.
    pub(super) borrowed: Vec<ValueId>,
    /// Those that a join copies because the caller may own them. If the caller
    /// passed a view, its own code would lend them.
    pub(super) held: std::cell::RefCell<std::collections::BTreeSet<ValueId>>,
    /// The edges of each join that is not finished yet.
    open: BTreeMap<BlockId, Vec<Arrival>>,
}

/// An edge into a join, not written until the join has its parameters.
struct Arrival {
    end: BlockId,
    /// What this path calls each owner that was live before the conditional.
    owners: Vec<ValueId>,
    values: Vec<ValueId>,
    /// The lanes that still need a copy unless the join lends them.
    loans: BTreeMap<usize, Loan>,
    at: Option<Point>,
    metadata: Metadata,
}

impl<'a> Lowering<'a> {
    pub(super) fn enable_ownership(&mut self, contracts: &'a Contracts, uses: Option<&'a Uses>) {
        self.ownership.contracts = Some(contracts);
        self.ownership.uses = uses;
    }

    /// Keep the first `owners` owners in place until `unhold`.
    pub(super) fn hold(&mut self, owners: usize) -> usize {
        let floor = self.ownership.floor;
        #[cfg(test)]
        if MISS_HOLDS.get() {
            return floor;
        }
        self.ownership.floor = floor.max(owners);
        floor
    }

    pub(super) fn unhold(&mut self, floor: usize) {
        self.ownership.floor = floor;
    }

    pub(super) fn after(&self, step: usize) -> Option<Point> {
        self.ownership.uses.map(|uses| uses.after(step))
    }

    pub(super) fn entry(&self, step: usize) -> Option<Point> {
        self.ownership.uses.map(|uses| uses.entry(step))
    }

    pub(super) fn region_end(&self, step: usize, block: usize) -> Option<Point> {
        self.ownership.uses.map(|uses| uses.end(step, block))
    }

    pub(super) fn identity(&self, value: ValueId) -> ValueId {
        *self.ownership.identity.get(&value).unwrap_or(&value)
    }

    /// Record that `new` is the same owner as `old`.
    pub(super) fn rename(&mut self, old: ValueId, new: ValueId) {
        let identity = self.identity(old);
        if identity != new {
            self.ownership.identity.entry(new).or_insert(identity);
        }
    }

    pub(super) fn restore_collection_owners(&mut self, owners: &[(Type, ValueId)]) {
        self.restore_moved(owners);
        self.collection_owners.truncate(owners.len());
        self.name_collection_owners(owners.iter().map(|&(_, value)| value).collect());
    }

    pub(super) fn rebind_collection_owners(&mut self, owners: impl IntoIterator<Item = ValueId>) {
        let owners: Vec<_> = owners.into_iter().collect();
        for (at, &new) in owners.iter().enumerate() {
            if let Some(&(_, old)) = self.collection_owners.get(at) {
                self.rename(old, new);
            }
        }
        self.name_collection_owners(owners);
    }

    /// Set the values of a slot.
    pub(in crate::composite::scalars::native_ssa) fn define(
        &mut self,
        builder: &Builder<'_>,
        slot: usize,
        values: Vec<ValueId>,
    ) {
        let mut roots = Vec::new();
        for (lane, &value) in values.iter().enumerate() {
            if !matches!(builder.ty(value), Type::Buffer(_)) {
                continue;
            }
            self.roots(builder, value, &mut roots);
            for root in roots.drain(..) {
                let holders = self.ownership.holders.entry(root).or_default();
                if holders.last() != Some(&(slot, lane)) {
                    holders.push((slot, lane));
                }
            }
        }
        self.slots[slot] = Some(values);
    }

    /// The slot lanes that may hold this owner or a view of it.
    pub(super) fn holders(&self, owner: ValueId) -> impl Iterator<Item = (usize, usize, ValueId)> {
        let holders = self.ownership.holders.get(&owner).into_iter().flatten();
        holders.filter_map(|&(slot, lane)| {
            let value = self.slots[slot].as_ref()?.get(lane)?;
            Some((slot, lane, *value))
        })
    }

    /// Name each owner, here and in every slot that holds it.
    fn name_collection_owners(&mut self, owners: Vec<ValueId>) {
        for &owner in &owners {
            let identity = self.identity(owner);
            let named: Vec<_> = self
                .holders(identity)
                .filter(|&(.., value)| value != owner && self.identity(value) == identity)
                .collect();
            for (slot, lane, _) in named {
                self.slots[slot].as_mut().expect("a held value")[lane] = owner;
            }
        }
        for ((_, old), new) in self.collection_owners.iter_mut().zip(owners) {
            *old = new;
        }
    }

    /// The owners whose storage a value may read.
    pub(super) fn roots(&self, builder: &Builder<'_>, value: ValueId, roots: &mut Vec<ValueId>) {
        let mut value = value;
        loop {
            match builder.definition(value) {
                Some((Op::Call(callee, args), results)) => {
                    let contract = self.ownership.contracts.and_then(|all| all.get(callee));
                    let at = results.iter().position(|&result| result == value);
                    let mode = contract.zip(at).and_then(|(c, at)| c.results.get(at));
                    if let Some(&ResultMode::View(arg)) = mode {
                        value = args[arg];
                        continue;
                    }
                }
                Some((&Op::Select(_, yes, no), _)) => {
                    self.roots(builder, yes, roots);
                    value = no;
                    continue;
                }
                _ => (),
            }
            let owner = self.ownership.lent.get(&value).copied().flatten();
            roots.push(owner.unwrap_or_else(|| self.identity(value)));
            return;
        }
    }

    pub(super) fn reads(&self, builder: &Builder<'_>, value: ValueId, owner: ValueId) -> bool {
        if !matches!(builder.ty(value), Type::Buffer(_)) {
            return false;
        }
        let mut roots = Vec::new();
        self.roots(builder, value, &mut roots);
        roots.contains(&owner)
    }

    /// Whether an evaluation that has reached `at` may still read this owner
    /// or a view of it.
    fn read_later(&self, builder: &Builder<'_>, owner: ValueId, at: Option<Point>) -> bool {
        let Some((uses, at)) = self.ownership.uses.zip(at) else {
            return true;
        };
        self.holders(owner).any(|(slot, lane, value)| {
            uses.read_after(slot, lane, at) && self.reads(builder, value, owner)
        })
    }

    /// The position of an owner that an update may take: `value` is a whole
    /// owner, no other argument reads it, and nothing reads it after `at`.
    pub(super) fn takes(
        &self,
        builder: &Builder<'_>,
        value: ValueId,
        others: &[ValueId],
        at: Option<Point>,
    ) -> Option<usize> {
        let owner = self.identity(value);
        self.collection_owners
            .iter()
            .position(|&(_, owned)| owned == value)
            .filter(|&position| position >= self.ownership.floor)
            .filter(|_| !others.iter().any(|&arg| self.reads(builder, arg, owner)))
            .filter(|_| !self.read_later(builder, owner, at))
    }

    pub(in crate::composite::scalars::native_ssa) fn scope_ends(
        &mut self,
    ) -> crate::native_ssa::storage::cleanup::ScopeEnds {
        std::mem::take(&mut self.scope_ends)
    }

    pub(super) fn begin_join(
        &mut self,
        builder: &mut Builder<'_>,
        types: Vec<Type>,
        copy: Option<sequence::Publication>,
        metadata: &Metadata,
    ) -> Result<Join, Error> {
        let block = builder.block(&[], metadata.clone())?;
        self.ownership.open.insert(block, Vec::new());
        Ok(Join {
            block,
            owners: self.collection_owners.len(),
            before: self
                .collection_owners
                .iter()
                .map(|&(_, owner)| self.identity(owner))
                .collect(),
            types,
            copy,
            lends: false,
        })
    }

    /// Release owners acquired after the first `keep` at the end of `block`,
    /// except those that `moved` transfers onward.
    pub(super) fn end_scope(&mut self, block: BlockId, keep: usize, moved: &[ValueId]) {
        let ended: Vec<_> = self
            .collection_owners
            .drain(keep..)
            .map(|(_, owner)| owner)
            .filter(|owner| !moved.contains(owner))
            .collect();
        if !ended.is_empty() {
            self.scope_ends.entry(block).or_default().extend(ended);
        }
    }

    /// Leave `end` for a join. Nothing on this path reads an older owner
    /// after `at`; without it, only owners acquired since the join began move.
    pub(super) fn enter_join(
        &mut self,
        builder: &mut Builder<'_>,
        mut end: BlockId,
        join: &Join,
        mut values: Vec<ValueId>,
        at: Option<Point>,
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let mut loans = BTreeMap::new();
        if let Some(copy) = join.copy {
            for lane in 0..values.len() {
                // Nothing in a slot follows an owner that an edge moves.
                self.move_out(
                    builder,
                    &mut end,
                    &mut values,
                    lane,
                    at,
                    false,
                    copy.refused(),
                    metadata,
                )?;
            }
            let mut moved = BTreeSet::new();
            let mut lent = Vec::new();
            for lane in 0..values.len() {
                let (value, ty) = (&mut values[lane], &join.types[lane]);
                if !copy.copies(*ty) {
                    continue;
                }
                let owner = self
                    .collection_owners
                    .iter()
                    .position(|&(_, owner)| owner == *value);
                let moves = owner.is_some_and(|owner| {
                    !moved.contains(value)
                        && (owner >= join.owners
                            || self.takes(builder, *value, &lent, at).is_some())
                });
                if !moves {
                    // An edge transfers an owner that it names.
                    let loan = self.loan(builder, *value, join, at);
                    if let Some(loan) = loan.filter(|_| !self.owns(*value)) {
                        lent.push(*value);
                        loans.insert(lane, loan);
                        continue;
                    }
                    *value = copy.emit(builder, &mut end, *value, *ty, metadata)?;
                    continue;
                }
                moved.insert(*value);
                if let Some(owner) = owner.filter(|&owner| owner < join.owners) {
                    let empty = builder.emit(end, Op::EmptyOwner(*ty), metadata.clone())?[0];
                    self.collection_owners[owner].1 = empty;
                }
            }
        }
        self.end_scope(end, join.owners, &values);
        let Some(open) = self.ownership.open.get_mut(&join.block) else {
            // The back edge of a loop. The body held every older owner, and
            // the storage verifier refuses a header whose edges disagree.
            let edge = Edge::new(join.block, values);
            return builder.terminate(end, Terminator::Jump(edge), metadata.clone());
        };
        open.push(Arrival {
            end,
            owners: self.collection_owners.iter().map(|&(_, v)| v).collect(),
            values,
            loans,
            at,
            metadata: metadata.clone(),
        });
        Ok(())
    }

    /// What a value that is no owner of this path views, if a join can lend it.
    fn loan(
        &self,
        builder: &Builder<'_>,
        value: ValueId,
        join: &Join,
        at: Option<Point>,
    ) -> Option<Loan> {
        if !join.lends || at.is_none() {
            return None;
        }
        if constant(builder, value) || self.ownership.lent.get(&value) == Some(&None) {
            self.ownership.asked.borrow_mut().insert(value);
            return Some(Loan::Constant);
        }
        let mut roots = Vec::new();
        self.roots(builder, value, &mut roots);
        roots.dedup();
        let &[root] = &roots[..] else {
            return None;
        };
        self.ownership.asked.borrow_mut().insert(root);
        if self.ownership.borrowed.contains(&root) {
            return Some(Loan::Argument(root));
        }
        let mut owners = self.collection_owners[..join.owners].iter();
        let owner = owners.position(|&(_, owner)| self.identity(owner) == root)?;
        Some(Loan::Owner(owner))
    }

    /// Decide which lanes of a join are views, and of which owner. The other
    /// arms copy theirs now.
    fn settle_loans(
        &self,
        builder: &mut Builder<'_>,
        join: &Join,
        edges: &mut [Arrival],
        carried: &[usize],
    ) -> Result<BTreeMap<usize, Option<ValueId>>, Error> {
        let mut lent = BTreeMap::new();
        let Some(copy) = join.copy.filter(|_| join.lends) else {
            return Ok(lent);
        };
        for (lane, &ty) in join.types.iter().enumerate() {
            let loans: Option<Vec<_>> = edges.iter().map(|e| e.loans.get(&lane).copied()).collect();
            let owner = loans.and_then(|loans| {
                let mut owners = loans.into_iter().filter(|loan| *loan != Loan::Constant);
                let Some(first) = owners.next() else {
                    return Some(None);
                };
                let same = owners.all(|other| other == first);
                let last = edges.last().and_then(|edge| edge.at);
                let (same, owner) = match first {
                    Loan::Constant => unreachable!("constants are filtered"),
                    Loan::Argument(value) => {
                        return (same && self.lends(value, last)).then_some(Some(value));
                    }
                    Loan::Owner(at) => {
                        let same = same && !carried.contains(&at);
                        (same, self.identity(edges[0].owners[at]))
                    }
                };
                (same && self.only_viewed(owner, last)).then_some(Some(owner))
            });
            if let Some(owner) = owner {
                lent.insert(lane, owner);
                continue;
            }
            for edge in edges.iter_mut().filter(|e| e.loans.contains_key(&lane)) {
                let value = edge.values[lane];
                edge.values[lane] = copy.emit(builder, &mut edge.end, value, ty, &edge.metadata)?;
            }
        }
        Ok(lent)
    }

    /// Whether nothing after `at` might update this owner in place.
    pub(super) fn only_viewed(&self, owner: ValueId, at: Option<Point>) -> bool {
        let Some((uses, at)) = self.ownership.uses.zip(at) else {
            return false;
        };
        let shape = |slot| self.shape(slot);
        self.holders(owner)
            .filter(|&(.., value)| self.identity(value) == owner)
            .all(|(slot, lane, _)| uses.only_viewed(self.plan, &shape, slot, lane, at))
    }

    /// Write the edges of a join and continue after it.
    pub(super) fn finish_join(
        &mut self,
        builder: &mut Builder<'_>,
        join: Join,
    ) -> Result<Vec<ValueId>, Error> {
        let edges = self.ownership.open.remove(&join.block);
        let mut edges = edges.expect("a join finishes once");
        let mut owners = edges[0].owners.clone();
        let carried: Vec<_> = (0..join.owners)
            .filter(|&at| edges.iter().any(|edge| edge.owners[at] != owners[at]))
            .collect();
        let lent = self.settle_loans(builder, &join, &mut edges, &carried)?;
        // An arm took these, so nothing reads them after the join. The other
        // arms release theirs, rather than pass them on to be released later.
        let (taken, carried): (Vec<_>, Vec<_>) = carried.into_iter().partition(|&at| {
            edges.iter().any(|edge| {
                let owner = edge.owners[at];
                let empty = matches!(builder.definition(owner), Some((Op::EmptyOwner(_), _)));
                empty && self.identity(owner) != join.before[at]
            })
        });
        for edge in &edges {
            let ended = taken.iter().map(|&at| edge.owners[at]);
            if !taken.is_empty() {
                self.scope_ends.entry(edge.end).or_default().extend(ended);
            }
        }
        let mut types: Vec<_> = carried
            .iter()
            .map(|&at| self.collection_owners[at].0)
            .collect();
        types.extend(&join.types);
        builder.set_params(join.block, &types)?;
        let (params, values) = builder.params(join.block)?.split_at(carried.len());
        let (params, mut values) = (params.to_vec(), values.to_vec());
        for (&at, &param) in carried.iter().zip(&params) {
            owners[at] = param;
        }
        for at in taken {
            // Later positions count from the owners before them.
            let empty = Op::EmptyOwner(self.collection_owners[at].0);
            owners[at] = builder.emit(join.block, empty, Metadata::default())?[0];
        }
        for (at, &owner) in owners.iter().enumerate() {
            // No slot names what an arm left in place of an owner it took.
            let took = |edge: &Arrival| self.identity(edge.owners[at]) != join.before[at];
            if edges.iter().any(took) {
                self.collection_owners[at].1 = owner;
            }
        }
        self.rebind_collection_owners(owners);
        for &lane in lent.keys() {
            // Stay known to be empty.
            if edges.iter().all(|e| is_empty(builder, e.values[lane])) {
                let op = empty(join.types[lane]);
                values[lane] = builder.emit(join.block, op, Metadata::default())?[0];
            }
        }
        for edge in edges {
            let mut args: Vec<_> = carried.iter().map(|&at| edge.owners[at]).collect();
            args.extend(edge.values);
            let jump = Terminator::Jump(Edge::new(join.block, args));
            builder.terminate(edge.end, jump, edge.metadata)?;
        }
        if let Some(copy) = join.copy {
            for (lane, (&value, &ty)) in values.iter().zip(&join.types).enumerate() {
                match lent.get(&lane) {
                    _ if !copy.copies(ty) => {}
                    Some(&owner) => {
                        self.ownership.lent.insert(value, owner);
                    }
                    None => self.collection_owners.push((ty, value)),
                }
            }
        }
        Ok(values)
    }

    /// Return the result with one independent owner per span lane. Copy a
    /// loan, and an owner that an earlier lane already transferred. Cleanup
    /// releases the remaining owners here and at a refused copy.
    pub(super) fn publish_spans(
        &self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        mut values: Vec<ValueId>,
        copy: sequence::Publication,
        types: &[Type],
        metadata: &Metadata,
    ) -> Result<(), Error> {
        let mut moved = Vec::new();
        for (value, ty) in span_lanes(&mut values, types, copy) {
            let owned = self
                .collection_owners
                .iter()
                .any(|&(_, owner)| owner == *value);
            if owned && !moved.contains(value) {
                moved.push(*value);
            } else {
                *value = copy.emit(builder, &mut block, *value, *ty, metadata)?;
            }
        }
        builder.terminate(block, Terminator::Return(values), metadata.clone())
    }
}

/// A view of nothing.
pub(super) fn empty(ty: Type) -> Op {
    match ty {
        Type::TEXT => Op::EmptyText,
        Type::ROWS => Op::EmptyRows,
        Type::BYTES => Op::EmptyBytes,
        _ => Op::EmptySpan,
    }
}

/// Whether a value reads storage that no owner holds.
pub(super) fn constant(builder: &Builder<'_>, value: ValueId) -> bool {
    let definition = builder.definition(value);
    definition.is_some_and(|(op, _)| {
        matches!(
            op,
            Op::Text(_)
                | Op::Bytes(_)
                | Op::EmptyText
                | Op::EmptySpan
                | Op::EmptyRows
                | Op::EmptyBytes
        )
    })
}

fn span_lanes<'a>(
    values: &'a mut [ValueId],
    types: &'a [Type],
    copy: sequence::Publication,
) -> impl Iterator<Item = (&'a mut ValueId, &'a Type)> {
    values
        .iter_mut()
        .zip(types)
        .filter(move |(_, ty)| copy.copies(**ty))
}
