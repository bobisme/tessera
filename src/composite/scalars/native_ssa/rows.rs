//! Admit tables, and sequences with String or Rune fields. Each is one
//! `buffer<rows>` owner that holds copies of its elements, and a table's index; see `runtime/native_cpu/rows_v1.rs`.
use super::{
    aggregate::{uninhabited, vacant},
    layouts::Layouts,
    parts,
    sequence::{self, Cell, REFUSED},
    *,
};
use crate::{
    FailureClass,
    composite::scalars::{ByteOp, RandomOp, TextOp, counted::counted, tables::TableOp},
    native_ssa::{bytes::Helper as BytesHelper, text::Helper as TextHelper},
};

pub(super) use crate::native_ssa::rows::{Field, Helper, Keyed, OWNED};

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub(super) mod tests;

/// The fields of one row: an element, or a key and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) key: Field,
    pub(super) value: Option<Field>,
}

impl Row {
    pub(super) fn schema(self) -> i64 {
        self.key as i64 | self.value.map_or(0, |field| (field as i64) << 2)
    }

    pub(super) fn fields(self) -> impl Iterator<Item = Field> {
        std::iter::once(self.key).chain(self.value)
    }

    /// Whether a callback result or literal item of this kind fills a row.
    pub(super) fn accepts(self, kind: &Kind) -> bool {
        match (self.value, kind) {
            (None, kind) => fills(self.key, kind),
            (Some(value), Kind::Tuple(items)) => matches!(items.as_ref(), [k, v]
                if fills(self.key, k) && fills(value, v)),
            _ => false,
        }
    }
}

fn fills(field: Field, kind: &Kind) -> bool {
    self::field(kind) == Some(field) || field == Field::Int && kind.whole()
}

pub(super) fn field(kind: &Kind) -> Option<Field> {
    match kind {
        Kind::Rune => Some(Field::Rune),
        // The other two are stored in a text form; see `launcher_provider.rs`.
        Kind::String | Kind::NativeString | Kind::Path => Some(Field::String),
        kind if kind.unbounded() => Some(Field::Int),
        _ => None,
    }
}

/// Whether a value holds native strings or paths in their text form.
pub(super) fn holds_native_name(kind: &Kind) -> bool {
    match kind {
        Kind::NativeString | Kind::Path => true,
        Kind::Seq(item) | Kind::Set(item) => holds_native_name(item),
        Kind::Map(key, item) => holds_native_name(key) || holds_native_name(item),
        Kind::Tuple(items) => items.iter().any(holds_native_name),
        _ => false,
    }
}

/// The row of a collection that needs this storage: every table, for its
/// index, and a sequence unless all its fields are Int.
pub(super) fn row(kind: &Kind) -> Option<Row> {
    let pair = |key: &Kind, value: &Kind| {
        Some(Row {
            key: field(key)?,
            value: Some(field(value)?),
        })
    };
    let one = |key: &Kind| {
        Some(Row {
            key: field(key)?,
            value: None,
        })
    };
    match kind {
        Kind::Seq(item) => match item.as_ref() {
            Kind::Tuple(items) => match items.as_ref() {
                [key, value] => pair(key, value),
                _ => None,
            },
            item => one(item),
        }
        .filter(|row| row.fields().any(|field| field != Field::Int)),
        // It never has a row, so any storage will do.
        Kind::Set(_) if vacant(kind) => one(&Kind::INT),
        Kind::Map(..) if vacant(kind) => pair(&Kind::INT, &Kind::INT),
        // Its text form does not keep the order of native strings.
        Kind::Map(key, _) | Kind::Set(key) if **key == Kind::NativeString => None,
        Kind::Map(_, value) if matches!(**value, Kind::NativeString | Kind::Path) => None,
        Kind::Map(key, value) => pair(key, value),
        Kind::Set(key) => one(key),
        _ => None,
    }
}

pub(super) fn is_table(kind: &Kind) -> bool {
    matches!(kind, Kind::Map(..) | Kind::Set(_))
}

fn is_sequence(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(_)) || matches!(kind, Kind::Dense(_, shape) if shape.len() == 1)
}

pub(super) fn held(kind: &Kind) -> bool {
    row(kind).is_some() || sequence::parts(kind).into_iter().any(held)
}

/// Whether any lane of a shape needs an owner in this profile.
pub(super) fn owned(shape: &aggregate::Shape) -> bool {
    shape
        .types()
        .into_iter()
        .any(|ty| matches!(ty, Type::Buffer(_)))
}

/// Element access shared by every loop over rows.
#[derive(Clone, Copy)]
pub(super) struct Access {
    /// Helpers of rows with a descriptor, in the general value profile.
    pub(super) nested: Option<Nested>,
    pub(super) text: FunctionId,
    pub(super) word: FunctionId,
    pub(super) set_text: FunctionId,
    pub(super) set_word: FunctionId,
    pub(super) allocate: FunctionId,
    pub(super) copy_text: text::Publication,
    /// Copies and releases bytes, if the program holds any.
    pub(super) bytes: Option<[FunctionId; 2]>,
}

/// Access to the lanes that only rows with a descriptor have, and updates in
/// place.
#[derive(Clone, Copy)]
pub(super) struct Nested {
    pub(super) make: FunctionId,
    pub(super) child: FunctionId,
    pub(super) span: FunctionId,
    pub(super) f32: FunctionId,
    pub(super) f64: FunctionId,
    pub(super) set_child: FunctionId,
    pub(super) set_span: FunctionId,
    pub(super) set_f32: FunctionId,
    pub(super) set_f64: FunctionId,
    pub(super) extend: FunctionId,
    pub(super) extend_span: FunctionId,
    pub(super) place: FunctionId,
    pub(super) remove: FunctionId,
    pub(super) swap: FunctionId,
    pub(super) swap_span: FunctionId,
    pub(super) bytes: FunctionId,
    pub(super) set_bytes: FunctionId,
}

impl Nested {
    fn new(module: &mut Module, contracts: &mut Contracts) -> Result<Self, ExecutionFailure> {
        let mut declare = |helper| self::declare(helper, module, contracts);
        Ok(Self {
            make: declare(Helper::Make)?,
            child: declare(Helper::Child)?,
            span: declare(Helper::Span)?,
            f32: declare(Helper::F32)?,
            f64: declare(Helper::F64)?,
            set_child: declare(Helper::SetChild)?,
            set_span: declare(Helper::SetSpan)?,
            set_f32: declare(Helper::SetF32)?,
            set_f64: declare(Helper::SetF64)?,
            extend: declare(Helper::Extend)?,
            place: declare(Helper::Place)?,
            remove: declare(Helper::Remove)?,
            swap: declare(Helper::Swap)?,
            swap_span: declare(Helper::SwapSpan)?,
            bytes: declare(Helper::Bytes)?,
            set_bytes: declare(Helper::SetBytes)?,
            extend_span: sequence::declare(sequence::Helper::Extend, module, contracts)?,
        })
    }
}

impl Access {
    pub(super) fn new(
        module: &mut Module,
        contracts: &mut Contracts,
        metadata: &Metadata,
        values: bool,
        with_bytes: bool,
    ) -> Result<Self, ExecutionFailure> {
        let bytes = |helper: BytesHelper, module: &mut Module, contracts: &mut Contracts| {
            helper.declare(module, contracts).map_err(invalid_ssa)
        };
        Ok(Self {
            nested: values.then(|| Nested::new(module, contracts)).transpose()?,
            bytes: if with_bytes {
                Some([
                    bytes(BytesHelper::Copy, module, contracts)?,
                    bytes(BytesHelper::Release, module, contracts)?,
                ])
            } else {
                None
            },
            text: declare(Helper::Text, module, contracts)?,
            word: declare(Helper::Word, module, contracts)?,
            set_text: declare(Helper::SetText, module, contracts)?,
            set_word: declare(Helper::SetWord, module, contracts)?,
            allocate: declare(Helper::Allocate, module, contracts)?,
            copy_text: text::Publication::new(module, contracts, metadata)?,
        })
    }

    pub(super) fn releases(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<impl Iterator<Item = FunctionId>, ExecutionFailure> {
        let releases = [
            sequence::declare(sequence::Helper::Release, module, contracts)?,
            declare(Helper::Release, module, contracts)?,
            self.copy_text.release,
        ];
        Ok(releases
            .into_iter()
            .chain(self.bytes.map(|[_, release]| release)))
    }
}

pub(super) fn declare(
    helper: Helper,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<FunctionId, ExecutionFailure> {
    helper.declare(module, contracts).map_err(invalid_ssa)
}

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    /// The same rows under another collection type.
    Alias,
    /// A collection that has no items, or is never built.
    Vacant,
    Length,
    Index {
        offset: usize,
        item: usize,
        failure: SiteId,
        invalid: SiteId,
    },
    Literal {
        items: &'a [usize],
        item: usize,
        refused: SiteId,
        invalid: SiteId,
    },
    /// One loan in, one independent owner out.
    Build {
        callee: FunctionId,
        /// The schema of a table built from words, which do not carry one.
        schema: Option<i64>,
        result: Type,
        refused: SiteId,
    },
    /// The first of each Int, through the set of them.
    DistinctInts {
        table: FunctionId,
        items: FunctionId,
        schema: i64,
        refused: SiteId,
    },
    /// One row for each byte.
    FromBytes {
        callee: FunctionId,
        /// Reads one byte, for a loop that needs no rows.
        get: FunctionId,
        item: usize,
        refused: SiteId,
    },
    /// A collection made from entries, by a helper that takes its layout.
    Group {
        callee: FunctionId,
        item: usize,
        refused: SiteId,
    },
    Split {
        callee: FunctionId,
        separator: usize,
        refused: SiteId,
    },
    Join {
        callee: FunctionId,
        separator: usize,
        refused: SiteId,
    },
    /// The matches of a regular expression in the source.
    Search {
        callee: FunctionId,
        limit: usize,
        pattern: usize,
        item: usize,
        refused: SiteId,
        /// Of a pattern that is not valid. The helper makes its message.
        failure: SiteId,
    },
    /// The first children of a random key.
    Children {
        callee: FunctionId,
        count: usize,
        item: usize,
        /// The helper numbers its failures from one, in this order.
        failures: [SiteId; 2],
    },
    /// Join the pieces of a split that nothing else reads.
    Replace {
        callee: FunctionId,
        split: [usize; 2],
        separator: usize,
        refused: SiteId,
    },
    /// The number of pieces of a split whose only reader is `length`, which
    /// is then an alias of it.
    CountPieces {
        callee: FunctionId,
        /// Counts the characters, for an empty separator.
        length: FunctionId,
        separator: usize,
        invalid: SiteId,
    },
    Slice {
        callee: FunctionId,
        range: [usize; 2],
        bounds: SiteId,
        refused: SiteId,
    },
    Filter {
        callee: FunctionId,
        mask: usize,
        mismatch: SiteId,
        refused: SiteId,
    },
    Change {
        callee: FunctionId,
        /// The helpers that place and remove a composite key.
        keyed: Option<[FunctionId; 2]>,
        item: usize,
        key: usize,
        update: tables::Update,
        refused: SiteId,
    },
    /// Whether the key is present, or its value with the site of its absence.
    Find {
        callee: FunctionId,
        /// For a key of any depth, whose lookup may need memory.
        refused: Option<SiteId>,
        item: usize,
        key: usize,
        value: Option<SiteId>,
    },
    Equal {
        callee: FunctionId,
        rhs: usize,
        negate: bool,
    },
    Compare {
        callee: FunctionId,
        rhs: usize,
        op: Compare,
        invalid: SiteId,
    },
}

/// The helper that builds a table from a sequence by the layout of the result,
/// unless one that takes the layout of the sequence will do.
fn built(
    op: TableOp,
    input: &Kind,
    result: &Kind,
    layouts: &Layouts<'_>,
) -> Option<(Helper, usize)> {
    let entries = layouts.cell(input).filter(|_| is_sequence(input))?;
    let Some(Cell::Row(item)) = layouts.cell(result) else {
        return None;
    };
    let plain = layouts.composite(item).is_none();
    let (helpers, simple) = match op {
        TableOp::MapFromEntries | TableOp::SetFromItems => (
            [Helper::Index, Helper::IndexSpan],
            entries == Cell::Row(item) || entries.is_words() && layouts.small(item),
        ),
        TableOp::Frequencies => ([Helper::Count, Helper::CountSpan], layouts.small(item)),
        _ => return None,
    };
    let [rows, words] = helpers;
    (!(plain && simple)).then_some((if entries.is_words() { words } else { rows }, item))
}

pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    values: bool,
    layouts: &Layouts<'_>,
    // The text and separator whose pieces this step joins.
    split: Option<[usize; 2]>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    let input = &plan.slots[step.src];
    let result = &plan.slots[index + 1];
    let site = |module: &mut Module, class, message| {
        sequence::site(module, origin, class, step.op.name(), message)
    };
    let refused = |module: &mut Module| site(module, FailureClass::HostAbort, Some(REFUSED));
    let invalid = |module: &mut Module| {
        let message = Some(sequence::INVALID_CURSOR);
        site(module, FailureClass::Diagnostic, message)
    };
    let build = |helper, result, module: &mut Module, contracts: &mut Contracts| {
        Ok::<_, ExecutionFailure>(Some(Operation::Build {
            callee: declare(helper, module, contracts)?,
            schema: None,
            result,
            refused: refused(module)?,
        }))
    };
    if let ScalarOp::Text(TextOp::Length, _) | ScalarOp::Ascribe(..) | ScalarOp::Map { .. } =
        step.op
        && values
        && counted(plan, &layouts.readers, step.src)
    {
        // The step that would make the list already gave the count.
        return Ok(Some(Operation::Alias));
    }
    let makes = match &step.op {
        ScalarOp::Text(TextOp::Table(_), _) => vacant(result),
        // An item without values is never computed, nor is a list of it.
        ScalarOp::Collection(items) => items.iter().any(|&item| uninhabited(&plan.slots[item])),
        _ => false,
    };
    if makes && values {
        return Ok(Some(Operation::Vacant));
    }
    let table = is_table(input);
    let with_layout = |helper, item, module: &mut Module, contracts: &mut Contracts| {
        Ok::<_, ExecutionFailure>(Some(Operation::Group {
            callee: declare(helper, module, contracts)?,
            item,
            refused: refused(module)?,
        }))
    };
    if let ScalarOp::Text(TextOp::ConcatSeq, _) = step.op
        && values
    {
        // Parts are already stored as their concatenation.
        if parts::Parts::feeds(plan, &layouts.readers, step.src) {
            return Ok(Some(Operation::Alias));
        }
        let Some(Cell::Row(_)) = layouts.cell(input) else {
            return Ok(None);
        };
        if sequence::is_nested(input)
            && step
                .src
                .checked_sub(1)
                .is_some_and(|at| sequence::flattens(plan, at, layouts))
        {
            return Ok(None);
        }
        return match layouts.cell(result) {
            Some(Cell::Row(_)) => build(Helper::Flatten, Type::ROWS, module, contracts),
            Some(_) => build(Helper::FlattenSpan, sequence::BUFFER, module, contracts),
            None if *result == Kind::Bytes => {
                build(Helper::JoinBytes, Type::BYTES, module, contracts)
            }
            None => Ok(None),
        };
    }
    if let ScalarOp::Text(TextOp::Table(TableOp::GroupEntries), _) = step.op
        && values
        && let (Some(entries), Some(Cell::Row(item))) = (layouts.cell(input), layouts.cell(result))
    {
        let helper = if entries.is_words() {
            Helper::GroupInts
        } else {
            Helper::Group
        };
        return with_layout(helper, item, module, contracts);
    }
    if let ScalarOp::Text(TextOp::Table(op), _) = step.op
        && values
        && let Some((helper, item)) = built(op, input, result, layouts)
    {
        return with_layout(helper, item, module, contracts);
    }
    Ok(match &step.op {
        ScalarOp::Collection(items) if is_sequence(result) => {
            let Some(Cell::Row(item)) = layouts.cell(result) else {
                return Ok(None);
            };
            // The step compares the lengths that the type of a `Seq` fixes in its
            // items (`extents::demands`).
            let compared = |kind: &Kind| {
                matches!(result, Kind::Seq(item)
                    if row(result).is_none() && super::values::shares_cells(item, kind))
            };
            let fills = |kind: &Kind| layouts.fills(result, kind) || compared(kind);
            if !items.iter().all(|&item| fills(&plan.slots[item])) {
                return Ok(None);
            }
            Some(Operation::Literal {
                items,
                item,
                refused: refused(module)?,
                invalid: invalid(module)?,
            })
        }
        &ScalarOp::Binary(op @ (Binary::Equal | Binary::Unequal), rhs)
            if table
                && *input == plan.slots[rhs]
                // Another helper compares deep values (`values.rs`).
                && layouts.shape(input).is_ok_and(|shape| !layouts.deep(&shape)) =>
        {
            Some(Operation::Equal {
                callee: declare(Helper::Equal, module, contracts)?,
                rhs,
                negate: matches!(op, Binary::Unequal),
            })
        }
        &ScalarOp::Binary(op, rhs) if *input == Kind::String && plan.slots[rhs] == Kind::String => {
            let Some(op) = comparison(op) else {
                return Ok(None);
            };
            Some(Operation::Compare {
                callee: TextHelper::Compare
                    .declare(module, contracts)
                    .map_err(invalid_ssa)?,
                rhs,
                op,
                invalid: site(
                    module,
                    FailureClass::Precondition,
                    Some("invalid UTF-8 runtime input"),
                )?,
            })
        }
        &ScalarOp::Text(op, args) => match (op, args) {
            (TextOp::Words, _) if *input == Kind::String => {
                build(Helper::Words, Type::ROWS, module, contracts)?
            }
            (TextOp::SplitLiteral, [Some(separator), None])
                if values && counted(plan, &layouts.readers, index + 1) =>
            {
                Some(Operation::CountPieces {
                    callee: TextHelper::SplitCount
                        .declare(module, contracts)
                        .map_err(invalid_ssa)?,
                    length: TextHelper::Length
                        .declare(module, contracts)
                        .map_err(invalid_ssa)?,
                    separator,
                    invalid: site(
                        module,
                        FailureClass::Precondition,
                        Some("invalid UTF-8 runtime input"),
                    )?,
                })
            }
            (TextOp::SplitLiteral, [Some(separator), None]) if values && *input == Kind::String => {
                Some(Operation::Split {
                    callee: declare(Helper::Split, module, contracts)?,
                    separator,
                    refused: refused(module)?,
                })
            }
            (TextOp::RegexSpans, [Some(limit), Some(pattern)])
                if values && let Some(Cell::Row(item)) = layouts.cell(result) =>
            {
                Some(Operation::Search {
                    callee: declare(Helper::Search, module, contracts)?,
                    limit,
                    pattern,
                    item,
                    refused: refused(module)?,
                    failure: site(module, step.op.failure_class(), None)?,
                })
            }
            (TextOp::Random(RandomOp::Split), [Some(count), None])
                if values && let Some(Cell::Row(item)) = layouts.cell(result) =>
            {
                let message = Some("split count must be in 0..=1000000");
                Some(Operation::Children {
                    callee: BytesHelper::SplitKey
                        .declare(module, contracts)
                        .map_err(super::invalid_ssa)?,
                    count,
                    item,
                    failures: [
                        refused(module)?,
                        site(module, step.op.failure_class(), message)?,
                    ],
                })
            }
            (TextOp::JoinLiteral, [Some(separator), None]) if values && let Some(split) = split => {
                Some(Operation::Replace {
                    callee: declare(Helper::Replace, module, contracts)?,
                    split,
                    separator,
                    refused: refused(module)?,
                })
            }
            (TextOp::JoinLiteral, [Some(separator), None]) if values => Some(Operation::Join {
                callee: declare(Helper::Join, module, contracts)?,
                separator,
                refused: refused(module)?,
            }),
            (TextOp::ByteStorage(ByteOp::Pack), _) if values => {
                build(Helper::ToBytes, Type::BYTES, module, contracts)?
            }
            (TextOp::ByteStorage(ByteOp::Unpack), _)
                if values && let Some(Cell::Row(item)) = layouts.cell(result) =>
            {
                Some(Operation::FromBytes {
                    callee: declare(Helper::FromBytes, module, contracts)?,
                    get: BytesHelper::Get
                        .declare(module, contracts)
                        .map_err(super::invalid_ssa)?,
                    item,
                    refused: refused(module)?,
                })
            }
            (TextOp::ScalarOffsets, _) if values && *input == Kind::String => {
                build(Helper::Offsets, sequence::BUFFER, module, contracts)?
            }
            (TextOp::GraphemeOffsets, _) if values && *input == Kind::String => {
                build(Helper::GraphemeOffsets, sequence::BUFFER, module, contracts)?
            }
            (TextOp::Graphemes, _) if values && *input == Kind::String => {
                build(Helper::Graphemes, Type::ROWS, module, contracts)?
            }
            (TextOp::ToRunes, _) if *input == Kind::String => {
                build(Helper::Runes, Type::ROWS, module, contracts)?
            }
            (TextOp::Table(TableOp::Frequencies), _) if *input == Kind::String => {
                build(Helper::RuneFrequencies, Type::ROWS, module, contracts)?
            }
            // An array of numbers, such as a list literal, is the same span as
            // a Seq of them.
            (TextOp::Table(TableOp::Frequencies), _)
                if sequence::is_flat(input) && row(result).is_some() =>
            {
                build(Helper::IntFrequencies, Type::ROWS, module, contracts)?
            }
            (TextOp::Table(TableOp::MapFromEntries | TableOp::SetFromItems), _)
                if (tables::is_pairs(input) || sequence::is_flat(input))
                    && let Some(row) = row(result) =>
            {
                Some(Operation::Build {
                    callee: declare(Helper::FromInts, module, contracts)?,
                    schema: Some(row.schema()),
                    result: Type::ROWS,
                    refused: refused(module)?,
                })
            }
            (TextOp::Distinct, _)
                if sequence::is_flat(input) && layouts.cell(result) == Some(Cell::Int) =>
            {
                let set = Kind::Set(Kind::INT.into());
                Some(Operation::DistinctInts {
                    table: declare(Helper::FromInts, module, contracts)?,
                    items: declare(Helper::ToInts, module, contracts)?,
                    schema: row(&set).expect("a table has rows").schema(),
                    refused: refused(module)?,
                })
            }
            (TextOp::Distinct, _)
                if values && let Some(cell @ (Cell::Bool | Cell::Pair)) = layouts.cell(input) =>
            {
                Some(Operation::Build {
                    callee: declare(Helper::DistinctSpan, module, contracts)?,
                    schema: Some(if cell == Cell::Pair { 2 } else { 1 }),
                    result: sequence::BUFFER,
                    refused: refused(module)?,
                })
            }
            _ => {
                let Some(Cell::Row(item)) = layouts.cell(input) else {
                    return Ok(None);
                };
                let small = row(input);
                // The helpers for a composite key, whose names spell its lanes.
                let composite = layouts.composite(item);
                let keyed = |helper: Keyed, module: &mut Module, contracts: &mut Contracts| {
                    let key = composite.as_deref().expect("a composite key");
                    helper.declare(key, module, contracts).map_err(invalid_ssa)
                };
                let find = |key: usize, module: &mut Module, contracts: &mut Contracts| {
                    if composite.is_none() {
                        return Ok((declare(Helper::Find, module, contracts)?, None));
                    }
                    let shape = layouts.shape(&plan.slots[key]);
                    if !shape.is_ok_and(|shape| layouts.deep(&shape)) {
                        return Ok((keyed(Keyed::Find, module, contracts)?, None));
                    }
                    let callee = keyed(Keyed::Seek, module, contracts)?;
                    Ok::<_, ExecutionFailure>((callee, Some(refused(module)?)))
                };
                match (op, args) {
                    (TextOp::Length, _) => Some(Operation::Length),
                    (TextOp::Index, [Some(offset), None]) if is_sequence(input) => {
                        Some(Operation::Index {
                            offset,
                            item,
                            failure: site(module, FailureClass::Bounds, None)?,
                            invalid: invalid(module)?,
                        })
                    }
                    (TextOp::FromRunes, _) if is_sequence(input) => {
                        build(Helper::FromRunes, Type::TEXT, module, contracts)?
                    }
                    // A set keeps the first of each item, in order.
                    (TextOp::Distinct, _)
                        if is_sequence(input) && small.is_some_and(|row| row.value.is_none()) =>
                    {
                        build(Helper::Table, Type::ROWS, module, contracts)?
                    }
                    (TextOp::Distinct, _) if is_sequence(input) && values => {
                        build(Helper::Distinct, Type::ROWS, module, contracts)?
                    }
                    (TextOp::Slice, [Some(start), Some(end)]) if is_sequence(input) => {
                        Some(Operation::Slice {
                            callee: declare(Helper::Slice, module, contracts)?,
                            range: [start, end],
                            bounds: site(module, FailureClass::Bounds, None)?,
                            refused: refused(module)?,
                        })
                    }
                    (TextOp::Filter, [Some(mask), None])
                        if is_sequence(input) && sequence::is_mask(&plan.slots[mask]) =>
                    {
                        Some(Operation::Filter {
                            callee: declare(Helper::Filter, module, contracts)?,
                            mask,
                            mismatch: site(module, step.op.failure_class(), None)?,
                            refused: refused(module)?,
                        })
                    }
                    (TextOp::Table(op), args) => match (op, args) {
                        (TableOp::Frequencies, _)
                            if !table && small.is_some_and(|row| row.value.is_none()) =>
                        {
                            build(Helper::Frequencies, Type::ROWS, module, contracts)?
                        }
                        (TableOp::MapFromEntries | TableOp::SetFromItems, _)
                            if is_table(result) =>
                        {
                            build(Helper::Table, Type::ROWS, module, contracts)?
                        }
                        (TableOp::MapEntries | TableOp::SetItems, _)
                            if table && values && counted(plan, &layouts.readers, index + 1) =>
                        {
                            Some(Operation::Length)
                        }
                        // Int items are a word span; others are the same rows.
                        (TableOp::MapEntries | TableOp::SetItems, _)
                            if table && layouts.cell(result).is_some_and(Cell::is_words) =>
                        {
                            build(Helper::ToInts, sequence::BUFFER, module, contracts)?
                        }
                        (TableOp::MapEntries | TableOp::SetItems, _)
                            if table && layouts.cell(result) == Some(Cell::Row(item)) =>
                        {
                            Some(Operation::Alias)
                        }
                        // A table has a layout of its own if its key has
                        // several lanes.
                        (TableOp::MapEntries | TableOp::SetItems, _)
                            if table && let Some(Cell::Row(item)) = layouts.cell(result) =>
                        {
                            with_layout(Helper::Items, item, module, contracts)?
                        }
                        (TableOp::SerializeSorted, _) if table && small.is_some() => {
                            build(Helper::Sorted, Type::TEXT, module, contracts)?
                        }
                        (TableOp::ContainsKey, [Some(key), None]) if table => {
                            let (callee, refused) = find(key, module, contracts)?;
                            Some(Operation::Find {
                                callee,
                                refused,
                                item,
                                key,
                                value: None,
                            })
                        }
                        (TableOp::MapGet, [Some(key), None]) if table => {
                            let (callee, refused) = find(key, module, contracts)?;
                            Some(Operation::Find {
                                callee,
                                refused,
                                item,
                                key,
                                value: Some(site(
                                    module,
                                    FailureClass::Precondition,
                                    Some("map key is absent"),
                                )?),
                            })
                        }
                        (op, [Some(key), value]) if table => {
                            let update = match (op, value) {
                                (TableOp::MapInsert, Some(value)) => {
                                    tables::Update::Insert(Some(value))
                                }
                                (TableOp::SetInsert, None) => tables::Update::Insert(None),
                                (TableOp::MapRemove | TableOp::SetRemove, None) => {
                                    tables::Update::Remove
                                }
                                (TableOp::StoreOptionalEntry, Some(value)) => {
                                    tables::Update::Optional(value)
                                }
                                _ => return Ok(None),
                            };
                            Some(Operation::Change {
                                callee: declare(Helper::Change, module, contracts)?,
                                keyed: if composite.is_some() {
                                    Some([
                                        keyed(Keyed::Place, module, contracts)?,
                                        keyed(Keyed::Remove, module, contracts)?,
                                    ])
                                } else {
                                    None
                                },
                                item,
                                key,
                                update,
                                refused: refused(module)?,
                            })
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
        },
        _ => None,
    })
}
