//! An explicit, bounded private recursive function template. Source call
//! cycles are still refused; emitters receive only the normal verified DAG.

use super::{
    storage::{Contract, Contracts, Param, ResultMode, StorageError},
    *,
};
use crate::FailureClass;

// Keep the native call chain below the interpreter's frame ceiling. The
// extra frame is a rejecting leaf entered only when the budget is exhausted.
const MAX_DEPTH: usize = 63;
const MAX_VALUES_PER_FRAME: usize = 128;
const MAX_BLOCKS_PER_FRAME: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Depth,
    Frame,
    FrameCycle,
    FailureSite,
    MissingRecursiveCall,
    UnsupportedCall,
    Ssa(Error),
    Storage(StorageError),
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self::Ssa(error)
    }
}

/// Lower one direct, first-order recursive template into bounded private
/// calls. Each recursive edge spends a frame from its own path, so siblings
/// start with the same remaining budget. A request to descend past the last
/// frame returns the explicit resource site rather than entering the body.
///
/// The body must use `TryCall` for self-calls. It cannot call other functions,
/// move owners, write through a capture or expose a buffer result. Ordinary
/// module verification continues to reject arbitrary call cycles.
pub(crate) fn lower(
    mut module: Module,
    mut contracts: Contracts,
    entry: FunctionId,
    depth: usize,
    exhausted: SiteId,
) -> Result<(Module, Contracts), Refusal> {
    if !(1..=MAX_DEPTH).contains(&depth) {
        return Err(Refusal::Depth);
    }
    if !module
        .failure_sites
        .get(exhausted.0)
        .is_some_and(|site| site.class == FailureClass::ResourceLimit && site.message.is_some())
    {
        return Err(Refusal::FailureSite);
    }
    let function = module.functions.get(entry.0).ok_or(Refusal::Frame)?;
    let signature = function.signature.clone();
    let original = function.body.as_ref().ok_or(Refusal::Frame)?;
    if !signature.can_fail
        || original.value_types.len() > MAX_VALUES_PER_FRAME
        || original.blocks.len() > MAX_BLOCKS_PER_FRAME
        || signature.params.len() + signature.results.len() > MAX_VALUES_PER_FRAME
        || signature
            .effects
            .iter()
            .any(|&effect| effect != Effect::ReadMemory)
        || signature
            .results
            .iter()
            .any(|ty| matches!(ty, Type::Buffer(_)))
    {
        return Err(Refusal::Frame);
    }
    let mut has_recursion = false;
    for block in &original.blocks {
        if block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Call(..)))
        {
            return Err(Refusal::UnsupportedCall);
        }
        if let Some(Exit {
            term: Terminator::TryCall { callee, .. },
            ..
        }) = &block.exit
        {
            if *callee != entry {
                return Err(Refusal::UnsupportedCall);
            }
            has_recursion = true;
        }
    }
    if !has_recursion {
        return Err(Refusal::MissingRecursiveCall);
    }
    super::verify::verify_body(&module, entry, original)?;
    if !acyclic_frame(original) {
        return Err(Refusal::FrameCycle);
    }
    let contract = Contract {
        params: signature
            .params
            .iter()
            .map(|ty| {
                if matches!(ty, Type::Buffer(_)) {
                    Param::Read
                } else {
                    Param::Scalar
                }
            })
            .collect(),
        results: vec![ResultMode::Scalar; signature.results.len()],
    };
    if contracts
        .get(&entry)
        .is_some_and(|expected| expected != &contract)
    {
        return Err(Refusal::Frame);
    }

    let template = original.clone();
    let mut next = module.declare(
        format!("recursive depth exhausted {entry}"),
        Signature {
            effects: Default::default(),
            ..signature.clone()
        },
    )?;
    module.define(next, Metadata::default(), |b| {
        b.terminate(
            b.entry(),
            Terminator::Fail {
                site: exhausted,
                lane: None,
            },
            Metadata::default(),
        )
    })?;
    contracts.insert(next, contract.clone());
    for remaining in 1..=depth {
        let id = if remaining == depth {
            entry
        } else {
            module.declare(
                format!("recursive frame {entry} depth {remaining}"),
                signature.clone(),
            )?
        };
        let mut body = template.clone();
        for block in &mut body.blocks {
            // The template will be verified in place at the entry ID below.
            // Renaming deeper frames changes only IDs local to this function.
            if id != entry {
                copy::remap(
                    block,
                    |v| {
                        if v.0 == entry {
                            v.0 = id
                        }
                    },
                    |b| {
                        if b.0 == entry {
                            b.0 = id
                        }
                    },
                );
            }
            if let Some(Exit {
                term: Terminator::TryCall { callee, .. },
                ..
            }) = &mut block.exit
            {
                *callee = next;
            }
        }
        module.functions[id.0].body = Some(body);
        contracts.insert(id, contract.clone());
        next = id;
    }
    module
        .verify()?
        .verify_storage(&contracts)
        .map_err(Refusal::Storage)?;
    Ok((module, contracts))
}

fn acyclic_frame(body: &Body) -> bool {
    let mut incoming = vec![0usize; body.blocks.len()];
    for block in &body.blocks {
        for next in block
            .exit
            .as_ref()
            .expect("verified frame")
            .term
            .successors()
        {
            incoming[next.1] += 1;
        }
    }
    let mut ready = vec![0];
    let mut count = 0;
    while let Some(index) = ready.pop() {
        count += 1;
        for next in body.blocks[index]
            .exit
            .as_ref()
            .expect("verified frame")
            .term
            .successors()
        {
            incoming[next.1] -= 1;
            if incoming[next.1] == 0 {
                ready.push(next.1);
            }
        }
    }
    count == body.blocks.len()
}

#[cfg(test)]
mod tests;
