//! Admit elementwise arithmetic on sequences and rank-one arrays.
use super::super::lengths::{Lengths, Witness};
use super::{
    layouts::Layouts,
    sequence::{self, Cell, INVALID_CURSOR, REFUSED},
    *,
};
use crate::FailureClass;
use std::{borrow::Cow, cell::OnceCell};

#[derive(Clone, Copy)]
pub(super) enum Operand {
    Items(usize, Cell),
    /// One value for every item. An exact Int may stand for an F64, and a length
    /// for an F32.
    Scalar {
        slot: usize,
        promote: bool,
    },
}

/// The lengths of a plan, computed when the first step asks for them.
pub(super) struct Lazy<'a> {
    pub(super) plan: &'a Plan,
    pub(super) linked: Option<&'a Linked>,
    pub(super) table: OnceCell<Lengths>,
}

impl Lazy<'_> {
    fn table(&self) -> &Lengths {
        self.table.get_or_init(|| Lengths::of(self.plan))
    }

    pub(super) fn axis(&self, slot: usize, axis: usize) -> Witness {
        self.table().at(slot, &(vec![], axis))
    }

    fn describe(&self, length: &Witness) -> String {
        self.table().describe(self.plan, length, |span| {
            let origin = super::mapped_origin(self.linked, None, Some(span.clone()), vec![]);
            origin.operation.map(|span| span.line)
        })
    }
}

/// The site of a difference between two lengths.
#[derive(Clone, Copy)]
pub(super) enum Compare {
    /// A failure of the program, which names both lengths.
    Program(SiteId),
    /// A fault of the compiler, with a fixed message.
    Compiler(SiteId),
}

#[derive(Clone, Copy)]
pub(super) struct Elementwise {
    pub(super) op: Math,
    pub(super) ty: Type,
    /// Whether each result has to be a U8.
    pub(super) narrow: bool,
    pub(super) operands: [Operand; 2],
    pub(super) output: Cell,
    /// Fails if two sequences differ in length. Arrays of a fixed length agree
    /// by type. Where only [`Lengths`] says that two arrays agree, a difference
    /// is a fault of the compiler, and without this a silent wrong result.
    pub(super) lengths: Option<Compare>,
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
    lengths: &Lazy<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Elementwise>, Cow<'static, str>> {
    let ScalarOp::Elementwise(op, rhs) = step.op else {
        return Ok(None);
    };
    let result = &plan.slots[index + 1];
    let (Some(output), Some(ty)) = (layouts.cell(result), scalar_type(result.cell())) else {
        return Err("elementwise arithmetic needs sequences or rank-one arrays".into());
    };
    let operand = |slot: usize| {
        let kind = &plan.slots[slot];
        if let Some(cell) = scalar_type(kind) {
            let promote = cell == Type::I64 && ty != Type::I64;
            if cell != ty && !(promote && (ty == Type::F32 || plan.exact_real_promotion(slot))) {
                return Err(convert(plan, [step.src, rhs]));
            }
            return Ok(Operand::Scalar { slot, promote });
        }
        if scalar_type(kind.cell()) != Some(ty) {
            return Err(convert(plan, [step.src, rhs]));
        }
        let cell = layouts
            .cell(kind)
            .ok_or("elementwise arithmetic needs sequences or rank-one arrays")?;
        Ok(Operand::Items(slot, cell))
    };
    let operands = [operand(step.src)?, operand(rhs)?];
    let mut compare = None;
    if let [Operand::Items(a, _), Operand::Items(b, _)] = operands
        && a != b
    {
        match [a, b].map(|slot| &plan.slots[slot]) {
            [Kind::Dense(_, left), Kind::Dense(_, right)] => match [left[0], right[0]] {
                [Some(left), Some(right)] if left == right => {}
                fixed => {
                    let [left, right] = [a, b].map(|slot| lengths.axis(slot, 0));
                    if left != right {
                        let [left, right] =
                            [(fixed[0], left), (fixed[1], right)].map(|(fixed, length)| {
                                fixed.map_or_else(|| lengths.describe(&length), |n| n.to_string())
                            });
                        return Err(format!(
                            "elementwise arithmetic on arrays needs equal lengths, but {left} and {right} are not known to be equal"
                        )
                        .into());
                    }
                    compare = Some(true);
                }
            },
            _ => compare = Some(false),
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
        _ => return Err("operation is outside the native scalar subset".into()),
    };
    let narrow = *result.cell() == Kind::U8;
    let failure = match ty {
        _ if narrow => super::u8_overflow(math),
        Type::I64 => "integer overflow",
        Type::F32 => "non-finite F32 value",
        _ => "non-finite F64 value",
    };
    Ok(Some(Elementwise {
        op: math,
        ty,
        narrow,
        operands,
        output,
        lengths: match compare {
            None => None,
            Some(false) => Some(Compare::Program(site(class, sequence::LENGTHS)?)),
            Some(true) => {
                let site = site(FailureClass::Diagnostic, &unequal(origin))?;
                Some(Compare::Compiler(site))
            }
        },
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

/// Say how to write each operand that is not converted. Only an Int that is
/// always exact is, so that no conversion needs a warning.
fn convert(plan: &Plan, operands: [usize; 2]) -> Cow<'static, str> {
    let sides = operands.into_iter().zip(["left", "right"]);
    let repairs: Vec<_> = sides
        .filter(|&(slot, _)| plan.slots[slot].cell().whole() && !plan.exact_real_promotion(slot))
        .map(|(slot, side)| {
            let repair = match plan.slots[slot] {
                Kind::Seq(_) => "map(toF64, xs)",
                Kind::Dense(..) => "stack(map(toF64, xs))",
                _ => "toF64(x)",
            };
            format!("`{repair}` on the {side}")
        })
        .collect();
    format!(
        "elementwise arithmetic converts an Int to F64 only if it is one number that is known to be at most 2^53 in size; write {}",
        repairs.join(" and ")
    )
    .into()
}

/// `run` has no such failure, so the message must not look like one of the
/// program.
fn unequal(origin: &Origin) -> String {
    let line = origin.operation.as_ref();
    let line = line.map(|span| format!(" on line {}", span.line));
    format!(
        "internal error in the Tessera compiler, not in this program: it took the lengths of the two arrays{} as equal, but they differ; please report it",
        line.unwrap_or_default()
    )
}
