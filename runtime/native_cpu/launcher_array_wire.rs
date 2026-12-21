//! Private payload of an array launcher metadata object.
#![allow(dead_code)]
use super::wire::{Cursor, Kind};

pub const MAGIC: &[u8; 8] = b"TSLAUN02";
pub const DETAIL: &str = "\u{1f}native-launch-detail\u{1f}";
pub const FUSION: &[u8; 4] = b"FUSE";
/// Optional trailing section: a flat named record of published slots in
/// source field order. Its first field repeats the header's result/label.
pub const FIELDS: &[u8; 4] = b"FLDS";
/// Bound the published record so formatting cannot be amplified by metadata.
pub const MAX_FIELDS: usize = 64;
/// Optional last trailing section, after `FUSION` and `FIELDS`: top-level
/// contract clauses in declaration order.
pub const CONTRACTS: &[u8; 4] = b"CTRS";

/// Encode the count as the same nonnegative value returned by SSA `len`.
pub fn buffer_count(len: usize) -> Option<u64> {
    i64::try_from(len).ok().map(|len| len as u64)
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Action {
    Input = 1,
    Scalar = 2,
    Sum = 3,
    LengthF32 = 4,
    Pointwise = 5,
    Filter = 6,
    Alias = 7,
    Matmul = 8,
    SwapAxes = 9,
    Flatten = 10,
    GradientSquare = 11,
    Reshape = 12,
    Slice = 13,
    SumAxis = 14,
    /// Checked leading prefix of a rank-one vector; no kernel.
    Take = 15,
    /// Checked Real `exp` over a canonical dense operand.
    Exp = 16,
    /// Ascending integer-vector sort into private staging.
    Sort = 17,
    /// Gather one weight row per integer-valued F32 token ID.
    Embedding = 18,
}

impl Action {
    fn decode(tag: u8) -> Option<Self> {
        Some(match tag {
            1 => Self::Input,
            2 => Self::Scalar,
            3 => Self::Sum,
            4 => Self::LengthF32,
            5 => Self::Pointwise,
            6 => Self::Filter,
            7 => Self::Alias,
            8 => Self::Matmul,
            9 => Self::SwapAxes,
            10 => Self::Flatten,
            11 => Self::GradientSquare,
            12 => Self::Reshape,
            13 => Self::Slice,
            14 => Self::SumAxis,
            15 => Self::Take,
            16 => Self::Exp,
            17 => Self::Sort,
            18 => Self::Embedding,
            _ => return None,
        })
    }
}

pub struct Diagnostic<'a> {
    pub operation: &'a str,
    pub before: &'a str,
    pub after: &'a str,
    pub declaration: &'a str,
    pub call: &'a str,
    pub related: &'a str,
}

impl<'a> Diagnostic<'a> {
    fn decode(cursor: &mut Cursor<'a>) -> Option<Self> {
        Some(Self {
            operation: cursor.text()?,
            before: cursor.text()?,
            after: cursor.text()?,
            declaration: cursor.text()?,
            call: cursor.text()?,
            related: cursor.text()?,
        })
    }
}

pub enum Extent {
    Fixed(usize),
    Axis(usize, usize),
}

impl Extent {
    fn decode(cursor: &mut Cursor<'_>) -> Option<Self> {
        match cursor.byte()? {
            0 => Some(Self::Fixed(cursor.wide()?)),
            1 => Some(Self::Axis(cursor.number()?, usize::from(cursor.byte()?))),
            _ => None,
        }
    }
}

pub struct Guard<'a> {
    pub left: Extent,
    pub right: Extent,
    pub detail: &'a str,
    pub diagnostic: Diagnostic<'a>,
}

pub struct Stage<'a> {
    pub action: Action,
    /// Input or source slot for admissions/aliases, kernel ID otherwise.
    pub index: usize,
    pub operands: Vec<usize>,
    pub axes: Option<[usize; 2]>,
    pub reshape: Option<Vec<ViewAxis>>,
    /// Required prefix length of a `Take` view.
    pub count: Option<usize>,
    pub arithmetic: Vec<(usize, Diagnostic<'a>)>,
    pub shape_error: Option<Diagnostic<'a>>,
}

#[derive(Clone)]
pub enum ViewAxis {
    Infer,
    Fixed(usize),
    Slot(usize, usize),
    Product(Vec<ViewFactor>),
}

#[derive(Clone, Copy)]
pub enum ViewFactor {
    Fixed(usize),
    Slot(usize, usize),
}

pub struct Boundary<'a> {
    pub guards: Vec<Guard<'a>>,
    pub stage: Option<Stage<'a>>,
}

pub struct Fusion {
    pub start: usize,
    pub end: usize,
    pub function: usize,
    pub operands: Vec<usize>,
    pub reduce: bool,
}

/// A top-level contract clause, checked at the entry boundary. The rule tag
/// and parameter use the shared `contract_rules` encoding.
pub struct Contract<'a> {
    pub ensures: bool,
    /// The published slot a promise observes; the input slot 0 otherwise.
    pub slot: usize,
    pub tag: u8,
    pub param: u64,
    pub diagnostic: Diagnostic<'a>,
    /// Reported when a reduction's declared formula cannot be evaluated.
    pub evaluation: Option<Diagnostic<'a>>,
}

pub struct Array<'a> {
    pub element: Kind,
    pub vector: bool,
    pub vector_len: Option<usize>,
    pub result: usize,
    pub label: &'a str,
    /// Published `(name, slot)` pairs in source order. A single field is the
    /// header's `(label, result)`; more require the `FIELDS` section.
    pub fields: Vec<(&'a str, usize)>,
    pub limit_message: &'a str,
    pub limit_json: &'a str,
    pub shape_error: Diagnostic<'a>,
    pub input_error: Diagnostic<'a>,
    pub inputs: Vec<Vec<&'a str>>,
    pub boundaries: Vec<Boundary<'a>>,
    pub fusions: Vec<Fusion>,
    pub contracts: Vec<Contract<'a>>,
}

impl<'a> Array<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let element = Kind::decode(cursor.byte()?)?;
        if !matches!(element, Kind::I64 | Kind::F32 | Kind::F64) {
            return None;
        }
        let (vector, vector_len) = match cursor.byte()? {
            0 => (false, None),
            1 => (true, None),
            2 => (true, Some(cursor.wide()?)),
            _ => return None,
        };
        let result = cursor.number()?;
        let label = cursor.text()?;
        let limit_message = cursor.text()?;
        let limit_json = cursor.text()?;
        let shape_error = Diagnostic::decode(&mut cursor)?;
        let input_error = Diagnostic::decode(&mut cursor)?;
        let input_count = cursor.number()?;
        if input_count == 0 || input_count > 64 {
            return None;
        }
        let inputs = (0..input_count)
            .map(|_| {
                let rank = cursor.byte()?;
                if rank > 8 {
                    return None;
                }
                (0..rank).map(|_| cursor.text()).collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()?;
        let count = cursor.number()?;
        if count == 0 || result >= count || count > cursor.0.len() {
            return None;
        }
        let mut boundaries = Vec::new();
        boundaries.try_reserve_exact(count).ok()?;
        for index in 0..count {
            let guards = cursor.number()?;
            if guards > cursor.0.len() {
                return None;
            }
            let mut checks = Vec::new();
            checks.try_reserve_exact(guards).ok()?;
            for _ in 0..guards {
                checks.push(Guard {
                    left: Extent::decode(&mut cursor)?,
                    right: Extent::decode(&mut cursor)?,
                    detail: cursor.text()?,
                    diagnostic: Diagnostic::decode(&mut cursor)?,
                });
            }
            let stage = if index + 1 == count {
                None
            } else {
                let action = Action::decode(cursor.byte()?)?;
                let index = cursor.number()?;
                let operands = cursor.byte()?;
                if operands
                    > if matches!(action, Action::Slice) {
                        3
                    } else {
                        2
                    }
                {
                    return None;
                }
                if matches!(action, Action::Slice) && operands != 3
                    || matches!(action, Action::Exp | Action::Sort) && operands != 1
                    || matches!(action, Action::Embedding) && operands != 2
                    || matches!(action, Action::Reshape | Action::Flatten | Action::Take)
                        && operands != 0
                {
                    return None;
                }
                let operands = (0..operands)
                    .map(|_| cursor.number())
                    .collect::<Option<Vec<_>>>()?;
                let axes = if matches!(action, Action::SumAxis) {
                    Some([usize::from(cursor.byte()?), 0])
                } else if matches!(action, Action::SwapAxes) {
                    Some([usize::from(cursor.byte()?), usize::from(cursor.byte()?)])
                } else {
                    None
                };
                let prefix = if matches!(action, Action::Take) {
                    Some(cursor.wide()?)
                } else {
                    None
                };
                let reshape = if matches!(action, Action::Reshape) {
                    let rank = cursor.byte()?;
                    if rank > 8 {
                        return None;
                    }
                    let axes = (0..rank)
                        .map(|_| match cursor.byte()? {
                            0 => Some(ViewAxis::Infer),
                            1 => Some(ViewAxis::Fixed(cursor.wide()?)),
                            2 => Some(ViewAxis::Slot(
                                cursor.number()?,
                                usize::from(cursor.byte()?),
                            )),
                            3 => {
                                let count = cursor.byte()?;
                                if count < 2 || count > 64 {
                                    return None;
                                }
                                let factors = (0..count)
                                    .map(|_| match cursor.byte()? {
                                        1 => Some(ViewFactor::Fixed(cursor.wide()?)),
                                        2 => Some(ViewFactor::Slot(
                                            cursor.number()?,
                                            usize::from(cursor.byte()?),
                                        )),
                                        _ => None,
                                    })
                                    .collect::<Option<Vec<_>>>()?;
                                Some(ViewAxis::Product(factors))
                            }
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if axes
                        .iter()
                        .filter(|axis| matches!(axis, ViewAxis::Infer))
                        .count()
                        > 1
                    {
                        return None;
                    }
                    Some(axes)
                } else {
                    None
                };
                let count = cursor.byte()?;
                if count > 2 {
                    return None;
                }
                let arithmetic = (0..count)
                    .map(|_| Some((cursor.number()?, Diagnostic::decode(&mut cursor)?)))
                    .collect::<Option<Vec<_>>>()?;
                let shape_error = match cursor.byte()? {
                    0 => None,
                    1 => Some(Diagnostic::decode(&mut cursor)?),
                    _ => return None,
                };
                Some(Stage {
                    action,
                    index,
                    operands,
                    axes,
                    reshape,
                    count: prefix,
                    arithmetic,
                    shape_error,
                })
            };
            boundaries.push(Boundary {
                guards: checks,
                stage,
            });
        }
        let mut fusions = Vec::new();
        if let Some(rest) = cursor.0.strip_prefix(FUSION) {
            cursor.0 = rest;
            let regions = cursor.number()?;
            if regions == 0 || regions > count / 2 {
                return None;
            }
            let mut previous_end = 0;
            for _ in 0..regions {
                let start = cursor.number()?;
                let end = cursor.number()?;
                let function = cursor.number()?;
                if start < previous_end || end > count - 1 || end.checked_sub(start)? < 2 {
                    return None;
                }
                let reduce = matches!(boundaries[end - 1].stage.as_ref()?.action, Action::Sum);
                // The kernel takes external slots in first-use order, with
                // local slots held in SSA rather than passed over the ABI.
                let mut operands = Vec::new();
                for (index, boundary) in boundaries.iter().enumerate().take(end).skip(start) {
                    let stage = boundary.stage.as_ref()?;
                    let valid = if reduce && index == end - 1 {
                        matches!(stage.action, Action::Sum)
                    } else {
                        matches!(stage.action, Action::Pointwise)
                    };
                    if !valid || !boundary.guards.is_empty() {
                        return None;
                    }
                    for &slot in &stage.operands {
                        if slot > index {
                            return None;
                        }
                        if slot <= start && !operands.contains(&slot) {
                            operands.push(slot);
                        }
                    }
                }
                fusions.push(Fusion {
                    start,
                    end,
                    function,
                    operands,
                    reduce,
                });
                previous_end = end;
            }
        }
        let mut fields = vec![(label, result)];
        if let Some(rest) = cursor.0.strip_prefix(FIELDS) {
            cursor.0 = rest;
            let total = cursor.number()?;
            if !(2..=MAX_FIELDS).contains(&total) {
                return None;
            }
            fields.clear();
            for _ in 0..total {
                let name = cursor.text()?;
                let slot = cursor.number()?;
                if name.is_empty() || slot >= count || fields.iter().any(|(n, _)| *n == name) {
                    return None;
                }
                fields.push((name, slot));
            }
            if fields[0] != (label, result) {
                return None;
            }
        }
        // Slots strictly inside a fused region have no materialized value.
        if fields.iter().any(|&(_, slot)| {
            fusions
                .iter()
                .any(|region| region.start < slot && slot < region.end)
        }) {
            return None;
        }
        let mut contracts = Vec::new();
        if !cursor.0.is_empty() {
            cursor.0 = cursor.0.strip_prefix(CONTRACTS)?;
            let clauses = cursor.number()?;
            if clauses == 0 || clauses > cursor.0.len() {
                return None;
            }
            contracts.try_reserve_exact(clauses).ok()?;
            for _ in 0..clauses {
                let ensures = match cursor.byte()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let slot = cursor.number()?;
                // Published slots stay materialized and are never reused.
                if ensures && !fields.iter().any(|&(_, field)| field == slot)
                    || !ensures && slot != 0
                {
                    return None;
                }
                let tag = cursor.byte()?;
                let param = cursor.wide()? as u64;
                let diagnostic = Diagnostic::decode(&mut cursor)?;
                let evaluation = match cursor.byte()? {
                    0 => None,
                    1 if ensures => Some(Diagnostic::decode(&mut cursor)?),
                    _ => return None,
                };
                contracts.push(Contract {
                    ensures,
                    slot,
                    tag,
                    param,
                    diagnostic,
                    evaluation,
                });
            }
        }
        if !cursor.0.is_empty() {
            return None;
        }
        Some(Self {
            element,
            vector,
            vector_len,
            result,
            label,
            fields,
            limit_message,
            limit_json,
            shape_error,
            input_error,
            inputs,
            boundaries,
            fusions,
            contracts,
        })
    }
}
