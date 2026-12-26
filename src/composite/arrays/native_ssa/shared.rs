//! Lower each distinct forward kernel once.
//!
//! Two steps use one function if everything that its lowering reads is equal.
//! Besides a name and an origin, which are those of the first step, lowering
//! gets that key and nothing else, so a value it needs is part of the key.
//!
//! A step keeps its own operands, extents and diagnostics. Its failures list
//! the function's sites, and the launcher looks a site up in the step that it
//! ran, so a failure still names the right step.
use super::*;
use crate::native_ssa::storage::Contract;
use kernel::Plain;
use kernel::layout::{Compiled, Forward, Interface, Key};

#[derive(Default)]
pub(super) struct Kernels<'a> {
    plain: Vec<(Plain, (ssa::FunctionId, kernel::Sites))>,
    layout: Vec<(Key<'a>, Compiled)>,
}

#[cfg(test)]
thread_local! {
    /// Lower every step on its own, as a reference for the tests.
    pub(super) static EXPAND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn shares() -> bool {
    #[cfg(test)]
    return !EXPAND.get();
    #[cfg(not(test))]
    true
}

impl<'a> NativeArray<'a> {
    /// The kernel of a stage without a storage contract. `suffix` tells the
    /// names of a map's lifted stages apart.
    pub(super) fn plain_kernel(
        &mut self,
        index: usize,
        plain: &Plain,
        suffix: &str,
    ) -> Result<(ssa::FunctionId, kernel::Sites), ExecutionFailure> {
        let known = self.kernels.plain.iter().find(|(key, _)| key == plain);
        if let Some((_, compiled)) = known.filter(|_| shares()) {
            return Ok(*compiled);
        }
        let name = format!(
            "{}slot{}_{}{suffix}",
            self.prefix,
            index + 1,
            plain.operation
        );
        let origin = self.origin(index);
        let compiled =
            kernel::compile(&mut self.module, plain, &name, origin).map_err(invalid_ssa)?;
        self.kernels.plain.push((*plain, compiled));
        Ok(compiled)
    }

    /// The kernel of a step whose buffers and extents are metadata.
    pub(super) fn layout_kernel(
        &mut self,
        index: usize,
        interface: &Interface,
        forward: &Forward<'a>,
    ) -> Result<Compiled, ExecutionFailure> {
        let key = Key::new(interface, forward);
        let known = self.kernels.layout.iter().find(|(old, _)| *old == key);
        if let Some((_, compiled)) = known.filter(|_| shares()) {
            return Ok(compiled.clone());
        }
        let name = format!("{}slot{}_{}", self.prefix, index + 1, interface.operation);
        let origin = self.origin(index);
        let (module, contracts) = (&mut self.module, &mut self.storage);
        let compiled =
            kernel::layout::compile(module, contracts, &key, name, origin).map_err(invalid_ssa)?;
        self.kernels.layout.push((key, compiled.clone()));
        Ok(compiled)
    }

    /// Check that every forward step can use the function it names: its own
    /// roles imply the function's signature and contract, and it lists the
    /// sites that the function returns and none that another one returns.
    pub(super) fn check_kernels(&self) -> Result<(), ExecutionFailure> {
        let mut owners = vec![None; self.module.failure_sites.len()];
        let mut returned = vec![vec![]; self.module.functions.len()];
        for (id, function) in self.module.functions.iter().enumerate() {
            for block in function.body.iter().flat_map(|body| &body.blocks) {
                let exit = block.exit.as_ref().map(|exit| &exit.term);
                if let Some((site, _)) = exit.and_then(ssa::Terminator::failure)
                    && owners[site.0].replace(id).is_none()
                {
                    returned[id].push(site);
                }
            }
        }
        let check = |index: usize,
                     function: ssa::FunctionId,
                     signature: &ssa::Signature,
                     contract: Option<&Contract>,
                     listed: &[ssa::SiteId]| {
            let fits = self.module.functions[function.0].signature == *signature
                && self.storage.get(&function) == contract;
            let sites = listed
                .iter()
                .all(|site| owners[site.0].is_none_or(|owner| owner == function.0))
                && returned[function.0]
                    .iter()
                    .all(|site| listed.contains(site));
            let problem = match (fits, sites) {
                (true, true) => return Ok(()),
                (false, _) => "signature or contract",
                _ => "failure sites",
            };
            Err(self.refuse_kernel(index, problem))
        };
        let run = |index: usize, stage: &Stage| {
            let kernel::Sites {
                arithmetic,
                accumulation,
                bounds,
                token,
            } = stage.sites;
            let listed = [arithmetic, accumulation, bounds, token];
            let listed: Vec<_> = listed.into_iter().flatten().collect();
            check(index, stage.function, &stage.signature, None, &listed)
        };
        for (index, step) in self.steps.iter().enumerate() {
            match step {
                StepAction::Run(stage) => run(index, stage)?,
                StepAction::Layout(stage) => {
                    let Some((signature, contract)) = &stage.own else {
                        continue;
                    };
                    let sites = stage.failures.iter().map(|(site, _)| *site);
                    let listed: Vec<_> = sites.chain(stage.bounds.iter().copied()).collect();
                    check(index, stage.function, signature, Some(contract), &listed)?;
                }
                StepAction::Each(each) => {
                    for stage in each.lifted.iter().flat_map(|lifted| &lifted.stages) {
                        if let StepAction::Run(stage) = stage {
                            run(index, stage)?;
                        }
                    }
                }
                StepAction::Input(_)
                | StepAction::Flatten(_)
                | StepAction::Reshape { .. }
                | StepAction::Slice { .. }
                | StepAction::Take { .. }
                | StepAction::Result { .. }
                | StepAction::Stack { .. } => {}
            }
        }
        Ok(())
    }

    fn refuse_kernel(&self, index: usize, problem: &str) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::Diagnostic,
            "native array kernel",
            format!(
                "step {} does not match the {problem} of its kernel",
                index + 1
            ),
        )
    }
}
