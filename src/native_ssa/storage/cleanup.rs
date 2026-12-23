//! Insert infallible owner releases into typed SSA before code generation.

use super::*;
use std::collections::{BTreeSet, VecDeque};

/// Owner scopes that end before a nonterminal block's terminator. Split an
/// edge first when only one successor leaves the scope. All remaining owners
/// (except transferred return values) end automatically at Return and Fail.
pub(crate) type ScopeEnds = BTreeMap<BlockId, Vec<ValueId>>;

/// The most blocks one function may have. Every call is expanded in place, and
/// Cranelift's time grows with the square of the count: 1.7 to 4 s at 90,000
/// blocks, 17 s at 190,000 and 69 s at 380,000 (release build, bn-2f6o).
const MAX_BLOCKS: usize = 200_000;
/// The most owners that failures may find live, summed over all failures.
/// Verification and register allocation follow them, at about half a second
/// for each million: 1.3 s at 3 million, 5.7 s at 12 and 26 s at 48.
const MAX_LIVE_AT_FAILURES: usize = 20_000_000;

pub(crate) const TOO_MANY_LIVE: &str = "this program is too large for the native backends: it keeps too many collections and strings alive at once in one function. Building them inside smaller functions helps. The default backend has no such limit";

/// Why a function is too large to build, before any time is spent on it.
pub(crate) fn too_large(blocks: usize) -> Option<String> {
    (blocks > MAX_BLOCKS).then(|| {
        format!(
            "this program is too large for the native backends: it needs {blocks} blocks in one function, and the limit is {MAX_BLOCKS}. Every call is expanded in place, so calling large functions from fewer places helps. The default backend has no such limit"
        )
    })
}

#[derive(Debug)]
pub(crate) enum LowerError {
    Structure(Error),
    Storage(StorageError),
}

impl std::fmt::Display for LowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Structure(error) => error.fmt(f),
            Self::Storage(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LowerError {}

/// Each admitted release helper takes one full buffer and returns no values.
/// Its contract selects the element type and owner class it destroys.
/// The source has valid SSA, but may still contain open cleanup obligations.
pub(crate) fn insert(
    module: Verified<'_>,
    contracts: &Contracts,
    releases: &[FunctionId],
    ends: &ScopeEnds,
) -> Result<Module, LowerError> {
    let invalid =
        |at, reason| LowerError::Storage(error(at, StorageProblem::InvalidContract(reason)));
    let resolved = resolve(module, contracts).map_err(LowerError::Storage)?;
    for &id in releases {
        let at = Location::function(id);
        let Some(f) = module.functions.get(id.0) else {
            return Err(invalid(at, "unknown cleanup helper"));
        };
        if !matches!(
            resolved[id.0].map(|c| c.params.as_slice()),
            Some([Param::Release(_)])
        ) || !f.signature.results.is_empty()
        {
            return Err(invalid(
                at,
                "cleanup helper must consume one owner and return no values",
            ));
        }
    }
    for (&id, roots) in ends {
        let at = Location::block(id);
        let block = module
            .functions
            .get(id.0.0)
            .and_then(|f| f.body.as_ref())
            .and_then(|body| body.blocks.get(id.1))
            .ok_or_else(|| invalid(at, "unknown cleanup block"))?;
        if terminal(&block.exit.as_ref().unwrap().term) {
            return Err(invalid(at, "terminal cleanup is inferred"));
        }
        if roots.iter().any(|v| v.0 != id.0)
            || roots.iter().collect::<BTreeSet<_>>().len() != roots.len()
        {
            return Err(invalid(at, "scope ends must name distinct local owners"));
        }
    }

    let mut schedule = Schedule {
        module,
        contracts,
        releases,
        ends,
        calls: BTreeMap::new(),
        chains: BTreeMap::new(),
        live: 0,
        unwinds: BTreeMap::new(),
    };
    for (index, function) in module.functions.iter().enumerate() {
        if let Some(body) = &function.body {
            flow::walk(FunctionId(index), body, &resolved, Some(&mut schedule))
                .map_err(LowerError::Storage)?;
            schedule.number(FunctionId(index), body);
        }
    }
    let mut lowered = (*module).clone();
    for (block, calls) in schedule.calls {
        let body = lowered.functions[block.0.0].body.as_mut().unwrap();
        let block = &mut body.blocks[block.1];
        let origin = block.exit.as_ref().unwrap().metadata.origin;
        block
            .instructions
            .extend(calls.into_iter().map(|(value, helper)| {
                let reason = Some("release at scope exit".into());
                release(value, helper, Metadata { origin, reason })
            }));
    }
    let metadata = || Metadata {
        origin: None,
        reason: Some("release at failure".into()),
    };
    let mut chain_blocks = BTreeMap::new();
    for (&function, chain) in &schedule.chains {
        let blocks = &mut lowered.functions[function.0].body.as_mut().unwrap().blocks;
        let first = blocks.len();
        chain_blocks.insert(function, first);
        let mut push = |instructions, term| {
            blocks.push(Block {
                params: Vec::new(),
                instructions,
                exit: Some(Exit {
                    term,
                    metadata: metadata(),
                }),
                metadata: metadata(),
            });
        };
        push(Vec::new(), Terminator::Resume);
        for &(older, value, helper) in &chain.links {
            let next = Edge::new(BlockId(function, first + older), []);
            push(
                vec![release(value, helper, metadata())],
                Terminator::Jump(next),
            );
        }
    }
    for (block, link) in schedule.unwinds {
        let body = lowered.functions[block.0.0].body.as_mut().unwrap();
        let term = &mut body.blocks[block.1].exit.as_mut().unwrap().term;
        let entry = Edge::new(BlockId(block.0, chain_blocks[&block.0] + link), []);
        if let Terminator::TryCall { cleanup, .. } = term {
            *cleanup = Some(entry);
            continue;
        }
        let (site, lanes) = term.failure().expect("a scheduled failure");
        *term = Terminator::Unwind {
            site,
            lanes: lanes.to_vec(),
            cleanup: entry,
        };
    }
    lowered
        .verify()
        .map_err(LowerError::Structure)?
        .verify_storage(contracts)
        .map_err(LowerError::Storage)?;
    Ok(lowered)
}

/// Whether no owner outlives this terminator.
pub(super) fn terminal(term: &Terminator) -> bool {
    matches!(
        term,
        Terminator::Return(_)
            | Terminator::Fail { .. }
            | Terminator::FailLanes { .. }
            | Terminator::Resume
    )
}

fn release(value: ValueId, helper: FunctionId, metadata: Metadata) -> Instruction {
    Instruction {
        op: Op::Call(helper, vec![value]),
        results: Vec::new(),
        metadata,
    }
}

/// The cleanup that the failures of one function share. Link zero releases
/// nothing; every other link releases one owner and continues with the owners
/// acquired before it.
#[derive(Default)]
struct Chain {
    /// The older link, the owner and its release helper, from link one.
    links: Vec<(usize, ValueId, FunctionId)>,
    index: BTreeMap<(usize, ValueId), usize>,
}

pub(super) struct Schedule<'a> {
    module: Verified<'a>,
    contracts: &'a Contracts,
    releases: &'a [FunctionId],
    ends: &'a ScopeEnds,
    calls: BTreeMap<BlockId, Vec<(ValueId, FunctionId)>>,
    chains: BTreeMap<FunctionId, Chain>,
    /// Owners live at the failures seen so far.
    live: usize,
    /// The link at which each failure block, and each call that may fail,
    /// enters its function's chain.
    unwinds: BTreeMap<BlockId, usize>,
}

impl Schedule<'_> {
    pub(super) fn end_block(
        &mut self,
        at: Location,
        owners: &BTreeMap<ValueId, Owner>,
        order: &[ValueId],
        terminator: &Terminator,
    ) -> Result<(), StorageError> {
        let id = at.block.unwrap();
        let explicit = self.ends.get(&id).map(Vec::as_slice).unwrap_or_default();
        for &value in explicit {
            if !owners.contains_key(&value) {
                return Err(error(at, StorageProblem::NotOwner(value)));
            }
        }
        if terminator.failure().is_some() && terminal(terminator) {
            return self.fail(at, owners, order);
        }
        let all = terminal(terminator);
        let mut calls = Vec::new();
        for &value in order.iter().rev().filter(|v| all || explicit.contains(v)) {
            calls.push((value, self.helper(at, value, owners[&value])?));
        }
        if !calls.is_empty() {
            self.calls.insert(id, calls);
        }
        Ok(())
    }

    /// Release these owners if this block fails, or if its call does.
    pub(super) fn fail(
        &mut self,
        at: Location,
        owners: &BTreeMap<ValueId, Owner>,
        order: &[ValueId],
    ) -> Result<(), StorageError> {
        let id = at.block.unwrap();
        // Every path into a block has the same owners in the same order, so
        // another visit would find the same link.
        if order.is_empty() || self.unwinds.contains_key(&id) {
            return Ok(());
        }
        self.live += order.len();
        if self.live > MAX_LIVE_AT_FAILURES {
            return Err(error(at, StorageProblem::TooManyLiveOwners));
        }
        let mut link = 0;
        let mut chain = self.chains.remove(&id.0).unwrap_or_default();
        for &value in order {
            link = match chain.index.get(&(link, value)) {
                Some(&next) => next,
                None => {
                    let helper = self.helper(at, value, owners[&value])?;
                    chain.links.push((link, value, helper));
                    chain.index.insert((link, value), chain.links.len());
                    chain.links.len()
                }
            };
        }
        self.chains.insert(id.0, chain);
        self.unwinds.insert(id, link);
        Ok(())
    }

    /// Number the links of a function by the first failure that needs them,
    /// breadth first from the entry, so that the code does not depend on the
    /// order in which blocks were visited.
    fn number(&mut self, function: FunctionId, body: &Body) {
        let Some(chain) = self.chains.get_mut(&function) else {
            return;
        };
        let mut numbers = vec![0; chain.links.len() + 1];
        let mut links = Vec::with_capacity(chain.links.len());
        let mut seen = vec![false; body.blocks.len()];
        seen[0] = true;
        let mut blocks = VecDeque::from([0]);
        while let Some(index) = blocks.pop_front() {
            if let Some(entry) = self.unwinds.get_mut(&BlockId(function, index)) {
                let mut fresh = Vec::new();
                let mut link = *entry;
                while link != 0 && numbers[link] == 0 {
                    fresh.push(link);
                    link = chain.links[link - 1].0;
                }
                for link in fresh.into_iter().rev() {
                    let (older, value, helper) = chain.links[link - 1];
                    links.push((numbers[older], value, helper));
                    numbers[link] = links.len();
                }
                *entry = numbers[*entry];
            }
            let term = &body.blocks[index].exit.as_ref().unwrap().term;
            for target in term.successors() {
                if !std::mem::replace(&mut seen[target.1], true) {
                    blocks.push_back(target.1);
                }
            }
        }
        chain.links = links;
    }

    /// The one admitted helper that releases this owner.
    fn helper(
        &self,
        at: Location,
        value: ValueId,
        owner: Owner,
    ) -> Result<FunctionId, StorageError> {
        let body = self.module.functions[value.0.0].body.as_ref().unwrap();
        let ty = body.value_types[value.1];
        let mut matching = self.releases.iter().copied().filter(|helper| {
            self.module.functions[helper.0].signature.params == [ty]
                && self.contracts[helper].params == [Param::Release(owner)]
        });
        let helper = matching
            .next()
            .ok_or_else(|| error(at, StorageProblem::MissingRelease(value)))?;
        if matching.next().is_some() {
            return Err(error(
                at,
                StorageProblem::InvalidContract("ambiguous release helper"),
            ));
        }
        Ok(helper)
    }

    pub(super) fn released(&self, block: BlockId) -> impl Iterator<Item = ValueId> + '_ {
        self.calls
            .get(&block)
            .into_iter()
            .flatten()
            .map(|&(value, _)| value)
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;
