//! Calls of helpers over numeric arrays. `arrays/native_ssa/helper.rs` compiles
//! each helper once, whatever calls it.
use super::{
    layouts::Layouts,
    matrices,
    sequence::{self, Cell},
    *,
};
use crate::composite::arrays::native_ssa::helper::{self, Helper, Outside, Storage};
use crate::native_ssa::{SiteShift, rows::Helper as RowsHelper, storage::cleanup::ScopeEnds};
use std::sync::Arc;

/// The helpers that a program calls.
#[derive(Default)]
pub(super) struct Helpers {
    known: Vec<(Arc<ArrayCall>, Result<Helper, ExecutionFailure>)>,
    /// Release the cells of float arrays, if a helper has some.
    pub(super) releases: Vec<FunctionId>,
    /// Where the helpers release their arrays.
    pub(super) ends: ScopeEnds,
}

#[derive(Clone)]
pub(super) struct Call<'a> {
    pub(super) callee: FunctionId,
    pub(super) args: &'a [usize],
    pub(super) results: Vec<Type>,
    /// The layout of the rows that hold floats.
    pub(super) row: Option<usize>,
    pub(super) sites: Option<SiteShift>,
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
                && helpers.get(callee).is_none()
            {
                let helper = helpers.body(&plan.slots[args[0]], callee, module, contracts);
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
        argument: &Kind,
        callee: &ArrayCall,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Helper, ExecutionFailure> {
        let storage = self.storage(argument, callee.multiplies(), module, contracts)?;
        let mut helper = helper::compile(callee, storage, module, contracts)?;
        self.ends.append(&mut helper.ends);
        Ok(helper)
    }

    fn storage(
        &mut self,
        argument: &Kind,
        multiplies: bool,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<Storage, ExecutionFailure> {
        use RowsHelper as Rows;
        let floats = match argument.cell() {
            Kind::Real => [
                Rows::CellsF64,
                Rows::ReleaseF64,
                Rows::ToF64,
                Rows::FromF64,
                Rows::ProductF64,
            ],
            Kind::F32 => [
                Rows::CellsF32,
                Rows::ReleaseF32,
                Rows::ToF32,
                Rows::FromF32,
                Rows::ProductF32,
            ],
            _ => {
                let mut declare = |helper| sequence::declare(helper, module, contracts);
                let allocate = declare(sequence::Helper::Allocate)?;
                let copy = declare(sequence::Helper::Copy)?;
                let mut product = || rows::declare(Rows::ProductI64, module, contracts);
                return Ok(Storage {
                    allocate,
                    outside: Outside::Words { copy },
                    product: multiplies.then(&mut product).transpose()?,
                });
            }
        };
        let [allocate, release, cells, back, product] = floats;
        let mut declare = |helper| rows::declare(helper, module, contracts);
        let release = declare(release)?;
        if !self.releases.contains(&release) {
            self.releases.push(release);
        }
        Ok(Storage {
            allocate: declare(allocate)?,
            outside: Outside::Rows {
                cells: declare(cells)?,
                rows: declare(back)?,
            },
            product: multiplies.then(|| declare(product)).transpose()?,
        })
    }

    pub(super) fn get(&self, callee: &Arc<ArrayCall>) -> Option<Result<Helper, ExecutionFailure>> {
        let mut known = self.known.iter();
        let (_, helper) = known.find(|(known, _)| known.same(callee))?;
        Some(helper.clone())
    }
}

impl<'a> Call<'a> {
    pub(super) fn new(
        helper: &Helper,
        callee: &ArrayCall,
        argument: &Kind,
        layouts: &Layouts<'_>,
        linked: Option<&Linked>,
        step: &Step,
        args: &'a [usize],
        module: &mut Module,
    ) -> Result<Self, ExecutionFailure> {
        let row = helper
            .rows
            .then(|| match layouts.cell(&matrices::cells(argument.cell())) {
                Some(Cell::Row(row)) => row,
                _ => unreachable!("floats lie in rows"),
            });
        Ok(Self {
            row,
            callee: helper.function,
            args,
            results: helper.results.clone(),
            sites: helper.sites(
                module,
                callee,
                linked,
                step.line,
                step.origin.as_ref(),
                step.call.as_ref(),
            )?,
        })
    }
}
