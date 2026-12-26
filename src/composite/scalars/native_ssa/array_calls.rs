//! Calls of helpers over numeric arrays. `arrays/native_ssa/helper.rs` compiles
//! each helper once, whatever calls it.
use super::*;
use crate::composite::arrays::native_ssa::helper::{self, Helper, Storage};
use crate::native_ssa::{SiteShift, storage::cleanup::ScopeEnds};
use std::sync::Arc;

/// The helpers that a program calls.
#[derive(Default)]
pub(super) struct Helpers {
    known: Vec<(Arc<ArrayCall>, Result<Helper, ExecutionFailure>)>,
    /// Where the helpers release their arrays.
    pub(super) ends: ScopeEnds,
}

#[derive(Clone)]
pub(super) struct Call<'a> {
    pub(super) callee: FunctionId,
    pub(super) args: &'a [usize],
    pub(super) results: Vec<Type>,
    pub(super) sites: Option<SiteShift>,
}

/// Whether native builds have a form for these arrays.
pub(super) fn admits(array: &Kind) -> bool {
    array.cell().whole()
}

impl Helpers {
    /// Compile every helper before the steps, so that the sites of a step are
    /// all its own. A refusal waits for the step that calls the helper.
    pub(super) fn compile(
        plan: &Plan,
        inside: impl Fn(usize) -> bool,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Self {
        let mut helpers = Self::default();
        for (index, step) in plan.steps.iter().enumerate() {
            if let ScalarOp::ArrayCall(callee, args) = &step.op
                && !inside(index)
                && admits(&plan.slots[args[0]])
                && helpers.get(callee).is_none()
            {
                let helper = helpers.body(callee, module, contracts);
                helpers.known.push((callee.clone(), helper));
            }
        }
        helpers
    }

    /// A function of its own for a call in a clause of a contract. Such a
    /// clause reports the failures inside it as its own, also those of a body
    /// that it calls.
    pub(super) fn body(
        &mut self,
        callee: &ArrayCall,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Helper, ExecutionFailure> {
        let mut declare = |helper| sequence::declare(helper, module, contracts);
        let storage = Storage {
            allocate: declare(sequence::Helper::Allocate)?,
            copy: declare(sequence::Helper::Copy)?,
        };
        let mut helper = helper::compile(callee, storage, module, contracts)?;
        self.ends.append(&mut helper.ends);
        Ok(helper)
    }

    pub(super) fn get(&self, callee: &Arc<ArrayCall>) -> Option<Result<Helper, ExecutionFailure>> {
        let mut known = self.known.iter();
        let (_, helper) = known.find(|(known, _)| Arc::ptr_eq(known, callee))?;
        Some(helper.clone())
    }
}

impl<'a> Call<'a> {
    pub(super) fn new(
        helper: &Helper,
        linked: Option<&Linked>,
        step: &Step,
        args: &'a [usize],
        module: &mut Module,
    ) -> Result<Self, ExecutionFailure> {
        Ok(Self {
            callee: helper.function,
            args,
            results: helper.results.clone(),
            sites: helper.sites(module, linked, step.origin.as_ref(), step.call.as_ref())?,
        })
    }
}
