//! Admit elementwise arithmetic on sequences and rank-one arrays. Arrays of a
//! higher rank have the same cells in another loop (`comparisons.rs`).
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
    /// `true` if the operation converts an Int, which is always exact.
    Items(usize, Cell, bool),
    /// One value for every item.
    Scalar(usize, bool),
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

/// What becomes of one pair of items.
#[derive(Clone, Copy)]
pub(super) struct Arithmetic {
    pub(super) op: Math,
    pub(super) ty: Type,
    /// Whether each result has to be a U8.
    pub(super) narrow: bool,
    /// For `÷` of whole numbers: whether each operand is at most 2^53 in size
    /// in every run.
    pub(super) quotient: Option<[bool; 2]>,
    /// These name the item that failed.
    pub(super) failure: SiteId,
    pub(super) divide_by_zero: Option<SiteId>,
}

#[derive(Clone, Copy)]
pub(super) struct Elementwise {
    pub(super) each: Arithmetic,
    pub(super) operands: [Operand; 2],
    pub(super) output: Cell,
    /// Fails if two sequences differ in length. Arrays of a fixed length agree
    /// by type. Where only [`Lengths`] says that two arrays agree, a difference
    /// is a fault of the compiler, and without this a silent wrong result.
    pub(super) lengths: Option<Compare>,
    /// Allocates a result of words.
    pub(super) allocate: FunctionId,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

/// The type of the results, and for `÷` of whole numbers what
/// [`Arithmetic::quotient`] says.
pub(super) type Numbers = (Type, Option<[bool; 2]>);

pub(super) fn numbers(plan: &Plan, operands: [usize; 2], result: &Kind) -> Option<Numbers> {
    let ty = scalar_type(result.cell())?;
    let whole = |slot: usize| scalar_type(plan.slots[slot].cell()) == Some(Type::I64);
    let quotient = (ty == Type::F64 && operands.into_iter().all(whole))
        .then(|| operands.map(|slot| plan.small(slot)));
    Some((ty, quotient))
}

/// Whether the operation converts an Int, which is always exact.
pub(super) fn converts(kind: &Kind, (ty, quotient): Numbers) -> Result<bool, &'static str> {
    match scalar_type(kind.cell()) {
        Some(cell) if cell == ty => Ok(false),
        // The checker lets only a length stand for an F32.
        Some(Type::I64) => Ok(quotient.is_none()),
        _ => Err("elementwise arithmetic needs numbers"),
    }
}

pub(super) fn arithmetic(
    step: &Step,
    op: Binary,
    result: &Kind,
    (ty, quotient): Numbers,
    origin: &Origin,
    module: &mut Module,
) -> Result<Arithmetic, &'static str> {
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
    let narrow = *result.cell() == Kind::U8;
    let failure = match ty {
        _ if narrow => super::u8_overflow(math),
        Type::I64 => result.beyond().says("integer overflow"),
        Type::F32 => "non-finite F32 value",
        _ => "non-finite F64 value",
    };
    Ok(Arithmetic {
        op: math,
        ty,
        narrow,
        quotient,
        failure: site(
            if ty == Type::I64 {
                result.beyond().class(class)
            } else {
                class
            },
            &format!("{failure}{item}"),
        )?,
        divide_by_zero: (math == Math::Div)
            .then(|| site(class, &format!("division by zero{item}")))
            .transpose()?,
    })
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
    if super::matrices::is_matrix(result) {
        return Ok(None);
    }
    let numbers = numbers(plan, [step.src, rhs], result);
    let (Some(output), Some(numbers)) = (layouts.cell(result), numbers) else {
        return Err("elementwise arithmetic needs sequences or rank-one arrays".into());
    };
    let operand = |slot: usize| {
        let kind = &plan.slots[slot];
        let convert = converts(kind, numbers)?;
        if scalar_type(kind).is_some() {
            return Ok::<_, &str>(Operand::Scalar(slot, convert));
        }
        let cell = layouts
            .cell(kind)
            .ok_or("elementwise arithmetic needs sequences or rank-one arrays")?;
        Ok(Operand::Items(slot, cell, convert))
    };
    let operands = [operand(step.src)?, operand(rhs)?];
    let mut compare = None;
    if let [Operand::Items(a, ..), Operand::Items(b, ..)] = operands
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
    let lengths = match compare {
        None => None,
        Some(false) => Some(Compare::Program(site(class, sequence::LENGTHS)?)),
        Some(true) => {
            let site = site(FailureClass::Diagnostic, &unequal(origin))?;
            Some(Compare::Compiler(site))
        }
    };
    let [refused, invalid] = [
        site(FailureClass::HostAbort, REFUSED)?,
        site(FailureClass::Diagnostic, INVALID_CURSOR)?,
    ];
    Ok(Some(Elementwise {
        each: arithmetic(step, op, result, numbers, origin, module)?,
        operands,
        output,
        lengths,
        refused,
        invalid,
        allocate: sequence::declare(sequence::Helper::Allocate, module, contracts)
            .map_err(|_| "the span allocator was refused")?,
    }))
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
