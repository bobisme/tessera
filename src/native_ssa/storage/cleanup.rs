//! Insert infallible owner releases into typed SSA before code generation.

use super::*;
use std::collections::BTreeSet;

/// Owner scopes that end before a nonterminal block's terminator. Split an
/// edge first when only one successor leaves the scope. All remaining owners
/// (except transferred return values) end automatically at Return and Fail.
pub(crate) type ScopeEnds = BTreeMap<BlockId, Vec<ValueId>>;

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
        if matches!(
            block.exit.as_ref().unwrap().term,
            Terminator::Return(_) | Terminator::Fail { .. } | Terminator::FailPair { .. }
        ) {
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
    };
    for (index, function) in module.functions.iter().enumerate() {
        if let Some(body) = &function.body {
            flow::walk(FunctionId(index), body, &resolved, Some(&mut schedule))
                .map_err(LowerError::Storage)?;
        }
    }
    let mut lowered = (*module).clone();
    for (block, calls) in schedule.calls {
        let body = lowered.functions[block.0.0].body.as_mut().unwrap();
        let block = &mut body.blocks[block.1];
        let origin = block.exit.as_ref().unwrap().metadata.origin;
        block
            .instructions
            .extend(calls.into_iter().map(|(value, helper)| Instruction {
                op: Op::Call(helper, vec![value]),
                results: Vec::new(),
                metadata: Metadata {
                    origin,
                    reason: Some("release at scope exit".into()),
                },
            }));
    }
    lowered
        .verify()
        .map_err(LowerError::Structure)?
        .verify_storage(contracts)
        .map_err(LowerError::Storage)?;
    Ok(lowered)
}

pub(super) struct Schedule<'a> {
    module: Verified<'a>,
    contracts: &'a Contracts,
    releases: &'a [FunctionId],
    ends: &'a ScopeEnds,
    calls: BTreeMap<BlockId, Vec<(ValueId, FunctionId)>>,
}

impl Schedule<'_> {
    pub(super) fn end_block(
        &mut self,
        at: Location,
        owners: &BTreeMap<ValueId, Owner>,
        order: &[ValueId],
        terminal: bool,
    ) -> Result<(), StorageError> {
        let id = at.block.unwrap();
        let explicit = self.ends.get(&id).map(Vec::as_slice).unwrap_or_default();
        for &value in explicit {
            if !owners.contains_key(&value) {
                return Err(error(at, StorageProblem::NotOwner(value)));
            }
        }
        let function = &self.module.functions[id.0.0];
        let body = function.body.as_ref().unwrap();
        let mut calls = Vec::new();
        for &value in order
            .iter()
            .rev()
            .filter(|v| terminal || explicit.contains(v))
        {
            let ty = body.value_types[value.1];
            let mut matching = self.releases.iter().copied().filter(|helper| {
                self.module.functions[helper.0].signature.params == [ty]
                    && self.contracts[helper].params == [Param::Release(owners[&value])]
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
            calls.push((value, helper));
        }
        if !calls.is_empty() {
            self.calls.insert(id, calls);
        }
        Ok(())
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
