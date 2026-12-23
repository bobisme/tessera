//! Admit `runeIds`, which the number and hexadecimal parsers of `std` use.
use super::{
    rows,
    sequence::{INVALID_CURSOR, REFUSED},
    *,
};
use crate::{FailureClass, composite::scalars::TextOp, native_ssa::rows::Helper};

#[derive(Clone, Copy)]
pub(super) struct RuneIds {
    pub(super) alphabet: usize,
    /// These two give the runes of a String as words.
    pub(super) runes: FunctionId,
    pub(super) words: FunctionId,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<RuneIds>, ExecutionFailure> {
    let ScalarOp::Text(TextOp::RuneIds, [Some(alphabet), None]) = step.op else {
        return Ok(None);
    };
    debug_assert!([step.src, alphabet].map(|slot| &plan.slots[slot]) == [&Kind::String; 2]);
    let name = step.op.name();
    Ok(Some(RuneIds {
        alphabet,
        runes: rows::declare(Helper::Runes, module, contracts)?,
        words: rows::declare(Helper::ToInts, module, contracts)?,
        refused: sequence::site(module, origin, FailureClass::HostAbort, name, Some(REFUSED))?,
        invalid: sequence::site(
            module,
            origin,
            FailureClass::Diagnostic,
            name,
            Some(INVALID_CURSOR),
        )?,
    }))
}
