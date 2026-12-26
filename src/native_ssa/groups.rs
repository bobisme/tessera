//! Functions that call themselves or each other (bn-592ew).
//!
//! A module lists its recursive groups. Every other call cycle is refused. The
//! last parameter of a member is its depth. These rules bound it, whatever the
//! lowering meant to do:
//!
//! - A call from a function of no group passes the constant 0.
//! - A call from a member, to its own group or to another one, passes the depth
//!   of the caller plus 1, where a branch has shown that depth to be less than
//!   [`LAST`].
//! - A function of no group that a member reaches, directly or through others,
//!   calls no member. It has no depth that it could pass on, and at 0 the count
//!   would start again.
//! - Nothing else calls a member. The launcher passes words that nobody has
//!   checked, so an entry is never one ([`Module::is_recursive`]).
//!
//! So the depth is between 0 and [`LAST`], and each call from a member raises
//! it. No more than [`LAST`] + 1 calls of members are open, and calls end.
use super::{
    storage::{Contract, Contracts, ResultMode},
    verify, *,
};
use std::collections::{BTreeMap, BTreeSet};

/// The greatest depth. The interpreter counts the first call as 1.
pub(crate) const LAST: i64 = crate::composite::scalars::recursion::MAX_DEPTH as i64 - 1;

impl Module {
    /// Whether a function belongs to a recursive group.
    pub(crate) fn is_recursive(&self, id: FunctionId) -> bool {
        self.recursive.iter().any(|group| group.contains(&id))
    }
}

impl Verified<'_> {
    /// Check the functions that the launcher calls, which can pass any words.
    pub(crate) fn openings(
        &self,
        functions: impl IntoIterator<Item = FunctionId>,
    ) -> Result<(), Error> {
        for id in functions {
            if self.is_recursive(id) {
                let why = "the launcher calls no recursive function";
                return Err(Location::function(id).error(Problem::RecursiveDepth(why)));
            }
        }
        Ok(())
    }
}

/// The operation of a failure at the greatest depth or without a stack, and what
/// only the first of them says.
pub(crate) const DEPTH_CHECK: &str = "call_depth";
pub(crate) const TOO_DEEP: &str = " calls itself more than ";

/// Moves a call from outside to the stack for recursion. Both backends pass it
/// the address of the callee before the three words of every call.
pub(crate) const ENTER: &str = "nc_recursion_enter_v1";

/// Runtime functions about that stack.
#[derive(Clone, Copy)]
pub(crate) enum Helper {
    /// Make it. Returns whether the system refused.
    Ready,
    /// Whether too little is left for one more call.
    Room,
}

impl Helper {
    fn spec(self) -> (&'static str, Signature) {
        let name = match self {
            Self::Ready => "nc_recursion_ready_v1",
            Self::Room => "nc_recursion_room_v1",
        };
        let signature = Signature {
            params: vec![],
            results: vec![Type::BOOL],
            effects: [Effect::Host].into(),
            can_fail: false,
        };
        (name, signature)
    }

    pub(crate) fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, Error> {
        let (name, signature) = self.spec();
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            return Ok(FunctionId(index));
        }
        let id = module.declare(name, signature)?;
        let contract = Contract {
            params: vec![],
            results: vec![ResultMode::Scalar],
        };
        contracts.insert(id, contract);
        Ok(id)
    }
}

/// Whether a program needs the stack for recursion.
pub(crate) fn uses_stack(module: Verified<'_>) -> bool {
    !module.recursive.is_empty() || !admitted(module).is_empty()
}

pub(crate) fn admitted<'a>(module: Verified<'a>) -> Vec<(&'a str, &'a Signature)> {
    let known = [Helper::Ready, Helper::Room].map(Helper::spec);
    let functions = module.module().functions.iter();
    let found = functions.filter(|f| {
        let same =
            |(name, signature): &(&str, Signature)| f.name == *name && f.signature == *signature;
        f.body.is_none() && known.iter().any(same)
    });
    found.map(|f| (f.name.as_str(), &f.signature)).collect()
}

/// The group of each function.
pub(super) fn of(module: &Module) -> Result<Vec<Option<usize>>, Error> {
    let mut groups = vec![None; module.functions.len()];
    for (index, group) in module.recursive.iter().enumerate() {
        if group.is_empty() {
            return Err(Location::default().error(Problem::RecursiveGroup("it has no members")));
        }
        for &id in group {
            let at = Location::function(id);
            let Some(function) = module.functions.get(id.0) else {
                return Err(at.error(Problem::MissingFunction(id)));
            };
            let refuse = |why| Err(at.error(Problem::RecursiveGroup(why)));
            if groups[id.0].replace(index).is_some() {
                return refuse("a function belongs to two of them");
            }
            if function.body.is_none() {
                return refuse("a member has no body");
            }
            if function.signature.params.last() != Some(&Type::I64) {
                return refuse("the last parameter of a member is its depth");
            }
            if !function.signature.can_fail {
                return refuse("a member can fail at the greatest depth");
            }
        }
    }
    Ok(groups)
}

/// Divide the groups again into the functions that do call each other. A constant
/// condition can leave out a call. Returns a function that belongs to no group
/// any more but still passes a depth to one, which only a member may do.
pub(crate) fn settle(module: &mut Module) -> Option<FunctionId> {
    let groups = std::mem::take(&mut module.recursive);
    let called = |id: FunctionId| {
        let body = module.functions[id.0].body.as_ref();
        let exits = body.into_iter().flat_map(|body| &body.blocks);
        exits.filter_map(|block| match block.exit.as_ref()?.term {
            Terminator::TryCall { callee, .. } => Some(callee),
            _ => None,
        })
    };
    let mut found: Vec<BTreeSet<FunctionId>> = Vec::new();
    for group in &groups {
        let calls: Vec<Vec<_>> = group
            .iter()
            .map(|&id| called(id).filter(|callee| group.contains(callee)).collect())
            .collect();
        let calls: BTreeMap<_, Vec<_>> = group.iter().copied().zip(calls).collect();
        let reach = |id: FunctionId| {
            let (mut reached, mut work) = (BTreeSet::new(), vec![id]);
            while let Some(id) = work.pop() {
                work.extend(calls[&id].iter().filter(|&&callee| reached.insert(callee)));
            }
            reached
        };
        let reached: BTreeMap<_, _> = group.iter().map(|&id| (id, reach(id))).collect();
        for (id, own) in &reached {
            if own.contains(id) && !found.iter().any(|group| group.contains(id)) {
                let back = |other: &&FunctionId| reached[other].contains(id);
                found.push(own.iter().filter(back).copied().collect());
            }
        }
    }
    let member = |id: &FunctionId| found.iter().any(|group| group.contains(id));
    let mut left = groups.iter().flatten().filter(|id| !member(id)).copied();
    let stray = left.find(|&id| called(id).any(|callee| member(&callee)));
    module.recursive = found;
    stray
}

/// Whether every member reaches every other one, given the calls within groups.
pub(super) fn connected(
    group: &BTreeSet<FunctionId>,
    calls: &[(usize, usize)],
) -> Result<(), Error> {
    let first = *group.first().expect("members were checked");
    for forward in [true, false] {
        let mut found = BTreeSet::new();
        let mut work = vec![first.0];
        while let Some(at) = work.pop() {
            for &(from, to) in calls {
                let (from, to) = if forward { (from, to) } else { (to, from) };
                if from == at && found.insert(to) {
                    work.push(to);
                }
            }
        }
        // Also for a group of one, which has to call itself.
        if let Some(id) = group.iter().find(|id| !found.contains(&id.0)) {
            let why = "its members do not all call each other";
            return Err(Location::function(*id).error(Problem::RecursiveGroup(why)));
        }
    }
    Ok(())
}

/// Refuse a function of no group that a member reaches and that calls a member.
pub(super) fn restarts(module: &Module, groups: &[Option<usize>]) -> Result<(), Error> {
    let mut work: Vec<_> = module.recursive.iter().flatten().copied().collect();
    let mut reached = BTreeSet::new();
    while let Some(id) = work.pop() {
        let body = module.functions[id.0].body.as_ref();
        for block in body.iter().flat_map(|body| &body.blocks) {
            let direct = block
                .instructions
                .iter()
                .filter_map(|instruction| match instruction.op {
                    Op::Call(callee, _) => Some(callee),
                    _ => None,
                });
            let last = match block.exit.as_ref().expect("a checked exit").term {
                Terminator::TryCall { callee, .. } => Some(callee),
                _ => None,
            };
            for callee in direct.chain(last) {
                if groups[callee.0].is_none() {
                    // Every member is a start of its own.
                    if reached.insert(callee) {
                        work.push(callee);
                    }
                } else if groups[id.0].is_none() {
                    let why = "a function that a member reaches starts no other recursion";
                    return Err(Location::function(id).error(Problem::RecursiveDepth(why)));
                }
            }
        }
    }
    Ok(())
}

/// Check the depth that each call of a member passes.
pub(super) fn depths(
    groups: &[Option<usize>],
    caller: FunctionId,
    body: &Body,
) -> Result<(), Error> {
    let called = |block: &Block| match &block.exit.as_ref().expect("a checked exit").term {
        Terminator::TryCall {
            callee,
            args,
            sites,
            ..
        } if groups[callee.0].is_some() => Some((args.clone(), sites.is_some())),
        _ => None,
    };
    let mut facts = None;
    for (index, block) in body.blocks.iter().enumerate() {
        let id = BlockId(caller, index);
        for (at, instruction) in block.instructions.iter().enumerate() {
            if let Op::Call(callee, _) = instruction.op
                && groups[callee.0].is_some()
            {
                // `Call` has no edge for the failure at the greatest depth.
                return Err(Location::instruction(id, at).error(Problem::FallibleCall(callee)));
            }
        }
        let Some((args, renames)) = called(block) else {
            continue;
        };
        let refuse = |why| Err(Location::block(id).error(Problem::RecursiveDepth(why)));
        let passed = *args.last().expect("a member has a depth");
        let facts = facts.get_or_insert_with(|| Facts::new(body, caller));
        if groups[caller.0].is_none() {
            if facts.constant(passed) != Some(0) {
                return refuse("a call from outside passes the depth 0");
            }
            continue;
        }
        if renames {
            return refuse("a call from inside renames no failure sites");
        }
        let own = *body.blocks[0].params.last().expect("a member has a depth");
        let deeper = matches!(facts.definition(passed), Some(&Op::WrapAdd(depth, one))
            if depth == own && facts.constant(one) == Some(1));
        if !deeper {
            return refuse("a call from inside passes its own depth plus 1");
        }
        if !facts.below(own, index) {
            return refuse("a call from inside follows a check of its own depth");
        }
    }
    Ok(())
}

struct Facts<'a> {
    body: &'a Body,
    definitions: Vec<Option<&'a Op>>,
    predecessors: Vec<Vec<usize>>,
    dominance: verify::Dominance,
}

impl<'a> Facts<'a> {
    fn new(body: &'a Body, function: FunctionId) -> Self {
        let mut definitions = vec![None; body.value_types.len()];
        let mut predecessors = vec![Vec::new(); body.blocks.len()];
        for (index, block) in body.blocks.iter().enumerate() {
            for instruction in &block.instructions {
                for result in &instruction.results {
                    definitions[result.1] = Some(&instruction.op);
                }
            }
            let term = &block.exit.as_ref().expect("a checked exit").term;
            for target in term.successors() {
                predecessors[target.1].push(index);
            }
        }
        let order = verify::reverse_postorder(body, function).expect("a checked body");
        let dominance = verify::Dominance::compute(&order, &predecessors);
        Self {
            body,
            definitions,
            predecessors,
            dominance,
        }
    }

    fn definition(&self, value: ValueId) -> Option<&'a Op> {
        self.definitions[value.1]
    }

    fn constant(&self, value: ValueId) -> Option<i64> {
        match self.definition(value) {
            Some(&Op::Const(Constant::I64(value))) => Some(value),
            _ => None,
        }
    }

    /// Whether only the true edge of `depth < LAST` leads to a block.
    fn below(&self, depth: ValueId, block: usize) -> bool {
        self.body.blocks.iter().enumerate().any(|(from, one)| {
            let term = &one.exit.as_ref().expect("a checked exit").term;
            let Terminator::Branch(cond, yes, _) = term else {
                return false;
            };
            let checked = matches!(self.definition(*cond), Some(&Op::Compare(Compare::Lt, a, b))
                if a == depth && self.constant(b) == Some(LAST));
            // If both edges have the same target, it has two predecessors.
            checked
                && self.predecessors[yes.target.1] == [from]
                && self.dominance.contains(yes.target.1, block)
        })
    }
}

#[cfg(test)]
mod tests;
