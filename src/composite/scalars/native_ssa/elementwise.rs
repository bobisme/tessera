//! Admit elementwise arithmetic on sequences and rank-one arrays.
use super::{
    layouts::Layouts,
    sequence::{self, Cell, INVALID_CURSOR, REFUSED},
    *,
};
use crate::FailureClass;

#[derive(Clone, Copy)]
pub(super) enum Operand {
    Items(usize, Cell),
    /// One value for every item. An exact Int may stand for a Real, and a length
    /// for an F32.
    Scalar {
        slot: usize,
        promote: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Elementwise {
    pub(super) op: Math,
    pub(super) ty: Type,
    pub(super) operands: [Operand; 2],
    pub(super) output: Cell,
    /// Fails if two sequences differ in length; arrays agree by type.
    pub(super) lengths: Option<SiteId>,
    /// These name the item that failed.
    pub(super) failure: SiteId,
    pub(super) divide_by_zero: Option<SiteId>,
    /// Allocates a result of words.
    pub(super) allocate: FunctionId,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    index: usize,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Elementwise>, &'static str> {
    let ScalarOp::Elementwise(op, rhs) = step.op else {
        return Ok(None);
    };
    let result = &plan.slots[index + 1];
    let (Some(output), Some(ty)) = (layouts.cell(result), scalar_type(result.cell())) else {
        return Err("elementwise arithmetic needs sequences or rank-one arrays");
    };
    let operand = |slot: usize| {
        let kind = &plan.slots[slot];
        if let Some(cell) = scalar_type(kind) {
            let promote = cell == Type::I64 && ty != Type::I64;
            if cell != ty && !(promote && (ty == Type::F32 || plan.exact_real_promotion(slot))) {
                return Err(CONVERT);
            }
            return Ok(Operand::Scalar { slot, promote });
        }
        if scalar_type(kind.cell()) != Some(ty) {
            return Err(CONVERT);
        }
        let cell = layouts
            .cell(kind)
            .ok_or("elementwise arithmetic needs sequences or rank-one arrays")?;
        Ok(Operand::Items(slot, cell))
    };
    let operands = [operand(step.src)?, operand(rhs)?];
    let mut lengths = false;
    if let [Operand::Items(a, _), Operand::Items(b, _)] = operands
        && a != b
    {
        match [a, b].map(|slot| &plan.slots[slot]) {
            [Kind::Dense(_, a), Kind::Dense(_, b)] => {
                if a != b || a.iter().any(Option::is_none) {
                    return Err("elementwise arithmetic on arrays needs equal static extents");
                }
            }
            _ => lengths = true,
        }
    }
    let class = step.op.failure_class();
    let mut site = |class, message: &str| {
        sequence::site(module, origin, class, step.op.name(), Some(message))
            .map_err(|_| "an elementwise failure site was refused")
    };
    let item = sequence::AT_INDEX;
    let math = match op {
        Binary::Add => Math::Add,
        Binary::Sub => Math::Sub,
        Binary::Mul => Math::Mul,
        Binary::Div => Math::Div,
        _ => return Err("operation is outside the native scalar subset"),
    };
    let failure = match ty {
        Type::I64 => "integer overflow",
        Type::F32 => "non-finite F32 value",
        _ => "non-finite Real value",
    };
    Ok(Some(Elementwise {
        op: math,
        ty,
        operands,
        output,
        lengths: lengths
            .then(|| site(class, sequence::LENGTHS))
            .transpose()?,
        failure: site(class, &format!("{failure}{item}"))?,
        divide_by_zero: (math == Math::Div)
            .then(|| site(class, &format!("division by zero{item}")))
            .transpose()?,
        refused: site(FailureClass::HostAbort, REFUSED)?,
        invalid: site(FailureClass::Diagnostic, INVALID_CURSOR)?,
        allocate: sequence::declare(sequence::Helper::Allocate, module, contracts)
            .map_err(|_| "the span allocator was refused")?,
    }))
}

const CONVERT: &str = "elementwise arithmetic between Int and Real needs `map(toReal, xs)` first";
