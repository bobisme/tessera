//! Operations of the general value profile, where a variant, Result, Option or
//! product may hold any admitted lane, including owned String and collections.
use super::{
    super::{Interpolation, Sum, repetition::Repetition},
    aggregate::Lane,
    layouts::Layouts,
    sequence::{self, Cell, REFUSED},
    *,
};
use crate::{
    FailureClass,
    composite::scalars::{TextOp, origins, tables::TableOp},
    native_ssa::rows::Helper as RowsHelper,
    native_ssa::text::Helper as TextHelper,
};

/// A rank-one extent that only the value knows: `(argument, extent, site)`.
/// The argument is an index into the constructor's arguments, or zero.
pub(super) type Extent = (usize, i64, SiteId);

#[derive(Clone)]
pub(super) enum Operation<'a> {
    /// An aggregate operation after checking the listed run-time extents. The
    /// list is empty if the checks of the step compare them.
    Checked(Vec<Extent>),
    /// `Continue` or `Stop` around a value, which is not copied.
    Transition(bool),
    /// A literal of pairs of Int, or of Bool, as interleaved words.
    Literal {
        items: &'a [usize],
        cell: Cell,
        allocation: (FunctionId, SiteId),
        invalid: SiteId,
    },
    ToRange {
        bounds: (i64, i64),
        outside: SiteId,
    },
    /// Structural equality: one comparison for each lane of the common shape.
    /// The lanes of an inactive alternative are inert, so they compare equal.
    Equal {
        rhs: usize,
        negate: bool,
        shape: aggregate::Shape,
        lanes: Vec<Same>,
    },
    /// The quotient by the operand, or the name of the reason it has none.
    /// Where an Int stops if the quotient does not fit. An I64 has a value
    /// for that.
    QuotientResult(usize, Option<SiteId>),
    Trim {
        callee: FunctionId,
        invalid: SiteId,
    },
    SliceBytes {
        callee: FunctionId,
        range: [usize; 2],
        invalid: SiteId,
    },
    /// The nearest finite F64 to a decimal spelling, if any.
    RealFromDecimal {
        callee: FunctionId,
        invalid: SiteId,
    },
    Interpolate {
        parts: Vec<Part<'a>>,
        concat: FunctionId,
        /// Appends to the first part in place if it is a String that nothing
        /// reads again, or to an empty text if every part is a text already.
        extend: Option<FunctionId>,
        refused: SiteId,
    },
    /// The concatenation of a static list of sequences. It extends the first
    /// one in place when nothing reads that again.
    Concat(Concat<'a>),
    /// The checked sum or product of a sequence of numbers.
    Reduce {
        /// Whether the total has to stay a U8.
        narrow: bool,
        cell: Cell,
        ty: Type,
        op: Math,
        overflow: SiteId,
        invalid: SiteId,
    },
    MapErr {
        input: usize,
        mapper: &'a Block,
    },
    Repeat(Repeat<'a>),
    Bytes(byte_values::Operation),
    Sort(sorting::Sort),
    Elementwise(elementwise::Elementwise),
    Codec(codecs::Operation),
    Order(comparisons::Order),
    Cellwise(comparisons::Cellwise),
    Zip(Zip),
    Join(Join),
    RuneIds(rune_ids::RuneIds),
    BadOffset(BadOffset),
    Matrix(matrices::Operation<'a>),
}

#[derive(Clone)]
pub(super) struct Concat<'a> {
    pub(super) parts: Vec<usize>,
    /// The items of the parts that are written in place.
    pub(super) items: Vec<Option<&'a [usize]>>,
    /// Their layout, and the site of a write that finds no row.
    pub(super) rows: Option<(FunctionId, usize, SiteId)>,
    /// Copies every part of an Int sequence when no owner can be taken.
    pub(super) flatten: Option<sequence::Flatten<'a>>,
    pub(super) refused: SiteId,
}

/// How two values of one lane compare. The kind decides this at compile time:
/// a sequence of map entries may share a table's block, index included, so a
/// block cannot say whether its order matters.
#[derive(Clone, Copy)]
pub(super) enum Same {
    /// Tags and immediate scalars.
    Word,
    /// The site reports invalid UTF-8.
    Text(FunctionId, SiteId),
    /// Sequences in order, or tables by key.
    Buffer(FunctionId),
    /// The same for values of any depth, whose comparison may need memory. The
    /// site reports a refusal.
    Deep(FunctionId, SiteId),
    /// The errors of two I/O failures, which may differ in their places.
    Error,
}

/// A value that the runtime formats from a copy in a row of its own.
#[derive(Clone)]
pub(super) struct Show {
    pub(super) slot: usize,
    pub(super) row: concurrency::Message,
    /// Its layout, as a constant of the program.
    pub(super) layout: String,
    pub(super) callee: FunctionId,
    /// Where the invocation reports a text that it cannot write, if it holds
    /// I/O failures.
    pub(super) host: Option<SiteId>,
}

#[derive(Clone)]
pub(super) enum Part<'a> {
    Literal(&'a str),
    Text(usize),
    Format(FunctionId, usize),
    /// The text of an I/O failure; the site reports an invalid one.
    Error(FunctionId, SiteId, usize),
    /// Any other value; the runtime writes it.
    Show(Show),
}

impl Part<'_> {
    /// Whether it needs no formatting.
    pub(super) fn is_text(&self) -> bool {
        matches!(self, Self::Literal(_) | Self::Text(_))
    }

    /// The value that it shows.
    pub(super) fn slot(&self) -> Option<usize> {
        match self {
            Self::Literal(_) => None,
            Self::Text(slot) | Self::Format(_, slot) | Self::Error(.., slot) => Some(*slot),
            Self::Show(show) => Some(show.slot),
        }
    }
}

/// What an ordered loop does with the result of its body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Advance {
    /// The next state.
    State,
    /// A stop flag and the next state.
    Transition,
    /// Ok holds the next state. Err leaves the loop.
    Try,
}

/// Pairs of the items of two sequences with one origin.
#[derive(Clone, Copy)]
pub(super) struct Zip {
    pub(super) sides: [(usize, Cell); 2],
    /// The cell of a pair, and what allocates them.
    pub(super) output: (Cell, FunctionId, SiteId),
    pub(super) unequal: SiteId,
    pub(super) invalid: SiteId,
}

/// Each left row with every right row of its key.
#[derive(Clone, Copy)]
pub(super) struct Join {
    pub(super) callee: FunctionId,
    pub(super) right: usize,
    /// The layout of the rows of the result.
    pub(super) item: usize,
    /// The lanes of a composite key, or zero.
    pub(super) key: usize,
    /// Whether a left row without a match stays.
    pub(super) optional: bool,
    pub(super) refused: SiteId,
}

#[derive(Clone, Copy)]
pub(super) struct Repeat<'a> {
    /// The source items, or `None` when the source is a count.
    pub(super) items: Option<(Items, usize)>,
    pub(super) negative: Option<SiteId>,
    /// The callback's state slot and the seed.
    pub(super) state: Option<(usize, usize)>,
    pub(super) advance: Advance,
    /// Exhausting the count returns Err(state) and stopping returns Ok(state).
    pub(super) fuel: bool,
    /// Where a scan stores each state: the cell, and what allocates them.
    pub(super) output: Option<(Cell, FunctionId, SiteId)>,
    pub(super) segments: Option<Segments>,
    pub(super) body: &'a Block,
    pub(super) invalid: SiteId,
}

/// What a loop takes its items from.
#[derive(Clone, Copy)]
pub(super) enum Items {
    Cells(Cell),
    /// The rows of a matrix, or the arrays of one of a higher rank.
    Rows(matrices::Row),
}

/// The loop starts again from its seed at each offset.
#[derive(Clone, Copy)]
pub(super) struct Segments {
    pub(super) offsets: usize,
    /// The output has the last state of each segment instead of every state.
    pub(super) reduce: bool,
    pub(super) wrong: SiteId,
}

/// `badSegmentOffset`, with the cell of the items.
#[derive(Clone, Copy)]
pub(super) struct BadOffset {
    pub(super) offsets: usize,
    pub(super) cell: Cell,
    pub(super) invalid: SiteId,
}

/// How the extents that a type fixes are compared with a value.
enum Extents {
    Proved,
    /// The value is a vector, so its length is all there is to compare.
    Own(i64),
    /// They lie inside the value. `Plan::step_checks` plans the comparisons.
    Nested,
}

fn extents(expected: &Kind, actual: &Kind) -> Extents {
    if extents::proves(expected, actual) {
        return Extents::Proved;
    }
    match (expected, actual) {
        (Kind::Dense(_, expected), Kind::Dense(..)) => match expected.as_ref() {
            [Some(extent)] => i64::try_from(*extent).map_or(Extents::Nested, Extents::Own),
            _ => Extents::Nested,
        },
        _ => Extents::Nested,
    }
}

/// Whether reading `source` as `result` keeps the storage it already has.
pub(super) fn shares_cells(result: &Kind, source: &Kind) -> bool {
    result.accepts(source)
        || match (result, source) {
            (Kind::Seq(item), Kind::Dense(cell, shape)) => {
                shape.len() == 1 && (item == cell || item.whole() && cell.whole())
            }
            // `canonical` gives the rows of both one layout.
            (Kind::Seq(a), Kind::Seq(b)) | (Kind::Option(a), Kind::Option(b)) => shares_cells(a, b),
            (Kind::Result(a, b), Kind::Result(c, d))
            | (Kind::Transition(a, b), Kind::Transition(c, d)) => {
                shares_cells(a, c) && shares_cells(b, d)
            }
            (Kind::Tuple(a), Kind::Tuple(b)) => {
                a.iter().zip(b.iter()).all(|(a, b)| shares_cells(a, b))
            }
            (Kind::Record(a), Kind::Record(b)) => a
                .iter()
                .zip(b.iter())
                .all(|((_, a), (_, b))| shares_cells(a, b)),
            _ => false,
        }
}

fn show(
    slot: usize,
    kind: &Kind,
    step: &Step,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Show, ExecutionFailure> {
    let name = step.op.name();
    let refuse = |why: &str| {
        let message = format!("native SSA does not support scalar operation '{name}': {why}");
        let mut failure = unsupported(name, message);
        failure.declaration = origin.operation.clone().map(Box::new);
        failure.call = origin.inlined_at.first().cloned().map(Box::new);
        failure
    };
    let unshown = || refuse(&format!("the runtime cannot write the text of {kind}"));
    let layout = super::flat_launcher::text_layout(kind, layouts).map_err(|_| unshown())?;
    let item = concurrency::item(layouts, std::slice::from_ref(kind)).map_err(refuse)?;
    let site = |module: &mut Module, class, message| {
        sequence::site(module, origin, class, name, Some(message))
    };
    let row = concurrency::Message {
        item,
        refused: site(module, FailureClass::HostAbort, REFUSED)?,
        invalid: site(module, FailureClass::Diagnostic, sequence::INVALID_CURSOR)?,
    };
    let (callee, host) = if layout.needs_host() {
        let (callee, failure) = effects::show(origin, name, module, contracts)?;
        (callee, Some(failure))
    } else {
        (rows::declare(RowsHelper::Show, module, contracts)?, None)
    };
    let layout = codecs::constant(&layout).ok_or_else(unshown)?;
    Ok(Show {
        slot,
        row,
        layout,
        callee,
        host,
    })
}

pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    shape_of: &dyn Fn(&Kind) -> Result<aggregate::Shape, &'static str>,
    layouts: &Layouts<'_>,
    lengths: &super::elementwise::Lazy<'_>,
    concat: Option<super::parts::Parts<'a>>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    let input = &plan.slots[step.src];
    let result = &plan.slots[index + 1];
    let name = step.op.name();
    let refuse = |why: &str| {
        let mut failure = unsupported(
            name,
            format!("native SSA does not support scalar operation '{name}': {why}"),
        );
        failure.declaration = origin.operation.clone().map(Box::new);
        failure.call = origin.inlined_at.first().cloned().map(Box::new);
        failure
    };
    let site = |module: &mut Module, class, message: Option<&str>| {
        sequence::site(module, origin, class, name, message)
    };
    let invalid_text = |module: &mut Module| {
        let message = Some("invalid UTF-8 runtime input");
        site(module, FailureClass::Precondition, message)
    };
    let text = |helper: TextHelper, module: &mut Module, contracts: &mut Contracts| {
        helper.declare(module, contracts).map_err(invalid_ssa)
    };
    let invalid = |module: &mut Module| {
        let message = Some(sequence::INVALID_CURSOR);
        site(module, FailureClass::Diagnostic, message)
    };
    if let Some(parts) = concat {
        if parts.slots.is_empty() {
            return Ok(None);
        }
        let flatten = sequence::is_nested(result)
            .then(|| sequence::flatten(plan, step, origin, layouts, module, contracts))
            .transpose()?
            .flatten();
        let rows = match layouts.cell(parts.kind) {
            Some(Cell::Row(item)) if parts.items.iter().any(Option::is_some) => Some((
                rows::declare(RowsHelper::Grow, module, contracts)?,
                item,
                invalid(module)?,
            )),
            _ => None,
        };
        return Ok(Some(Operation::Concat(Concat {
            parts: parts.slots,
            items: parts.items,
            rows,
            flatten,
            refused: site(module, FailureClass::HostAbort, Some(REFUSED))?,
        })));
    }
    let matrix = matrices::operation(plan, step, index, origin, layouts, module, contracts)?;
    if let Some(matrix) = matrix {
        return Ok(Some(Operation::Matrix(matrix)));
    }
    Ok(Some(match &step.op {
        ScalarOp::Ascribe(..) if result.accepts(input) && result.has_shape() => {
            match extents(result, input) {
                Extents::Proved => return Ok(None),
                Extents::Own(extent) => {
                    let site = site(module, FailureClass::Precondition, None)?;
                    Operation::Checked(vec![(0, extent, site)])
                }
                Extents::Nested => Operation::Checked(vec![]),
            }
        }
        ScalarOp::Construct(ctor, args) if !ctor.checked_payload.is_empty() => {
            let fields = args.iter().zip(&ctor.checked_payload);
            let fields: Vec<_> = fields
                .map(|(&arg, expected)| extents(expected, &plan.slots[arg]))
                .collect();
            let mut checks = Vec::new();
            // One nested payload moves every comparison there, in order.
            if !fields.iter().any(|field| matches!(field, Extents::Nested)) {
                for (at, field) in fields.iter().enumerate() {
                    if let &Extents::Own(extent) = field {
                        checks.push((at, extent, site(module, FailureClass::Precondition, None)?));
                    }
                }
            }
            Operation::Checked(checks)
        }
        ScalarOp::RecordUpdate(updates) => {
            let proved = updates.iter().all(|(key, slot)| {
                let (_, field) = input.field(key).expect("typed update");
                extents::proves(field, &plan.slots[*slot])
            });
            if proved {
                return Ok(None);
            }
            Operation::Checked(vec![])
        }
        ScalarOp::Collection(items)
            if let Some(cell @ (Cell::Pair | Cell::Bool)) = layouts.cell(result)
                && items.iter().all(|&item| cell.accepts(&plan.slots[item])) =>
        {
            Operation::Literal {
                items,
                cell,
                allocation: sequence::allocation(step, origin, module, contracts)?,
                invalid: invalid(module)?,
            }
        }
        ScalarOp::Transition { stop } => Operation::Transition(*stop),
        &ScalarOp::Origin(origins::Op::Join(kind, right)) => {
            let side = |slot: usize| layouts.cell(&plan.slots[slot]).ok_or_else(|| refuse(PAIRS));
            let key = |slot: usize| match &plan.slots[slot] {
                Kind::Seq(row) if let Kind::Tuple(row) = &**row => {
                    layouts.composite_key(&row[0]).map_err(refuse)
                }
                _ => Err(refuse(PAIRS)),
            };
            let (key, other) = (key(step.src)?, key(right)?);
            if key != other {
                return Err(refuse("native joins need keys of one layout"));
            }
            let callee = match (side(step.src)?.is_words(), side(right)?.is_words()) {
                (false, false) => RowsHelper::Match,
                (true, false) => RowsHelper::MatchLeftInts,
                (false, true) => RowsHelper::MatchRightInts,
                (true, true) => RowsHelper::MatchInts,
            };
            let Some(Cell::Row(item)) = layouts.cell(result) else {
                return Err(refuse(PAIRS));
            };
            let message = Some("cannot allocate joined rows");
            Operation::Join(Join {
                callee: rows::declare(callee, module, contracts)?,
                right,
                item,
                key: key.map_or(0, |key| key.len()),
                optional: kind == origins::JoinKind::Left,
                refused: site(module, FailureClass::ResourceLimit, message)?,
            })
        }
        &ScalarOp::Origin(origins::Op::ZipAligned(right)) => {
            let side = |slot: usize| {
                let cell = layouts.cell(&plan.slots[slot]);
                Ok::<_, ExecutionFailure>((slot, cell.ok_or_else(|| refuse(PAIRS))?))
            };
            let sides = [side(step.src)?, side(right)?];
            let cell = layouts.cell(result).ok_or_else(|| refuse(PAIRS))?;
            let (allocate, refused) =
                sequence::storage(cell, step, origin, layouts, module, contracts)?;
            // The types prove this too: both sides come from one set of rows.
            let message = Some("aligned sequences disagree on length");
            Operation::Zip(Zip {
                sides,
                output: (cell, allocate, refused),
                unequal: site(module, FailureClass::Precondition, message)?,
                invalid: invalid(module)?,
            })
        }
        &ScalarOp::Text(TextOp::BadSegmentOffset, [Some(offsets), _]) => {
            Operation::BadOffset(BadOffset {
                offsets,
                cell: layouts.cell(input).ok_or_else(|| refuse(ITEMS))?,
                invalid: invalid(module)?,
            })
        }
        ScalarOp::Unary(op @ (Unary::ToRange(..) | Unary::ToU8 | Unary::ToRune))
            if input.whole() =>
        {
            let bounds = match *op {
                Unary::ToRange(min, max) => (min, max),
                Unary::ToRune => super::super::runtime::SCALARS,
                _ => super::super::runtime::U8_RANGE,
            };
            let message = match op {
                Unary::ToU8 => super::super::runtime::OUTSIDE_U8.into(),
                _ => super::super::runtime::range_message(bounds),
            };
            Operation::ToRange {
                bounds,
                outside: site(module, step.op.failure_class(), Some(&message))?,
            }
        }
        ScalarOp::Unary(Unary::ToInt | Unary::ToI64) if input.whole() => Operation::Checked(vec![]),
        &ScalarOp::Binary(op @ (Binary::Equal | Binary::Unequal), rhs)
            if scalar_type(input).is_none() && !matches!(input, Kind::Rune | Kind::String) =>
        {
            let other = &plan.slots[rhs];
            let Some(common) = input.joined(other) else {
                return Ok(None);
            };
            let shape = shape_of(&common).map_err(refuse)?;
            let deep = layouts.deep(&shape);
            let mut lanes = Vec::new();
            shape.lanes(&mut |ty, lane| lanes.push((ty, lane)));
            let lanes = lanes
                .into_iter()
                .map(|(ty, lane)| {
                    Ok(match ty {
                        _ if lane == Lane::Stream => {
                            return Err(refuse("streams are not compared"));
                        }
                        _ if lane == Lane::Error => Same::Error,
                        Type::BYTES => Same::Buffer(
                            crate::native_ssa::bytes::Helper::Same
                                .declare(module, contracts)
                                .map_err(invalid_ssa)?,
                        ),
                        Type::ROWS => {
                            let table = matches!(lane, Lane::Rows { table: true, .. });
                            let helper = match (table, deep) {
                                (true, false) => RowsHelper::Equal,
                                (false, false) => RowsHelper::Same,
                                (true, true) => RowsHelper::EqualDeep,
                                (false, true) => RowsHelper::SameDeep,
                            };
                            let callee = rows::declare(helper, module, contracts)?;
                            if deep {
                                let refused =
                                    site(module, FailureClass::HostAbort, Some(sequence::REFUSED))?;
                                Same::Deep(callee, refused)
                            } else {
                                Same::Buffer(callee)
                            }
                        }
                        Type::TEXT => Same::Text(
                            text(TextHelper::Compare, module, contracts)?,
                            invalid_text(module)?,
                        ),
                        // Every span holds normalized words: Int, 0/1 or pairs.
                        sequence::BUFFER => {
                            let helper = sequence::Helper::Same;
                            Same::Buffer(sequence::declare(helper, module, contracts)?)
                        }
                        _ => Same::Word,
                    })
                })
                .collect::<Result<_, ExecutionFailure>>()?;
            Operation::Equal {
                rhs,
                negate: matches!(op, Binary::Unequal),
                shape,
                lanes,
            }
        }
        &ScalarOp::Binary(Binary::QuotientResult, rhs) => {
            let beyond = match result {
                Kind::Result(ok, _) => ok.beyond().instead(),
                _ => None,
            };
            let limit = beyond.map(|(class, words)| site(module, class, Some(words)));
            Operation::QuotientResult(rhs, limit.transpose()?)
        }
        ScalarOp::Text(TextOp::Reduce(op), _)
            // The cells of a matrix are one sequence, in the order of `run`.
            if let (Some(cell), Some(ty)) = (
                match matrices::parts(input) {
                    Some((cell, _)) => layouts.cell(&matrices::cells(cell)),
                    None => layouts.cell(input),
                },
                scalar_type(input.cell()),
            )
                && ty != Type::BOOL =>
        {
            let narrow = *input.cell() == Kind::U8;
            let beyond = (ty == Type::I64 && !narrow).then(|| input.beyond().instead()).flatten();
            let message = match beyond {
                Some((_, words)) => Some(format!("{words}{}", sequence::AT_INDEX)),
                None => narrow.then(|| super::super::value_ops::u8_total(*op, sequence::AT_INDEX)),
            };
            let class = beyond.map_or(step.op.failure_class(), |(class, _)| class);
            Operation::Reduce {
                narrow,
                cell,
                ty,
                op: match op {
                    Binary::Mul => Math::Mul,
                    _ => Math::Add,
                },
                overflow: site(module, class, message.as_deref())?,
                invalid: invalid(module)?,
            }
        }
        ScalarOp::Text(TextOp::Schema(_) | TextOp::Table(TableOp::SerializeSorted), _) => {
            return Ok(
                codecs::operation(plan, step, index, origin, layouts, module, contracts)?
                    .map(Operation::Codec),
            );
        }
        ScalarOp::Text(TextOp::Trim, _) if *input == Kind::String => Operation::Trim {
            callee: text(TextHelper::Trim, module, contracts)?,
            invalid: invalid_text(module)?,
        },
        ScalarOp::Text(TextOp::RealFromDecimal, _) if *input == Kind::String => {
            Operation::RealFromDecimal {
                callee: text(TextHelper::Real, module, contracts)?,
                invalid: invalid_text(module)?,
            }
        }
        ScalarOp::Text(TextOp::SliceBytes, [Some(start), Some(end)]) if *input == Kind::String => {
            Operation::SliceBytes {
                callee: text(TextHelper::Slice, module, contracts)?,
                range: [*start, *end],
                invalid: invalid_text(module)?,
            }
        }
        ScalarOp::Interpolate(parts) => {
            let mut shown = Vec::with_capacity(parts.len());
            for part in parts {
                let slot = match part {
                    Interpolation::Text(text) => {
                        shown.push(Part::Literal(text));
                        continue;
                    }
                    Interpolation::Value(slot) => *slot,
                };
                let mut around = None;
                let helper = match &plan.slots[slot] {
                    Kind::String => {
                        shown.push(Part::Text(slot));
                        continue;
                    }
                    Kind::Rune => RowsHelper::FormatRune,
                    Kind::Bool => RowsHelper::FormatBool,
                    Kind::F32 => RowsHelper::FormatF32,
                    Kind::Real => RowsHelper::FormatReal,
                    kind if kind.whole() => RowsHelper::FormatInt,
                    Kind::Timestamp => {
                        around = Some(["Timestamp(", "ns)"]);
                        RowsHelper::FormatInt
                    }
                    Kind::IoError | Kind::RandomSeedError if layouts.host() => {
                        let (callee, failure) =
                            effects::error_text(origin, step.op.name(), module, contracts)?;
                        shown.push(Part::Error(callee, failure, slot));
                        continue;
                    }
                    kind => {
                        shown.push(Part::Show(show(
                            slot, kind, step, origin, layouts, module, contracts,
                        )?));
                        continue;
                    }
                };
                let text = Part::Format(rows::declare(helper, module, contracts)?, slot);
                match around {
                    Some([before, after]) => {
                        shown.extend([Part::Literal(before), text, Part::Literal(after)]);
                    }
                    None => shown.push(text),
                }
            }
            let parts = shown;
            let extend = (matches!(parts[..], [Part::Text(_), _, ..])
                || parts.iter().all(Part::is_text))
            .then(|| text(TextHelper::Extend, module, contracts))
            .transpose()?;
            Operation::Interpolate {
                parts,
                extend,
                concat: rows::declare(RowsHelper::Concat, module, contracts)?,
                refused: site(module, FailureClass::HostAbort, Some(REFUSED))?,
            }
        }
        ScalarOp::MapErr { input, mapper } => Operation::MapErr {
            input: *input,
            mapper,
        },
        ScalarOp::TryFold {
            seed,
            arguments: [state, item],
            body,
        } => {
            let Some(cell) = layouts.cell(input) else {
                return Err(refuse(ITEMS));
            };
            Operation::Repeat(Repeat {
                items: Some((Items::Cells(cell), *item)),
                negative: None,
                state: Some((*state, *seed)),
                advance: Advance::Try,
                fuel: false,
                output: None,
                segments: None,
                body,
                invalid: invalid(module)?,
            })
        }
        ScalarOp::Repeat(repeat)
            if matches!(
                repeat.kind,
                Repetition::Fold
                    | Repetition::Scan
                    | Repetition::Iterate
                    | Repetition::FoldWhile
                    | Repetition::LoopFuel
                    | Repetition::For
                    | Repetition::SegmentScan
                    | Repetition::SegmentReduce
            ) =>
        {
            let state = repeat.state.zip(repeat.seed);
            let advance = if repeat.kind.takes_transition() {
                Advance::Transition
            } else {
                Advance::State
            };
            let (items, negative) = if input.whole() {
                let what = if repeat.kind == Repetition::LoopFuel {
                    "loopFuel budget must be nonnegative"
                } else {
                    "iterate count must be nonnegative"
                };
                let class = FailureClass::Precondition;
                (None, Some(site(module, class, Some(what))?))
            } else {
                let row = matrices::row(input, step, origin, layouts, module, contracts)?;
                let items = match row {
                    Some(row) => Items::Rows(row),
                    None => Items::Cells(layouts.cell(input).ok_or_else(|| refuse(ITEMS))?),
                };
                (Some((items, repeat.item.expect("typed loop item"))), None)
            };
            let segments = match repeat.offsets {
                Some(offsets) => {
                    let message = Some("expected valid segment offsets");
                    Some(Segments {
                        offsets,
                        reduce: repeat.kind == Repetition::SegmentReduce,
                        wrong: site(module, FailureClass::Precondition, message)?,
                    })
                }
                None => None,
            };
            let output = if repeat.kind == Repetition::Scan || segments.is_some() {
                let cell = layouts.cell(result).ok_or_else(|| refuse(STATES))?;
                let (allocate, refused) =
                    sequence::storage(cell, step, origin, layouts, module, contracts)?;
                Some((cell, allocate, refused))
            } else {
                None
            };
            Operation::Repeat(Repeat {
                items,
                negative,
                state,
                advance,
                fuel: repeat.kind == Repetition::LoopFuel,
                output,
                segments,
                body: &repeat.body,
                invalid: invalid(module)?,
            })
        }
        _ => {
            let sort = sorting::operation(plan, step, origin, layouts, module, contracts)?;
            if let Some(sort) = sort {
                return Ok(Some(Operation::Sort(sort)));
            }
            let each = elementwise::operation(
                plan, step, index, origin, layouts, lengths, module, contracts,
            )
            .map_err(|why| refuse(&why))?;
            if let Some(each) = each {
                return Ok(Some(Operation::Elementwise(each)));
            }
            let compared = comparisons::operation(
                plan, step, index, origin, shape_of, layouts, &refuse, module, contracts,
            )?;
            if let Some(op) = compared {
                return Ok(Some(match op {
                    comparisons::Operation::Order(order) => Operation::Order(order),
                    comparisons::Operation::Cellwise(cells) => Operation::Cellwise(cells),
                }));
            }
            if let Some(ids) = rune_ids::operation(plan, step, origin, module, contracts)? {
                return Ok(Some(Operation::RuneIds(ids)));
            }
            let op = byte_values::operation(plan, step, origin, module, contracts)?;
            return Ok(op.map(Operation::Bytes));
        }
    }))
}

const ITEMS: &str =
    "loops traverse Seq values of Int, Bool, Rune, String or pairs of Int, Rune and String";

const PAIRS: &str = "native builds cannot store the items of these rows";

const STATES: &str = "native builds cannot store the states of this scan in a sequence";

/// Whether the step joins values from several paths, so that each owned lane
/// of its result, or of its loop state, needs an independent owner.
pub(super) fn joins(op: &ScalarOp) -> bool {
    matches!(
        op,
        ScalarOp::Select { .. }
            | ScalarOp::Match(_)
            | ScalarOp::Boundary(_)
            | ScalarOp::MapErr { .. }
            | ScalarOp::TryFold { .. }
            | ScalarOp::Repeat(_)
            | ScalarOp::WithFile { .. }
            | ScalarOp::Task(crate::modules::TaskOp::Scope, _)
            | ScalarOp::Channel(crate::modules::ChannelOp::Send, _)
            | ScalarOp::Sum(Sum::GetOr(_))
            | ScalarOp::Text(TextOp::GetOr, _)
    ) || matches!(op, ScalarOp::TaskGroup(group) if group.op.timed())
}
