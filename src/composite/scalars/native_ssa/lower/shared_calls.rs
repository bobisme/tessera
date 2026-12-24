//! Calls of bodies that are compiled once, and the interface of such a body.
//!
//! A body can use up an argument, as an append in place does. The caller then
//! hands the owner over. If it cannot do that without a copy, because the value
//! is a view or something still needs it, the body is expanded at that call.
//! Its steps then find out what to copy, as they do without sharing.
use super::{Builder, Lowering, Shape, is_empty, joins};
use crate::composite::scalars::native_ssa::{
    Plan, Prepared,
    aggregate_calls::Call as Outlined,
    shared::{Call, Calls, Interface, Joins, Lane, Left, Mode, Pass, Reason},
    uses::Point,
};
use crate::native_ssa::{
    BlockId, Error, Op, Terminator, Type, ValueId,
    storage::{Contract, Param, ResultMode, can_view},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

impl<'a> Lowering<'a> {
    /// A body that several calls share. The caller defines the slots that it
    /// reads with `accept`.
    pub(in crate::composite::scalars::native_ssa) fn shared(
        plan: &'a Plan,
        steps: &'a [Prepared<'a>],
        inputs: &'a [Shape],
        calls: &'a BTreeMap<usize, Outlined>,
        shared: &'a Calls,
        own: &Range<usize>,
    ) -> Self {
        let mut lowering = Self::new(plan, steps, &[], calls, &[]);
        lowering.inputs = inputs;
        lowering.shared = Some(shared);
        lowering.expanded.push(own.clone());
        lowering
    }

    /// Bind the parameters of a shared body.
    pub(in crate::composite::scalars::native_ssa) fn accept(
        &mut self,
        builder: &Builder<'_>,
        passed: &[Pass],
        params: &[ValueId],
    ) {
        for (pass, &value) in passed.iter().zip(params) {
            match pass.mode {
                Mode::Scalar => {}
                Mode::Take => self.collection_owners.push((builder.ty(value), value)),
                Mode::Borrow | Mode::Keep => match pass.join {
                    None | Some(Joins::Lend | Joins::Own) => self.ownership.borrowed.push(value),
                    Some(Joins::Copy) => {}
                },
            }
        }
    }

    /// The parameters whose use depended on whether a join may lend them, and
    /// those of them that a join copied because the caller may own them.
    pub(in crate::composite::scalars::native_ssa) fn asked(&mut self) -> [BTreeSet<ValueId>; 2] {
        [&self.ownership.asked, &self.ownership.held].map(|all| all.take())
    }

    /// What a join in a body that reads this value does with it, as far as the
    /// steps after `at` tell. Nothing for a constant, which it lends, but of
    /// which it copies a view.
    fn joins(&self, builder: &Builder<'_>, value: ValueId, at: Option<Point>) -> Option<Joins> {
        if joins::constant(builder, value) || self.ownership.lent.get(&value) == Some(&None) {
            self.ownership.asked.borrow_mut().insert(value);
            return None;
        }
        let mut roots = Vec::new();
        self.roots(builder, value, &mut roots);
        roots.dedup();
        let &[root] = &roots[..] else {
            return Some(Joins::Copy);
        };
        self.ownership.asked.borrow_mut().insert(root);
        if self.ownership.borrowed.contains(&root) {
            return Some(match self.lends(root, at) {
                true => Joins::Lend,
                false => Joins::Copy,
            });
        }
        let mut owners = self.collection_owners.iter();
        let known = owners.any(|&(_, owner)| self.identity(owner) == root);
        Some(match known && self.only_viewed(root, at) {
            true => Joins::Lend,
            false => Joins::Copy,
        })
    }

    /// Whether a join lends this argument of a shared body, as the caller's own
    /// code would do if the caller owns it.
    pub(super) fn lends(&self, param: ValueId, at: Option<Point>) -> bool {
        let lends = self.only_viewed(param, at);
        if !lends {
            self.ownership.held.borrow_mut().insert(param);
        }
        lends
    }

    /// Whether a value is an owner and not a view of one. An argument of a
    /// shared body is taken for one, and `held` has the caller check that.
    pub(super) fn owns(&self, value: ValueId) -> bool {
        if self.ownership.borrowed.contains(&value) {
            self.ownership.held.borrow_mut().insert(value);
            return true;
        }
        self.collection_owners
            .iter()
            .any(|&(_, owner)| owner == value)
    }

    /// The call that a body uses here. A joined loop expands every body, because
    /// a failure in a call would not leave for the separate loops.
    pub(super) fn shared_at(&self, index: usize, range: &Range<usize>) -> Option<&'a Call> {
        if self.joined.inside {
            return None;
        }
        self.shared?.at(index + 1, range, &self.expanded)
    }

    pub(super) fn call_or_expand(
        &mut self,
        builder: &mut Builder<'_>,
        mut block: BlockId,
        call: &'a Call,
    ) -> Result<BlockId, Error> {
        if self.shared_call(builder, &mut block, call)? {
            return Ok(block);
        }
        self.expanded.push(call.steps.clone());
        let block = self.region_steps(builder, block, call.steps.clone())?;
        self.expanded.pop();
        Ok(block)
    }

    /// Call the shared body, and define the slot of its result. Returns false,
    /// and emits nothing, if this call has to expand the body.
    pub(super) fn shared_call(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        call: &Call,
    ) -> Result<bool, Error> {
        let index = call.steps.end - 1;
        let at = self.after(index);
        // A task defines only what it captures. Never ask for more.
        if call
            .passed
            .iter()
            .any(|pass| self.slots[pass.slot].is_none())
        {
            return Ok(false);
        }
        let value = |pass: &Pass| self.values(pass.slot)[pass.lane];
        let args: Vec<_> = call.passed.iter().map(value).collect();
        // The owners that this call hands over.
        let mut owners = vec![None; args.len()];
        for (which, pass) in call.passed.iter().enumerate() {
            let value = args[which];
            let fits = match pass.mode {
                Mode::Scalar => continue,
                // Something reads what the body keeps after each of its calls.
                Mode::Borrow | Mode::Keep => true,
                Mode::Take => {
                    // Not if another argument also reads it.
                    let mut others = args.clone();
                    others.remove(which);
                    owners[which] = self.takes(builder, value, &others, at);
                    owners[which].is_some()
                }
            };
            let joins = |joins| match joins {
                Joins::Own => {
                    self.joins(builder, value, at) == Some(Joins::Lend) && self.owns(value)
                }
                joins => self.joins(builder, value, at) == Some(joins),
            };
            if !fits || !pass.join.is_none_or(joins) {
                return Ok(false);
            }
        }
        // A join in the body cannot know that two arguments have one owner.
        let mut lent = BTreeSet::new();
        let joined = args.iter().zip(&call.passed);
        for (&value, _) in joined.filter(|(_, pass)| pass.join.is_some()) {
            let mut roots = Vec::new();
            self.roots(builder, value, &mut roots);
            roots.sort_unstable();
            roots.dedup();
            if !roots.into_iter().all(|root| lent.insert(root)) {
                return Ok(false);
            }
        }
        let interface = &*call.interface;
        // What each view would keep alive.
        let mut views = BTreeMap::new();
        for (n, mode) in interface.contract.results.iter().enumerate() {
            let arg = match *mode {
                ResultMode::View(arg) => arg,
                ResultMode::Constant => {
                    views.insert(n, None);
                    continue;
                }
                _ => continue,
            };
            let mut roots = Vec::new();
            self.roots(builder, args[arg], &mut roots);
            let &[root] = &roots[..] else {
                return Ok(false);
            };
            // An update of the owner would have to copy it while a view is live.
            if !self.only_viewed(root, at) {
                return Ok(false);
            }
            views.insert(n, Some(root));
        }

        let metadata = &self.steps[index].metadata;
        let success = builder.block(&interface.results, metadata.clone())?;
        let term = Terminator::TryCall {
            callee: call.callee,
            args: args.clone(),
            success,
            cleanup: None,
            sites: call.sites,
        };
        builder.terminate(*block, term, metadata.clone())?;
        *block = success;
        let returned = builder.params(success)?.to_vec();
        for (n, root) in views {
            self.ownership.lent.insert(returned[n], root);
        }
        let mut placed = vec![false; returned.len()];
        let taken = owners.iter().zip(&call.passed);
        let taken = taken.filter(|(_, pass)| pass.mode == Mode::Take);
        for ((&owner, _), &left) in taken.zip(&interface.left) {
            // An update leaves its result in the place of what it took.
            let Some(owner) = owner else { continue };
            self.collection_owners[owner].1 = match left {
                Left::Result(n) => {
                    placed[n] = true;
                    returned[n]
                }
                Left::Nothing => {
                    let ty = self.collection_owners[owner].0;
                    builder.emit(success, Op::EmptyOwner(ty), metadata.clone())?[0]
                }
            };
        }
        for (n, &value) in returned.iter().enumerate() {
            let owned = matches!(interface.contract.results[n], ResultMode::Allocate { .. });
            if owned && !placed[n] {
                self.collection_owners.push((interface.results[n], value));
            }
        }
        let mut values: Vec<ValueId> = Vec::new();
        for lane in &interface.lanes {
            values.push(match lane {
                Lane::Returned(n) => returned[*n],
                Lane::Nothing(op) => builder.emit(success, op.clone(), metadata.clone())?[0],
            });
        }
        self.define(builder, index + 1, values);
        Ok(true)
    }

    /// How a body that ends here returns its result, and the values to return.
    pub(in crate::composite::scalars::native_ssa) fn interface(
        &self,
        builder: &Builder<'_>,
        passed: &[Pass],
        params: &[ValueId],
        end: usize,
    ) -> Result<(Interface, Vec<ValueId>), Reason> {
        // Joined loops do not make a sequence that nothing reads.
        let values = self.slots[end].as_deref().ok_or(Reason::Unused)?;
        let mut lanes: Vec<Lane> = Vec::new();
        let mut returned: Vec<(ValueId, ResultMode)> = Vec::new();
        for (lane, &value) in values.iter().enumerate() {
            let ty = builder.ty(value);
            let buffer = matches!(ty, Type::Buffer(_));
            // The caller would not know that it gets its own argument back.
            if buffer && (params.contains(&value) || values[..lane].contains(&value)) {
                return Err(Reason::Escapes);
            }
            if buffer && is_empty(builder, value) {
                let (op, _) = builder.definition(value).expect("an empty constant");
                lanes.push(Lane::Nothing(op.clone()));
                continue;
            }
            let mode = if !buffer {
                ResultMode::Scalar
            } else if self.collection_owners.iter().any(|&(_, v)| v == value) {
                crate::native_ssa::rows::OWNED
            } else if joins::constant(builder, value)
                || self.ownership.lent.get(&value) == Some(&None)
            {
                ResultMode::Constant
            } else {
                let mut roots = Vec::new();
                self.roots(builder, value, &mut roots);
                roots.sort_unstable();
                roots.dedup();
                let &[root] = &roots[..] else {
                    return Err(Reason::Escapes);
                };
                let which = params.iter().position(|&param| param == root);
                let which = which.filter(|&which| {
                    passed[which].mode != Mode::Take && can_view(&builder.ty(root), &ty)
                });
                // An update could move the value out of its table.
                if self.access_of(builder, value).is_some() {
                    return Err(Reason::Escapes);
                }
                ResultMode::View(which.ok_or(Reason::Escapes)?)
            };
            lanes.push(Lane::Returned(returned.len()));
            returned.push((value, mode));
        }
        // The caller registers new owners in the order in which the body did.
        let age = |value| self.collection_owners.iter().position(|&(_, v)| v == value);
        let mut order: Vec<_> = (0..returned.len()).collect();
        order.sort_by_key(|&n| age(returned[n].0));
        let place = |n: usize| order.iter().position(|&m| m == n).expect("a permutation");
        for lane in &mut lanes {
            if let Lane::Returned(n) = lane {
                *n = place(*n);
            }
        }
        let taken = passed.iter().filter(|pass| pass.mode == Mode::Take).count();
        let left = self.collection_owners[..taken].iter().map(|&(_, value)| {
            let n = order.iter().position(|&n| returned[n].0 == value);
            n.map_or(Left::Nothing, Left::Result)
        });
        let left = left.collect();
        let returned: Vec<_> = order.iter().map(|&n| returned[n]).collect();
        let modes = passed.iter().map(|pass| match pass.mode {
            Mode::Scalar => Param::Scalar,
            Mode::Take => Param::Take(crate::native_ssa::storage::Owner::Unique),
            Mode::Borrow | Mode::Keep => Param::Read,
        });
        let interface = Interface {
            lanes,
            results: returned.iter().map(|&(v, _)| builder.ty(v)).collect(),
            contract: Contract {
                params: modes.collect(),
                results: returned.iter().map(|&(_, mode)| mode).collect(),
            },
            left,
        };
        Ok((interface, returned.into_iter().map(|(v, _)| v).collect()))
    }
}
