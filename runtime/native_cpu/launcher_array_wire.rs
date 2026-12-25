//! Private payload of an array launcher metadata object.
#![allow(dead_code)]
use super::wire::{Bounds, Cursor, Kind};

pub use super::wire::ARRAY_MAGIC as MAGIC;
/// Advertised by a launcher that decodes [`Action::Each`] and [`Action::Stack`].
pub const MAPS_FEATURE: &str = "array-maps";
/// Advertised by a launcher that knows [`ViewFactor::Entry`].
pub const ENTRY_AXES_FEATURE: &str = "entry-axes";
/// Advertised by a launcher that knows [`Layout::TOKEN`] and whose image has
/// `expf` and `logf`.
pub const FLOAT_MATH_FEATURE: &str = "f32-math";
/// Advertised by a launcher that knows [`AROUND`].
pub const NESTED_FEATURE: &str = "nested-results";
pub const DETAIL: &str = "\u{1f}native-launch-detail\u{1f}";
pub const FUSION: &[u8; 4] = b"FUSE";
/// Optional trailing section: a flat named record of published slots in
/// source field order. Its first field repeats the header's result/label.
pub const FIELDS: &[u8; 4] = b"FLDS";
/// Bound the published record so formatting cannot be amplified by metadata.
pub const MAX_FIELDS: usize = 64;
/// Optional trailing section after `FIELDS`: the text before each published
/// slot and after the last one, if the result has nested records or tuples.
pub const AROUND: &[u8; 4] = b"TEXT";
/// Optional last trailing section, after the others: top-level contract clauses
/// in declaration order.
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
    // 11 was the square-sum gradient; `Layout` runs every reverse pass.
    Reshape = 12,
    Slice = 13,
    SumAxis = 14,
    /// Checked leading prefix of a rank-one vector; no kernel.
    Take = 15,
    /// Checked F64 `exp` over a canonical dense operand.
    Exp = 16,
    // 17 was the full integer sort; `Layout` runs every ordering kernel.
    /// Gather one weight row per integer-valued F32 token ID.
    Embedding = 18,
    /// A kernel whose private buffers and extents `Layout` describes.
    Layout = 19,
    /// Another result of an earlier `Layout` stage, already computed.
    Result = 20,
    /// Run the stages up to `Stack` once per item of the source's first axis.
    Each = 21,
    /// Close a map, stacking one slot of every item.
    Stack = 22,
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
            12 => Self::Reshape,
            13 => Self::Slice,
            14 => Self::SumAxis,
            15 => Self::Take,
            16 => Self::Exp,
            18 => Self::Embedding,
            19 => Self::Layout,
            20 => Self::Result,
            21 => Self::Each,
            22 => Self::Stack,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    Fixed(usize),
    Axis(usize, usize),
    /// How many windows of `width` cells, `step` apart, fit in a vector slot.
    Windows {
        slot: usize,
        width: usize,
        step: usize,
    },
    /// The length of a vector slot, or a smaller limit.
    AtMost {
        slot: usize,
        limit: usize,
    },
}

impl Extent {
    fn decode(cursor: &mut Cursor<'_>) -> Option<Self> {
        match cursor.byte()? {
            0 => Some(Self::Fixed(cursor.wide()?)),
            1 => Some(Self::Axis(cursor.number()?, usize::from(cursor.byte()?))),
            2 => Some(Self::Windows {
                slot: cursor.number()?,
                width: cursor.wide()?,
                step: cursor.wide().filter(|&step| step != 0)?,
            }),
            3 => Some(Self::AtMost {
                slot: cursor.number()?,
                limit: cursor.wide()?,
            }),
            _ => None,
        }
    }

    /// The extent for these slot shapes; `None` for malformed metadata.
    pub fn resolve(&self, shapes: &[Vec<usize>]) -> Option<usize> {
        match *self {
            Self::Fixed(value) => Some(value),
            Self::Axis(slot, axis) => shapes.get(slot)?.get(axis).copied(),
            Self::Windows { slot, width, step } => {
                let len = *shapes.get(slot)?.first()?;
                Some(match len.checked_sub(width) {
                    Some(rest) => rest.checked_div(step)?.checked_add(1)?,
                    None => 0,
                })
            }
            Self::AtMost { slot, limit } => Some(limit.min(*shapes.get(slot)?.first()?)),
        }
    }
}

impl Extent {
    fn list(cursor: &mut Cursor<'_>) -> Option<Vec<Self>> {
        let count = cursor.number()?;
        if count > cursor.0.len() {
            return None;
        }
        (0..count).map(|_| Self::decode(cursor)).collect()
    }

    fn slot(&self) -> Option<usize> {
        match *self {
            Self::Fixed(_) => None,
            Self::Axis(slot, _) | Self::Windows { slot, .. } | Self::AtMost { slot, .. } => {
                Some(slot)
            }
        }
    }
}

/// An ordered shape check that runs before a `Layout` kernel allocates.
#[derive(Clone)]
pub enum Check<'a> {
    /// Fail as `bounds` with this detail if any extent is zero.
    Nonempty(Vec<Extent>, &'a str),
    /// The element count must be representable and within the array limit.
    Volume(Vec<Extent>),
    /// Bound the reduced axes, unless either shape is empty.
    Terms(Vec<Extent>, Vec<Extent>),
    /// Two vector operands must have equal lengths.
    Equal(usize, usize),
}

/// What the result cells of a `Layout` kernel hold.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cells {
    /// The program's own element type.
    #[default]
    Element = 0,
    /// Binary64 values in the 64-bit cells of an integer program.
    Real = 1,
    /// Rows of a key and its count.
    Counts = 2,
}

/// Everything a `Layout` kernel receives after its read-only operands. The
/// kernel derives strides from `extents` and checks every buffer length.
#[derive(Clone, Default)]
pub struct Layout<'a> {
    pub checks: Vec<Check<'a>>,
    /// Fresh zeroed private buffers, disjoint from each other and from every
    /// operand. The first `results` are published; the rest are scratch.
    pub buffers: Vec<Vec<Extent>>,
    pub results: usize,
    /// Trailing `i64` arguments.
    pub extents: Vec<Extent>,
    pub cells: Cells,
    /// The kernel returns how many leading rows of its one result it filled.
    pub measured: bool,
    /// How many indices each arithmetic site reports, in site order. One is
    /// printed as a number and two as `i=I, j=J`. `TOKEN` marks a site for bad
    /// token IDs instead, which is a `bounds` failure without an index. Only
    /// F32 programs have those.
    pub lanes: Vec<u8>,
}

impl<'a> Layout<'a> {
    /// Bound one kernel's metadata before allocating for it.
    pub const MAX_BUFFERS: usize = 4096;
    pub const TOKEN: u8 = 3;

    fn decode(cursor: &mut Cursor<'a>) -> Option<Self> {
        let checks = (0..cursor.byte()?)
            .map(|_| {
                Some(match cursor.byte()? {
                    1 => Check::Nonempty(Extent::list(cursor)?, cursor.text()?),
                    2 => Check::Volume(Extent::list(cursor)?),
                    3 => Check::Terms(Extent::list(cursor)?, Extent::list(cursor)?),
                    4 => Check::Equal(cursor.number()?, cursor.number()?),
                    _ => return None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let count = cursor.number()?;
        let results = cursor.number()?;
        if !(1..=count).contains(&results) || count > Self::MAX_BUFFERS {
            return None;
        }
        let buffers = (0..count)
            .map(|_| Extent::list(cursor).filter(|shape| shape.len() <= 8))
            .collect::<Option<Vec<_>>>()?;
        let extents = Extent::list(cursor)?;
        let cells = match cursor.byte()? {
            0 => Cells::Element,
            1 => Cells::Real,
            2 => Cells::Counts,
            _ => return None,
        };
        let measured = match cursor.byte()? {
            0 => false,
            1 if results == 1 && !buffers[0].is_empty() => true,
            _ => return None,
        };
        if matches!(cells, Cells::Counts) && buffers[0].len() != 2 {
            return None;
        }
        let sites = cursor.number()?;
        if sites > cursor.0.len() {
            return None;
        }
        let lanes = (0..sites)
            .map(|_| cursor.byte().filter(|&lanes| lanes <= Self::TOKEN))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            checks,
            buffers,
            results,
            extents,
            cells,
            measured,
            lanes,
        })
    }

    /// Every slot whose shape this layout reads.
    pub fn slots(&self) -> impl Iterator<Item = usize> {
        self.checks
            .iter()
            .flat_map(|check| match check {
                Check::Nonempty(shape, _) | Check::Volume(shape) => [shape.as_slice(), &[]],
                Check::Terms(shape, reduced) => [shape.as_slice(), reduced],
                // Both are operands, which every caller already counts.
                Check::Equal(..) => [&[] as &[Extent], &[]],
            })
            .chain([self.extents.as_slice()])
            .chain(self.buffers.iter().map(Vec::as_slice))
            .flatten()
            .filter_map(Extent::slot)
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
    pub layout: Option<Layout<'a>>,
    pub each: Option<Each<'a>>,
    pub arithmetic: Vec<(usize, Diagnostic<'a>)>,
    pub shape_error: Option<Diagnostic<'a>>,
}

#[derive(Clone)]
pub enum ViewAxis {
    Infer,
    Fixed(usize),
    Slot(usize, usize),
    Product(Vec<ViewFactor>),
    /// As [`ViewFactor::Entry`].
    Entry(String),
}

#[derive(Clone)]
pub enum ViewFactor {
    Fixed(usize),
    Slot(usize, usize),
    /// A dimension of the entry signature that no earlier slot has as an
    /// axis, such as `b` in `Vec F32 b*c`.
    Entry(String),
}

/// A cell axis of a map's result when there are no items.
pub enum EmptyAxis<'a> {
    Extent(Extent),
    /// A dimension of the entry signature.
    Entry(&'a str),
}

pub struct Each<'a> {
    /// The boundary of the `Stack` stage.
    pub end: usize,
    pub empty: Option<Vec<EmptyAxis<'a>>>,
    pub lifted: Option<Lifted<'a>>,
}

/// The same body over a block of items. Its first slot, `end + 1`, is the
/// block. It may read the slots that the first item left behind.
pub struct Lifted<'a> {
    /// Slots mapped by nested maps, whose first axis must not be empty.
    pub nested: Vec<usize>,
    /// The block's result, or an ordered slot that every item shares.
    pub result: usize,
    pub boundaries: Vec<Boundary<'a>>,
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
    /// Inclusive element bounds of a refined vector input, and its type name.
    pub vector_range: Option<(i64, i64, &'a str)>,
    pub result: usize,
    pub label: &'a str,
    /// Published `(name, slot)` pairs in source order. A single field is the
    /// header's `(label, result)`; more require the `FIELDS` section.
    pub fields: Vec<(&'a str, usize)>,
    /// What to print around the fields of a nested result.
    pub around: Option<Vec<&'a str>>,
    pub limit_message: &'a str,
    pub limit_json: &'a str,
    pub shape_error: Diagnostic<'a>,
    pub input_error: Diagnostic<'a>,
    pub inputs: Vec<Vec<&'a str>>,
    /// The bounds of the items of each input, if its type has them.
    pub bounds: Vec<Option<Bounds>>,
    pub boundaries: Vec<Boundary<'a>>,
    pub fusions: Vec<Fusion>,
    pub contracts: Vec<Contract<'a>>,
}

impl<'a> Each<'a> {
    fn decode(cursor: &mut Cursor<'a>, end: usize, element: Kind, vector: bool) -> Option<Self> {
        let flag = |cursor: &mut Cursor<'a>| match cursor.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let empty = if flag(cursor)? {
            let rank = cursor.byte()?;
            if rank > 7 {
                return None;
            }
            let axes = (0..rank).map(|_| {
                Some(if flag(cursor)? {
                    EmptyAxis::Entry(cursor.text()?)
                } else {
                    EmptyAxis::Extent(Extent::decode(cursor)?)
                })
            });
            Some(axes.collect::<Option<Vec<_>>>()?)
        } else {
            None
        };
        let lifted = if flag(cursor)? {
            let nested = cursor.number()?;
            if nested > cursor.0.len() {
                return None;
            }
            let nested = (0..nested)
                .map(|_| cursor.number().filter(|&slot| slot < end))
                .collect::<Option<Vec<_>>>()?;
            let result = cursor.number()?;
            let count = cursor.number()?;
            if count > cursor.0.len() || result > end.checked_add(1)?.checked_add(count)? {
                return None;
            }
            let boundaries = (0..count)
                .map(|_| {
                    let stage = Stage::decode(cursor, element, vector)?;
                    matches!(
                        stage.action,
                        Action::Pointwise
                            | Action::Exp
                            | Action::Matmul
                            | Action::SumAxis
                            | Action::SwapAxes
                            | Action::Reshape
                            | Action::Slice
                    )
                    .then_some(Boundary {
                        guards: vec![],
                        stage: Some(stage),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Lifted {
                nested,
                result,
                boundaries,
            })
        } else {
            None
        };
        Some(Self { end, empty, lifted })
    }
}

impl<'a> Stage<'a> {
    fn decode(cursor: &mut Cursor<'a>, element: Kind, vector: bool) -> Option<Self> {
        let action = Action::decode(cursor.byte()?)?;
        let index = cursor.number()?;
        let operands = if matches!(action, Action::Layout) {
            cursor.number()?
        } else {
            usize::from(cursor.byte()?)
        };
        if operands
            > match action {
                Action::Layout => cursor.0.len(),
                Action::Slice => 3,
                _ => 2,
            }
        {
            return None;
        }
        if matches!(action, Action::Slice) && operands != 3
            || matches!(
                action,
                Action::Exp | Action::Result | Action::Each | Action::Stack
            ) && operands != 1
            || matches!(action, Action::Embedding) && operands != 2
            || matches!(action, Action::Reshape | Action::Flatten | Action::Take) && operands != 0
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
                                3 => Some(ViewFactor::Entry(cursor.text()?.to_owned())),
                                _ => None,
                            })
                            .collect::<Option<Vec<_>>>()?;
                        Some(ViewAxis::Product(factors))
                    }
                    4 => Some(ViewAxis::Entry(cursor.text()?.to_owned())),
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
        let layout = if matches!(action, Action::Layout) {
            Some(Layout::decode(cursor)?)
        } else {
            None
        };
        let each = if matches!(action, Action::Each) {
            Some(Each::decode(cursor, operands[0], element, vector)?)
        } else {
            None
        };
        let count = if layout.is_some() {
            cursor.number()?
        } else {
            usize::from(cursor.byte()?)
        };
        if count > if layout.is_some() { cursor.0.len() } else { 2 } {
            return None;
        }
        if let Some(layout) = &layout {
            let checked = layout.checks.iter().all(|check| match check {
                Check::Equal(a, b) => operands.contains(a) && operands.contains(b),
                _ => true,
            });
            if layout.lanes.len() != count
                || !checked
                || element != Kind::F32 && layout.lanes.contains(&Layout::TOKEN)
                || !(vector && element == Kind::I64) && layout.cells != Cells::Element
            {
                return None;
            }
        }
        let arithmetic = (0..count)
            .map(|_| Some((cursor.number()?, Diagnostic::decode(cursor)?)))
            .collect::<Option<Vec<_>>>()?;
        let shape_error = match cursor.byte()? {
            0 => None,
            1 => Some(Diagnostic::decode(cursor)?),
            _ => return None,
        };
        Some(Self {
            action,
            index,
            operands,
            axes,
            reshape,
            count: prefix,
            layout,
            each,
            arithmetic,
            shape_error,
        })
    }
}

impl<'a> Array<'a> {
    pub fn decode(bytes: &'a [u8]) -> Option<Self> {
        let mut cursor = Cursor(bytes.strip_prefix(MAGIC)?);
        let element = Kind::decode(cursor.byte()?)?;
        if !matches!(element, Kind::I64 | Kind::F32 | Kind::F64) {
            return None;
        }
        let mut vector_range = None;
        let mut bounded = false;
        let (vector, vector_len) = match cursor.byte()? {
            0 => (false, None),
            1 => (true, None),
            2 => (true, Some(cursor.wide()?)),
            3 if element == Kind::I64 => {
                let len = match cursor.byte()? {
                    0 => None,
                    1 => Some(cursor.wide()?),
                    _ => return None,
                };
                let (lo, hi) = cursor.bounds()?;
                vector_range = Some((lo, hi, cursor.text()?));
                (true, len)
            }
            4 if element == Kind::I64 => {
                bounded = true;
                (false, None)
            }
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
        let bounds = if bounded {
            let bounds = inputs.iter().map(|_| match cursor.byte()? {
                0 => Some(None),
                1 => cursor.bounds().map(Some),
                _ => None,
            });
            // One encoding for each program.
            (bounds.collect::<Option<Vec<_>>>()).filter(|all| all.iter().any(Option::is_some))?
        } else {
            vec![None; input_count]
        };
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
                Some(Stage::decode(&mut cursor, element, vector)?)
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
        tape_order(&boundaries, &fusions)?;
        intervals(&boundaries)?;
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
        let mut around = None;
        if let Some(rest) = cursor.0.strip_prefix(AROUND) {
            cursor.0 = rest;
            if cursor.number()? != fields.len() + 1 {
                return None;
            }
            let texts = (0..=fields.len()).map(|_| cursor.text().filter(|text| !text.is_empty()));
            around = Some(texts.collect::<Option<Vec<_>>>()?);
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
            vector_range,
            result,
            label,
            fields,
            around,
            limit_message,
            limit_json,
            shape_error,
            input_error,
            inputs,
            bounds,
            boundaries,
            fusions,
            contracts,
        })
    }
}

/// Every map closes at the stage it names, inside the map around it.
fn intervals(boundaries: &[Boundary<'_>]) -> Option<()> {
    let mut open = Vec::new();
    for (index, boundary) in boundaries.iter().enumerate() {
        let Some(stage) = &boundary.stage else { break };
        if let Some(each) = &stage.each {
            let limit = open.last().map_or(boundaries.len() - 1, |&(_, end)| end);
            if each.end <= index || each.end >= limit {
                return None;
            }
            open.push((index, each.end));
        } else if open.last().is_some_and(|&(_, end)| end == index)
            != matches!(stage.action, Action::Stack)
        {
            return None;
        } else if matches!(stage.action, Action::Stack) {
            let (start, _) = open.pop()?;
            if stage.operands[0] != start || stage.index > index {
                return None;
            }
        }
    }
    open.is_empty().then_some(())
}

/// Check what a `Layout` stage may observe. Each operand, and each slot whose
/// extents it reads, must exist before the stage and must have been
/// materialized rather than kept inside a fused region. An extra result must
/// name an earlier stage that computed it. A reverse pass therefore cannot
/// read a primal that was never retained.
fn tape_order(boundaries: &[Boundary<'_>], fusions: &[Fusion]) -> Option<()> {
    let hidden = |slot: usize| {
        fusions
            .iter()
            .any(|region| region.start < slot && slot < region.end)
    };
    for (index, boundary) in boundaries.iter().enumerate() {
        let Some(stage) = &boundary.stage else { break };
        if let Some(layout) = &stage.layout
            && stage
                .operands
                .iter()
                .copied()
                .chain(layout.slots())
                .any(|slot| slot > index || hidden(slot))
        {
            return None;
        }
        if matches!(stage.action, Action::Result) {
            let source = boundaries[..index].get(stage.index)?.stage.as_ref()?;
            if stage.operands[0] >= source.layout.as_ref()?.results {
                return None;
            }
        }
    }
    Some(())
}
