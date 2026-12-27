use super::{check, groups, *};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Deref,
};

/// Read-only evidence for the current module. A transformation must release
/// the borrow, edit the module, and verify again before handing it to consumers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Verified<'a>(&'a Module);

impl Deref for Verified<'_> {
    type Target = Module;

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl<'a> Verified<'a> {
    /// The module, which outlives this handle.
    pub(crate) fn module(self) -> &'a Module {
        self.0
    }

    /// Whether any function body contains a matching operation.
    pub(crate) fn uses(&self, matches: fn(&Op) -> bool) -> bool {
        self.functions
            .iter()
            .filter_map(|function| function.body.as_ref())
            .flat_map(|body| &body.blocks)
            .flat_map(|block| &block.instructions)
            .any(|instruction| matches(&instruction.op))
    }

    /// The C library functions that the module calls, each with the type of
    /// its operands and result and the number of operands.
    pub(crate) fn libm(&self) -> BTreeMap<&'static str, (Type, usize)> {
        let bodies = self.functions.iter().filter_map(|f| f.body.as_ref());
        let calls = bodies.flat_map(|body| {
            let instructions = body.blocks.iter().flat_map(|block| &block.instructions);
            instructions.filter_map(|instruction| {
                let ty = body.value_types[instruction.results.first()?.1];
                let (symbol, args) = instruction.op.libm(ty)?;
                Some((symbol, (ty, args.len())))
            })
        });
        calls.collect()
    }

    /// Materialize a failure site whose entire message is known statically.
    /// Dynamic data is left to the caller for sites without a static message.
    pub(crate) fn static_failure(&self, id: SiteId) -> Option<crate::ExecutionFailure> {
        let site = self.failure_sites.get(id.0)?;
        self.failure_with_message(id, site.message.as_ref()?)
    }

    pub(crate) fn failure_with_message(
        &self,
        id: SiteId,
        message: &str,
    ) -> Option<crate::ExecutionFailure> {
        let site = self.failure_sites.get(id.0)?;
        let mut failure = crate::ExecutionFailure::new(site.class, &site.operation, message);
        if let Some(origin) = site.origin.and_then(|origin| self.origins.get(origin.0)) {
            failure.declaration = origin.operation.clone().map(Box::new);
            failure.call = origin.inlined_at.first().cloned().map(Box::new);
            failure.related = origin.inlined_at.iter().skip(1).cloned().collect();
        }
        if let Some(clauses) = self.clauses.get(&id) {
            let mut related = failure.related.into_vec();
            related.extend(clauses.iter().cloned());
            failure.related = related.into();
        }
        Some(failure)
    }
}

impl Module {
    pub(crate) fn verify(&self) -> Result<Verified<'_>, Error> {
        for (index, site) in self.failure_sites.iter().enumerate() {
            check::origin(self, site.origin, Location::default())?;
            let room = if self.wide_failures { FAILURE_LANES } else { 0 };
            if site.holes() > room {
                return Err(Location::default().error(Problem::WideFailure(SiteId(index))));
            }
        }
        if self.named_sites > self.common_sites || self.common_sites > self.failure_sites.len() {
            let why = "the common sites are not a part of all sites";
            return Err(Location::default().error(Problem::Internal(why)));
        }
        let mut names = BTreeMap::new();
        for (index, function) in self.functions.iter().enumerate() {
            let id = FunctionId(index);
            check::types(
                function
                    .signature
                    .params
                    .iter()
                    .chain(&function.signature.results)
                    .copied(),
                Location::function(id),
            )?;
            if let Some(previous) = names.insert(&function.name, id) {
                return Err(Location::function(id).error(Problem::DuplicateFunction(previous)));
            }
            if let Some(body) = &function.body {
                verify_body(self, id, body)?;
            }
        }
        verify_calls(self)?;
        Ok(Verified(self))
    }
}

fn verify_calls(module: &Module) -> Result<(), Error> {
    let groups = groups::of(module)?;
    // The first member stands for its group.
    let node = |id: usize| match groups[id] {
        Some(group) => module.recursive[group].first().expect("a member").0,
        None => id,
    };
    let mut callers = vec![Vec::new(); module.functions.len()];
    let mut remaining = vec![0; module.functions.len()];
    let mut inside = vec![Vec::new(); module.recursive.len()];
    for (index, function) in module.functions.iter().enumerate() {
        let Some(body) = &function.body else { continue };
        for (block_index, block) in body.blocks.iter().enumerate() {
            let mut add_call = |callee: FunctionId| {
                if let Some(group) = groups[index].filter(|_| groups[index] == groups[callee.0]) {
                    inside[group].push((index, callee.0));
                } else {
                    callers[node(callee.0)].push(node(index));
                    remaining[node(index)] += 1;
                }
            };
            for instruction in &block.instructions {
                if let Op::Call(callee, _) = instruction.op {
                    add_call(callee);
                }
            }
            if let Terminator::TryCall { callee, .. } = block.exit.as_ref().unwrap().term {
                if module.functions[callee.0].body.is_none() {
                    return Err(Location::block(BlockId(FunctionId(index), block_index))
                        .error(Problem::ExternalTryCall(callee)));
                }
                add_call(callee);
            }
        }
        if !module.recursive.is_empty() {
            groups::depths(&groups, FunctionId(index), body)?;
        }
    }
    groups::restarts(module, &groups)?;
    for (group, calls) in module.recursive.iter().zip(&inside) {
        groups::connected(group, calls)?;
    }
    let mut ready: Vec<_> = (0..remaining.len())
        .filter(|&i| node(i) == i && remaining[i] == 0)
        .collect();
    let mut sites = Sites::new(module);
    while let Some(callee) = ready.pop() {
        match groups[callee] {
            None => sites.function(callee)?,
            Some(group) => sites.group(&module.recursive[group])?,
        }
        for &caller in &callers[callee] {
            remaining[caller] -= 1;
            if remaining[caller] == 0 {
                ready.push(caller);
            }
        }
    }
    if let Some(index) = remaining.iter().position(|&count| count != 0) {
        return Err(Location::function(FunctionId(index)).error(Problem::RecursiveCall));
    }
    Ok(())
}

/// Checks that a call which renames failure sites cannot change what a failure
/// says, only where it is.
struct Sites<'a> {
    module: &'a Module,
    /// The least range that holds the sites that each function can return,
    /// other than the common sites.
    returned: Vec<Option<std::ops::Range<usize>>>,
    /// The numbers of lanes that failures at each site have, as a bit set.
    lanes: Vec<u32>,
}

impl<'a> Sites<'a> {
    fn new(module: &'a Module) -> Self {
        let mut lanes = vec![0; module.failure_sites.len()];
        let bodies = module.functions.iter().filter_map(|f| f.body.as_ref());
        for block in bodies.flat_map(|body| &body.blocks) {
            if let Some((site, values)) = block.exit.as_ref().unwrap().term.failure() {
                lanes[site.0] |= 1 << values.len();
            }
        }
        Self {
            module,
            returned: vec![None; module.functions.len()],
            lanes,
        }
    }

    /// Visit the members of a recursive group after every other function that
    /// they call. Each of them can return the sites of all.
    fn group(&mut self, members: &BTreeSet<FunctionId>) -> Result<(), Error> {
        let mut all: Option<std::ops::Range<usize>> = None;
        for id in members {
            // A call within the group renames nothing, and finds no range yet.
            self.function(id.0)?;
            if let Some(own) = self.returned[id.0].take() {
                all = Some(match all {
                    Some(all) => all.start.min(own.start)..all.end.max(own.end),
                    None => own,
                });
            }
        }
        for id in members {
            self.returned[id.0].clone_from(&all);
        }
        Ok(())
    }

    /// Visit a function after every function that it calls.
    fn function(&mut self, index: usize) -> Result<(), Error> {
        let mut all: Option<std::ops::Range<usize>> = None;
        let module = self.module;
        let blocks = module.functions[index].body.iter().flat_map(|b| &b.blocks);
        for (at, block) in blocks.enumerate() {
            let term = &block.exit.as_ref().unwrap().term;
            let found = match term {
                Terminator::TryCall { callee, sites, .. } => match sites {
                    Some(shift) => {
                        let at = Location::block(BlockId(FunctionId(index), at));
                        self.shift(*callee, *shift).map_err(|kind| at.error(kind))?;
                        // A named site is common: nobody renames it again.
                        Some(shift.target()).filter(|to| to.start >= module.common_sites)
                    }
                    None => self.returned[callee.0].clone(),
                },
                term => term
                    .failure()
                    .filter(|(site, _)| site.0 >= module.common_sites)
                    .map(|(site, _)| site.0..site.0 + 1),
            };
            if let Some(found) = found {
                all = Some(match all {
                    Some(all) => all.start.min(found.start)..all.end.max(found.end),
                    None => found,
                });
            }
        }
        self.returned[index] = all;
        Ok(())
    }

    fn shift(&mut self, callee: FunctionId, shift: SiteShift) -> Result<(), Problem> {
        let returned = self.returned[callee.0].clone();
        let can_fail = self.module.functions[callee.0].signature.can_fail;
        if !can_fail || returned != Some(shift.source()) {
            return Err(Problem::ShiftRange(shift.from));
        }
        let (own, common) = (self.module.own_sites(), self.module.common_sites);
        let target = shift.target();
        let named = own <= target.start && target.end <= common;
        if !named && target.start < common {
            return Err(Problem::ShiftRange(shift.to));
        }
        let sites = &self.module.failure_sites;
        for (from, to) in shift.source().zip(shift.target()) {
            let other = sites.get(to).ok_or(Problem::MissingSite(SiteId(to)))?;
            let same = sites[from].same_meaning(other) || sites[from].placed_in(other);
            // A site that no failure names itself gets the lanes of this one.
            if self.lanes[to] == 0 {
                self.lanes[to] = self.lanes[from];
            }
            let lanes = self.lanes[from] == 0 || self.lanes[from] == self.lanes[to];
            if !same || !lanes {
                return Err(Problem::ShiftMeaning(SiteId(from)));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Definition {
    block: usize,
    instruction: Option<usize>,
}

pub(super) fn verify_body(module: &Module, function: FunctionId, body: &Body) -> Result<(), Error> {
    check::types(
        body.value_types.iter().copied(),
        Location::function(function),
    )?;
    let Some(entry) = body.blocks.first() else {
        return Err(Location::function(function).error(Problem::MissingEntry));
    };
    let unchecked_use = |location| check::Check {
        module,
        body,
        location,
        use_value: |_| Ok(()),
    };
    let entry_location = Location::block(BlockId(function, 0));
    unchecked_use(entry_location).definitions(
        "entry parameters",
        &entry.params,
        &module.functions[function.0].signature.params,
    )?;

    let mut definitions = vec![None; body.value_types.len()];
    let mut predecessors = vec![Vec::new(); body.blocks.len()];
    for (index, block) in body.blocks.iter().enumerate() {
        let id = BlockId(function, index);
        let location = Location::block(id);
        check::origin(module, block.metadata.origin, location)?;
        let exit = block
            .exit
            .as_ref()
            .ok_or_else(|| location.error(Problem::MissingTerminator))?;
        check::origin(module, exit.metadata.origin, location)?;
        for edge in exit.term.edges() {
            unchecked_use(location).edge_shape(edge)?;
        }
        for target in exit.term.successors() {
            unchecked_use(location).target(target)?;
            predecessors[target.1].push(index);
        }

        let mut define = |values: &[ValueId], location: Location| -> Result<(), Error> {
            for &value in values {
                unchecked_use(location).declared_type(value)?;
                if definitions[value.1].is_some() {
                    return Err(location.error(Problem::DuplicateValue(value)));
                }
                definitions[value.1] = Some(Definition {
                    block: index,
                    instruction: location.instruction,
                });
            }
            Ok(())
        };
        define(&block.params, location)?;
        for (index, instruction) in block.instructions.iter().enumerate() {
            let at = Location::instruction(id, index);
            check::origin(module, instruction.metadata.origin, at)?;
            define(&instruction.results, at)?;
        }
    }
    if let Some(index) = definitions.iter().position(Option::is_none) {
        return Err(
            Location::function(function).error(Problem::UndefinedValue(ValueId(function, index)))
        );
    }

    let order = reverse_postorder(body, function)?;
    cleanup_blocks(body, function, &predecessors, &order)?;
    let dominance = Dominance::compute(&order, &predecessors);
    let definitions = &definitions;
    let dominance = &dominance;
    for (index, block) in body.blocks.iter().enumerate() {
        let id = BlockId(function, index);
        let checked_use = |location: Location, use_index| check::Check {
            module,
            body,
            location,
            use_value: move |value: ValueId| {
                let definition = definitions[value.1].expect("definitions were checked");
                let valid = if definition.block == index {
                    definition
                        .instruction
                        .is_none_or(|def_index| def_index < use_index)
                } else {
                    dominance.contains(definition.block, index)
                };
                if valid {
                    Ok(())
                } else {
                    Err(location.error(Problem::DoesNotDominate(value)))
                }
            },
        };

        for (index, instruction) in block.instructions.iter().enumerate() {
            let check = checked_use(Location::instruction(id, index), index);
            let types = check.operation(&instruction.op)?;
            check.definitions("instruction results", &instruction.results, &types)?;
        }
        let exit = block.exit.as_ref().expect("terminators were checked");
        checked_use(Location::block(id), block.instructions.len()).terminator(&exit.term)?;
    }
    Ok(())
}

/// Cleanup runs between recording a failure and returning it. It may only call
/// helpers without results, and nothing but a failure may enter it. It always
/// ends, in `Resume`.
fn cleanup_blocks(
    body: &Body,
    function: FunctionId,
    predecessors: &[Vec<usize>],
    order: &[usize],
) -> Result<(), Error> {
    // In reverse postorder, only the edges of a loop lead back.
    let mut rank = vec![0; order.len()];
    for (at, &block) in order.iter().enumerate() {
        rank[block] = at;
    }
    let term = |block: usize| &body.blocks[block].exit.as_ref().expect("checked exit").term;
    // Where a failure leaves a block. The other way out of a call is success.
    let entered = |block: usize| match term(block) {
        Terminator::Unwind { cleanup, .. } => Some(cleanup.target.1),
        Terminator::TryCall { cleanup, .. } => cleanup.as_ref().map(|edge| edge.target.1),
        _ => None,
    };
    let succeeds = |from: usize, to: usize| matches!(term(from), Terminator::TryCall { success, .. } if success.1 == to);
    let mut cleanup = vec![false; body.blocks.len()];
    let mut ready = Vec::new();
    for target in (0..body.blocks.len()).filter_map(entered) {
        if !std::mem::replace(&mut cleanup[target], true) {
            ready.push(target);
        }
    }
    while let Some(block) = ready.pop() {
        for target in term(block).successors() {
            if !std::mem::replace(&mut cleanup[target.1], true) {
                ready.push(target.1);
            }
        }
    }
    for (index, block) in body.blocks.iter().enumerate() {
        let valid = if cleanup[index] {
            let ends = match term(index) {
                Terminator::Jump(next) => rank[next.target.1] > rank[index],
                Terminator::Resume => true,
                _ => false,
            };
            ends && block.params.is_empty()
                && block.instructions.iter().all(|instruction| {
                    matches!(instruction.op, Op::Call(..)) && instruction.results.is_empty()
                })
                && predecessors[index].iter().all(|&from| {
                    cleanup[from] || entered(from) == Some(index) && !succeeds(from, index)
                })
        } else {
            !matches!(term(index), Terminator::Resume)
        };
        if !valid {
            return Err(Location::block(BlockId(function, index)).error(Problem::InvalidCleanup));
        }
    }
    Ok(())
}

pub(super) fn reverse_postorder(body: &Body, function: FunctionId) -> Result<Vec<usize>, Error> {
    let order = reached(body);
    if order.len() < body.blocks.len() {
        let index = (0..body.blocks.len()).find(|index| !order.contains(index));
        let block = BlockId(function, index.expect("a block outside the order"));
        return Err(Location::block(block).error(Problem::Unreachable));
    }
    Ok(order)
}

/// The blocks that the entry leads to, in reverse postorder.
pub(super) fn reached(body: &Body) -> Vec<usize> {
    let mut visited = vec![false; body.blocks.len()];
    let mut order = Vec::with_capacity(visited.len());
    let mut stack = vec![(0, false)];
    while let Some((block, visited_children)) = stack.pop() {
        if visited_children {
            order.push(block);
        } else if !visited[block] {
            visited[block] = true;
            stack.push((block, true));
            let exit = body.blocks[block]
                .exit
                .as_ref()
                .expect("terminators were checked");
            stack.extend(exit.term.successors().rev().map(|id| (id.1, false)));
        }
    }
    order.reverse();
    order
}

pub(super) struct Dominance {
    enter: Vec<usize>,
    leave: Vec<usize>,
}

impl Dominance {
    pub(super) fn compute(order: &[usize], predecessors: &[Vec<usize>]) -> Self {
        let count = order.len();
        let mut rank = vec![0; count];
        for (index, &block) in order.iter().enumerate() {
            rank[block] = index;
        }
        let entry = order[0];
        let parent = immediate_dominators(order, predecessors, &rank, true)
            .or_else(|| immediate_dominators(order, predecessors, &rank, false))
            .expect("iteration without shortcuts converges");

        let mut children = vec![Vec::new(); count];
        for (block, parent) in parent.into_iter().enumerate() {
            if block != entry {
                children[parent.expect("every reachable block has a dominator")].push(block);
            }
        }
        // Subtree intervals give constant-time dominance queries.
        let mut enter = vec![0; count];
        let mut leave = vec![0; count];
        let mut clock = 0;
        let mut stack = vec![(entry, false)];
        while let Some((block, visited_children)) = stack.pop() {
            if visited_children {
                leave[block] = clock;
            } else {
                enter[block] = clock;
                clock += 1;
                stack.push((block, true));
                stack.extend(children[block].iter().rev().map(|&child| (child, false)));
            }
        }
        Self { enter, leave }
    }

    pub(super) fn contains(&self, dominator: usize, block: usize) -> bool {
        (self.enter[dominator]..self.leave[dominator]).contains(&self.enter[block])
    }
}

/// Iterate immediate dominators in reverse postorder. Unlike sets of dominators
/// at each block this uses linear space, even for deep CFGs.
///
/// Thousands of failures can enter one cleanup block, so walking up the tree
/// from each would be quadratic. `Tree` skips ahead instead. Its shortcuts hold
/// only while parents are final, as they are after one pass over a reducible
/// CFG. If a second pass changes anything, return None to start over without.
fn immediate_dominators(
    order: &[usize],
    predecessors: &[Vec<usize>],
    rank: &[usize],
    shortcuts: bool,
) -> Option<Vec<Option<usize>>> {
    let count = order.len();
    let entry = order[0];
    let mut tree = Tree {
        rank,
        parent: vec![None; count],
        skip: vec![entry; count],
        depth: vec![0; count],
    };
    tree.parent[entry] = Some(entry);
    for pass in 0.. {
        let mut changed = false;
        for &block in &order[1..] {
            let idom = predecessors[block]
                .iter()
                .copied()
                .filter(|&pred| tree.parent[pred].is_some())
                .reduce(|a, b| tree.intersect(a, b))
                .expect("a reachable block has an earlier predecessor");
            if tree.parent[block] != Some(idom) {
                if shortcuts && pass > 0 {
                    return None;
                }
                tree.attach(block, idom, shortcuts);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Some(tree.parent)
}

/// A dominator tree in which each block also links to a distant ancestor, so
/// that a search upward takes logarithmic steps.
struct Tree<'a> {
    rank: &'a [usize],
    parent: Vec<Option<usize>>,
    skip: Vec<usize>,
    depth: Vec<usize>,
}

impl Tree<'_> {
    fn attach(&mut self, block: usize, parent: usize, shortcuts: bool) {
        self.parent[block] = Some(parent);
        let (near, far) = (self.skip[parent], self.skip[self.skip[parent]]);
        let equal = self.depth[parent] - self.depth[near] == self.depth[near] - self.depth[far];
        self.skip[block] = if shortcuts && equal { far } else { parent };
        self.depth[block] = self.depth[parent] + 1;
    }

    /// The nearest common ancestor. An ancestor always ranks lower, so a skip
    /// that stays at or above the other side's rank cannot pass it.
    fn intersect(&self, mut a: usize, mut b: usize) -> usize {
        while a != b {
            if self.rank[a] < self.rank[b] {
                std::mem::swap(&mut a, &mut b);
            }
            let skip = self.skip[a];
            a = if self.rank[skip] >= self.rank[b] {
                skip
            } else {
                self.parent[a].expect("predecessor with a computed dominator")
            };
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compare with the definition: `a` dominates `b` if removing `a` leaves
    /// `b` unreachable. Random graphs include irreducible ones.
    #[test]
    fn dominators_match_their_definition() {
        let mut seed = 1_u64;
        let mut next = |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % bound
        };
        let mut irreducible = 0;
        for _ in 0..400 {
            let count = 2 + next(24);
            let mut successors = vec![Vec::new(); count];
            for block in 1..count {
                successors[next(block)].push(block);
            }
            for _ in 0..next(count) {
                successors[next(count)].push(1 + next(count - 1));
            }
            let reach = |without: Option<usize>| {
                let mut seen = vec![false; count];
                let mut ready: Vec<_> = (without != Some(0)).then_some(0).into_iter().collect();
                while let Some(block) = ready.pop() {
                    if !std::mem::replace(&mut seen[block], true) {
                        let next = successors[block].iter().copied();
                        ready.extend(next.filter(|&to| Some(to) != without));
                    }
                }
                seen
            };
            let mut order = Vec::new();
            let mut seen = vec![false; count];
            let mut stack = vec![(0, false)];
            while let Some((block, done)) = stack.pop() {
                if done {
                    order.push(block);
                } else if !std::mem::replace(&mut seen[block], true) {
                    stack.push((block, true));
                    stack.extend(successors[block].iter().map(|&to| (to, false)));
                }
            }
            order.reverse();
            let mut predecessors = vec![Vec::new(); count];
            for (block, next) in successors.iter().enumerate() {
                next.iter().for_each(|&to| predecessors[to].push(block));
            }
            let mut rank = vec![0; count];
            for (at, &block) in order.iter().enumerate() {
                rank[block] = at;
            }
            let fast = immediate_dominators(&order, &predecessors, &rank, true);
            irreducible += usize::from(fast.is_none());
            let dominance = Dominance::compute(&order, &predecessors);
            for a in 0..count {
                let reached = reach(Some(a));
                for (b, reached) in reached.into_iter().enumerate() {
                    assert_eq!(
                        dominance.contains(a, b),
                        a == b || !reached,
                        "{successors:?}"
                    );
                }
            }
        }
        assert!(irreducible > 0, "the fallback was never needed");
    }
}
