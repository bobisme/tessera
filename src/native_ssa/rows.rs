//! Exact private runtime declarations for `buffer<rows>`, the single owner of
//! a table or a sequence with String or Rune fields: its rows, text and index.
use super::{
    Constant, Effect, FunctionId, Module, Op, Signature, Type, ValueId, Verified,
    launcher::flat::descriptor,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
    text::OWNED_TEXT,
};
use std::collections::BTreeMap;

pub(crate) const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

/// One field of a row: the schema numbers of `runtime/native_cpu/rows_v1.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Int = 1,
    Rune = 2,
    String = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Helper {
    Allocate,
    Copy,
    Release,
    Text,
    Word,
    SetText,
    SetWord,
    Table,
    Change,
    Find,
    /// Tables by key, in any order.
    Equal,
    /// Sequences in order.
    Same,
    /// [`Self::Equal`] and [`Self::Same`] for values of any depth, which may need
    /// memory: whether they are equal, and whether it was refused.
    EqualDeep,
    SameDeep,
    Frequencies,
    RuneFrequencies,
    Runes,
    /// The text made of a sequence of runes.
    FromRunes,
    Words,
    Slice,
    Filter,
    Sorted,
    FromInts,
    ToInts,
    IntFrequencies,
    Split,
    Offsets,
    Graphemes,
    GraphemeOffsets,
    Concat,
    /// Strings with a separator between two.
    Join,
    /// The Bytes of a sequence, one after the other.
    JoinBytes,
    /// The Bytes that a sequence of bytes holds.
    ToBytes,
    /// One row for each byte.
    FromBytes,
    FormatInt,
    FormatBool,
    FormatRune,
    FormatF32,
    FormatReal,
    Make,
    Child,
    Span,
    F32,
    F64,
    SetChild,
    SetSpan,
    SetF32,
    SetF64,
    Extend,
    /// Add zeroed rows to an owner.
    Grow,
    Place,
    Remove,
    Flatten,
    FlattenSpan,
    Group,
    GroupInts,
    /// The rows of a join. `Ints` says which sides are spans of Int pairs.
    Match,
    MatchLeftInts,
    MatchRightInts,
    MatchInts,
    Order,
    OrderSpan,
    Pick,
    PickSpan,
    /// Zeroed cells of an array of F64, and the release of any.
    CellsF64,
    ReleaseF64,
    /// The numbers of rows as the cells of an array, and back.
    ToF64,
    FromF64,
    CellsF32,
    ReleaseF32,
    ToF32,
    FromF32,
    /// Multiply matrices, and return whether that proved that no step of the
    /// ordered product fails. If not, the result is unspecified.
    ProductI64,
    ProductF64,
    ProductF32,
    /// `Pick` for rows that nothing reads again.
    Reorder,
    /// A sequence in the order of its own items.
    Sort,
    SortSpan,
    /// Exchange an owned collection with the one in a lane.
    Swap,
    SwapSpan,
    Bytes,
    SetBytes,
    /// Join the pieces of a split.
    Replace,
    /// The same into a lane. See `direct.rs`.
    SetReplaced,
    /// The matches of a regular expression and their groups.
    Search,
    /// The text of the value in a row of its own, for a constant layout.
    Show,
    /// A Result with a record that a document holds, or with its version.
    SchemaRead,
    /// The lanes of a Result with the document of a record.
    SchemaPrint,
    /// The sorted JSON of a table that [`Helper::Sorted`] does not write.
    Json,
    /// Tables with any key, from entries that may have another layout. The
    /// second takes bare words, as below.
    Index,
    IndexSpan,
    /// How often each item occurs.
    Count,
    CountSpan,
    /// The first of each item, in order.
    Distinct,
    DistinctSpan,
    /// The rows of a table as a sequence, whose layout has no key.
    Items,
}

impl Helper {
    const ALL: [Self; 96] = [
        Self::Allocate,
        Self::Copy,
        Self::Release,
        Self::Text,
        Self::Word,
        Self::SetText,
        Self::SetWord,
        Self::Table,
        Self::Change,
        Self::Find,
        Self::Equal,
        Self::Same,
        Self::Frequencies,
        Self::RuneFrequencies,
        Self::Runes,
        Self::FromRunes,
        Self::Words,
        Self::Slice,
        Self::Filter,
        Self::Sorted,
        Self::FromInts,
        Self::ToInts,
        Self::CellsF64,
        Self::ReleaseF64,
        Self::ToF64,
        Self::FromF64,
        Self::CellsF32,
        Self::ReleaseF32,
        Self::ToF32,
        Self::FromF32,
        Self::ProductI64,
        Self::ProductF64,
        Self::ProductF32,
        Self::IntFrequencies,
        Self::Split,
        Self::Offsets,
        Self::Graphemes,
        Self::GraphemeOffsets,
        Self::Concat,
        Self::Join,
        Self::Replace,
        Self::SetReplaced,
        Self::Search,
        Self::JoinBytes,
        Self::ToBytes,
        Self::FromBytes,
        Self::FormatInt,
        Self::FormatBool,
        Self::FormatRune,
        Self::FormatF32,
        Self::FormatReal,
        Self::Make,
        Self::Child,
        Self::Span,
        Self::F32,
        Self::F64,
        Self::SetChild,
        Self::SetSpan,
        Self::SetF32,
        Self::SetF64,
        Self::Extend,
        Self::Grow,
        Self::Place,
        Self::Remove,
        Self::Flatten,
        Self::FlattenSpan,
        Self::Group,
        Self::GroupInts,
        Self::Match,
        Self::MatchLeftInts,
        Self::MatchRightInts,
        Self::MatchInts,
        Self::Order,
        Self::OrderSpan,
        Self::Pick,
        Self::PickSpan,
        Self::Reorder,
        Self::Sort,
        Self::SortSpan,
        Self::Swap,
        Self::SwapSpan,
        Self::Bytes,
        Self::SetBytes,
        Self::Show,
        Self::SchemaRead,
        Self::SchemaPrint,
        Self::Json,
        Self::Index,
        Self::IndexSpan,
        Self::Count,
        Self::CountSpan,
        Self::Distinct,
        Self::DistinctSpan,
        Self::Items,
        Self::EqualDeep,
        Self::SameDeep,
    ];

    /// Helpers with a `LaneAccess` end with the words of a row and the first
    /// word of the lane. Only generated code uses those two.
    fn spec(self) -> (&'static str, Signature, Contract) {
        const LOAN: (Type, Param) = (Type::ROWS, Param::Read);
        const STAGING: (Type, Param) = (Type::ROWS, Param::Write);
        const TEXT: (Type, Param) = (Type::TEXT, Param::Read);
        const INT: (Type, Param) = (Type::I64, Param::Scalar);
        const NUMBER: (Type, ResultMode) = (Type::I64, ResultMode::Scalar);
        const FLAG: (Type, ResultMode) = (Type::BOOL, ResultMode::Scalar);
        const OWNER: (Type, ResultMode) = (Type::ROWS, OWNED);
        const SPAN: (Type, Param) = (super::sequence::BUFFER, Param::Read);
        const BOOL: (Type, Param) = (Type::BOOL, Param::Scalar);
        const F32: (Type, Param) = (Type::F32, Param::Scalar);
        const REAL: (Type, Param) = (Type::F64, Param::Scalar);
        const F64S: Type = Type::Buffer(super::Scalar::F64);
        const F32S: Type = Type::Buffer(super::Scalar::F32);
        const PRODUCT: &[Effect] = &[Effect::ReadMemory, Effect::WriteMemory];
        const BUILD: &[Effect] = &[Effect::ReadMemory, Effect::Host];
        const READ: &[Effect] = &[Effect::ReadMemory];
        const TAKEN: (Type, Param) = (Type::ROWS, Param::Take(Owner::Unique));
        const WORDS: (Type, ResultMode) = (super::sequence::BUFFER, super::sequence::OWNED);
        const WRITE: &[Effect] = &[Effect::ReadMemory, Effect::WriteMemory, Effect::Host];
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Allocate => (
                "nc_rows_alloc_v1",
                &[INT, INT],
                &[OWNER, FLAG],
                &[Effect::Host],
            ),
            Self::Copy => ("nc_rows_copy_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::Release => (
                "nc_rows_release_v1",
                &[(Type::ROWS, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::Text => (
                "nc_rows_text_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(Type::TEXT, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::Word => (
                "nc_rows_word_v1",
                &[LOAN, INT, INT, INT, INT],
                &[NUMBER, FLAG],
                READ,
            ),
            Self::SetText => (
                "nc_rows_set_text_v1",
                &[STAGING, INT, INT, TEXT, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::SetWord => (
                "nc_rows_set_word_v1",
                &[STAGING, INT, INT, INT, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::Table => ("nc_rows_table_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::Change => (
                "nc_rows_change_v1",
                &[LOAN, INT, TEXT, INT, TEXT, INT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Find => ("nc_rows_find_v1", &[LOAN, TEXT, INT], &[NUMBER, FLAG], READ),
            Self::Equal => ("nc_rows_equal_v1", &[LOAN, LOAN], &[FLAG], BUILD),
            Self::Same => ("nc_rows_same_v1", &[LOAN, LOAN], &[FLAG], READ),
            Self::EqualDeep => ("nc_rows_equal_deep_v1", &[LOAN, LOAN], &[FLAG, FLAG], BUILD),
            Self::SameDeep => ("nc_rows_same_deep_v1", &[LOAN, LOAN], &[FLAG, FLAG], BUILD),
            Self::Frequencies => ("nc_rows_frequencies_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::RuneFrequencies => (
                "nc_rows_rune_frequencies_v1",
                &[TEXT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Runes => ("nc_rows_runes_v1", &[TEXT], &[OWNER, FLAG], BUILD),
            Self::FromRunes => (
                "nc_rows_from_runes_v1",
                &[LOAN],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::Words => ("nc_rows_words_v1", &[TEXT], &[OWNER, FLAG], BUILD),
            Self::Slice => ("nc_rows_slice_v1", &[LOAN, INT, INT], &[OWNER, FLAG], BUILD),
            Self::Filter => ("nc_rows_filter_v1", &[LOAN, SPAN], &[OWNER, FLAG], BUILD),
            Self::FromInts => ("nc_rows_from_i64_v1", &[SPAN, INT], &[OWNER, FLAG], BUILD),
            Self::ToInts => (
                "nc_rows_to_i64_v1",
                &[LOAN],
                &[(super::sequence::BUFFER, super::sequence::OWNED), FLAG],
                BUILD,
            ),
            Self::CellsF64 => (
                "nc_cells_f64_v1",
                &[INT],
                &[(F64S, OWNED), FLAG],
                &[Effect::Host],
            ),
            Self::CellsF32 => (
                "nc_cells_f32_v1",
                &[INT],
                &[(F32S, OWNED), FLAG],
                &[Effect::Host],
            ),
            Self::ReleaseF64 => (
                "nc_cells_release_f64_v1",
                &[(F64S, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::ReleaseF32 => (
                "nc_cells_release_f32_v1",
                &[(F32S, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::ToF64 => ("nc_rows_to_f64_v1", &[LOAN], &[(F64S, OWNED), FLAG], BUILD),
            Self::ToF32 => ("nc_rows_to_f32_v1", &[LOAN], &[(F32S, OWNED), FLAG], BUILD),
            Self::FromF64 => (
                "nc_rows_from_f64_v1",
                &[(F64S, Param::Read), TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::FromF32 => (
                "nc_rows_from_f32_v1",
                &[(F32S, Param::Read), TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::ProductI64 => (
                "nc_array_product_i64_v1",
                &[
                    SPAN,
                    SPAN,
                    (super::sequence::BUFFER, Param::Write),
                    INT,
                    INT,
                    INT,
                    INT,
                ],
                &[FLAG],
                PRODUCT,
            ),
            Self::ProductF64 => (
                "nc_array_product_f64_v1",
                &[
                    (F64S, Param::Read),
                    (F64S, Param::Read),
                    (F64S, Param::Write),
                    INT,
                    INT,
                    INT,
                    INT,
                ],
                &[FLAG],
                PRODUCT,
            ),
            Self::ProductF32 => (
                "nc_array_product_f32_v1",
                &[
                    (F32S, Param::Read),
                    (F32S, Param::Read),
                    (F32S, Param::Write),
                    INT,
                    INT,
                    INT,
                    INT,
                ],
                &[FLAG],
                PRODUCT,
            ),
            Self::IntFrequencies => ("nc_rows_frequencies_i64_v1", &[SPAN], &[OWNER, FLAG], BUILD),
            Self::Split => ("nc_rows_split_v1", &[TEXT, TEXT], &[OWNER, FLAG], BUILD),
            Self::Graphemes => ("nc_unicode_graphemes_v1", &[TEXT], &[OWNER, FLAG], BUILD),
            Self::GraphemeOffsets => (
                "nc_unicode_grapheme_offsets_v1",
                &[TEXT],
                &[(super::sequence::BUFFER, super::sequence::OWNED), FLAG],
                BUILD,
            ),
            Self::Offsets => (
                "nc_utf8_offsets_v1",
                &[TEXT],
                &[(super::sequence::BUFFER, super::sequence::OWNED), FLAG],
                BUILD,
            ),
            Self::Concat => (
                "nc_rows_concat_v1",
                &[LOAN],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::Join => (
                "nc_rows_join_v1",
                &[LOAN, TEXT],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::Replace => (
                "nc_rows_replace_v1",
                &[TEXT, TEXT, TEXT],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::SetReplaced => (
                "nc_rows_set_replaced_v1",
                &[STAGING, INT, INT, INT, TEXT, TEXT, TEXT],
                &[FLAG],
                WRITE,
            ),
            // The pattern, the text, the limit and a layout. The last two are the
            // address and length of a failure's text, or zero.
            Self::Search => (
                "nc_regex_spans_v1",
                &[TEXT, TEXT, INT, TEXT, INT],
                &[OWNER, FLAG, NUMBER, NUMBER],
                BUILD,
            ),
            Self::JoinBytes => (
                "nc_rows_join_bytes_v1",
                &[LOAN],
                &[(Type::BYTES, super::bytes::OWNED), FLAG],
                BUILD,
            ),
            Self::ToBytes => (
                "nc_rows_to_bytes_v1",
                &[LOAN],
                &[(Type::BYTES, super::bytes::OWNED), FLAG],
                BUILD,
            ),
            Self::FromBytes => (
                "nc_rows_from_bytes_v1",
                &[(Type::BYTES, Param::Read), TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::FormatInt => (
                "nc_rows_format_i64_v1",
                &[STAGING, INT, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::FormatBool => (
                "nc_rows_format_bool_v1",
                &[STAGING, INT, INT, BOOL],
                &[FLAG],
                WRITE,
            ),
            Self::FormatRune => (
                "nc_rows_format_rune_v1",
                &[STAGING, INT, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::FormatF32 => (
                "nc_rows_format_f32_v1",
                &[STAGING, INT, INT, F32],
                &[FLAG],
                WRITE,
            ),
            Self::FormatReal => (
                "nc_rows_format_f64_v1",
                &[STAGING, INT, INT, REAL],
                &[FLAG],
                WRITE,
            ),
            // A schema is a descriptor and the offset of its entry.
            Self::Make => ("nc_rows_make_v1", &[INT, TEXT, INT], &[OWNER, FLAG], BUILD),
            Self::Child => (
                "nc_rows_child_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(Type::ROWS, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::Span => (
                "nc_rows_span_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(super::sequence::BUFFER, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::F32 => (
                "nc_rows_f32_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(Type::F32, ResultMode::Scalar), FLAG],
                READ,
            ),
            Self::F64 => (
                "nc_rows_f64_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(Type::F64, ResultMode::Scalar), FLAG],
                READ,
            ),
            Self::SetChild => (
                "nc_rows_set_child_v1",
                &[STAGING, INT, INT, LOAN],
                &[FLAG],
                WRITE,
            ),
            Self::SetSpan => (
                "nc_rows_set_span_v1",
                &[STAGING, INT, INT, SPAN],
                &[FLAG],
                WRITE,
            ),
            Self::SetF32 => (
                "nc_rows_set_f32_v1",
                &[STAGING, INT, INT, F32, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::SetF64 => (
                "nc_rows_set_f64_v1",
                &[STAGING, INT, INT, REAL, INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::Extend => ("nc_rows_extend_v1", &[TAKEN, LOAN], &[OWNER, FLAG], WRITE),
            Self::Grow => (
                "nc_rows_grow_v1",
                &[TAKEN, TEXT, INT, INT],
                &[OWNER, FLAG],
                WRITE,
            ),
            Self::Place => (
                "nc_rows_place_v1",
                &[TAKEN, TEXT, INT, TEXT, INT],
                &[OWNER, NUMBER, FLAG],
                WRITE,
            ),
            Self::Remove => (
                "nc_rows_remove_v1",
                &[TAKEN, TEXT, INT],
                &[OWNER, FLAG],
                WRITE,
            ),
            Self::Flatten => ("nc_rows_flatten_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::FlattenSpan => ("nc_rows_flatten_span_v1", &[LOAN], &[WORDS, FLAG], BUILD),
            Self::Group => (
                "nc_rows_group_v1",
                &[LOAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::GroupInts => (
                "nc_rows_group_i64_v1",
                &[SPAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Match => (
                "nc_rows_match_v1",
                &[LOAN, LOAN, TEXT, INT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::MatchLeftInts => (
                "nc_rows_match_left_i64_v1",
                &[SPAN, LOAN, TEXT, INT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::MatchRightInts => (
                "nc_rows_match_right_i64_v1",
                &[LOAN, SPAN, TEXT, INT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::MatchInts => (
                "nc_rows_match_i64_v1",
                &[SPAN, SPAN, TEXT, INT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Order => ("nc_rows_order_v1", &[LOAN], &[WORDS, FLAG], BUILD),
            Self::OrderSpan => ("nc_rows_order_span_v1", &[SPAN, INT], &[WORDS, FLAG], BUILD),
            Self::Pick => ("nc_rows_pick_v1", &[LOAN, SPAN], &[OWNER, FLAG], BUILD),
            Self::Reorder => ("nc_rows_reorder_v1", &[TAKEN, SPAN], &[OWNER, FLAG], WRITE),
            Self::Sort => ("nc_rows_sort_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::SortSpan => ("nc_rows_sort_span_v1", &[SPAN, INT], &[WORDS, FLAG], BUILD),
            Self::PickSpan => (
                "nc_rows_pick_span_v1",
                &[SPAN, SPAN, INT],
                &[WORDS, FLAG],
                BUILD,
            ),
            Self::Swap => (
                "nc_rows_swap_v1",
                &[TAKEN, INT, INT, TAKEN],
                &[OWNER, OWNER, FLAG],
                WRITE,
            ),
            Self::SwapSpan => (
                "nc_rows_swap_span_v1",
                &[
                    TAKEN,
                    INT,
                    INT,
                    (super::sequence::BUFFER, Param::Take(Owner::Unique)),
                ],
                &[OWNER, WORDS, FLAG],
                WRITE,
            ),
            Self::Bytes => (
                "nc_rows_bytes_v1",
                &[LOAN, INT, INT, INT, INT],
                &[(Type::BYTES, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::SetBytes => (
                "nc_rows_set_bytes_v1",
                &[STAGING, INT, INT, (Type::BYTES, Param::Read), INT, INT],
                &[FLAG],
                WRITE,
            ),
            Self::Show => (
                "nc_rows_show_v1",
                &[LOAN, TEXT],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::Json => (
                "nc_rows_json_v1",
                &[LOAN, TEXT],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
            Self::SchemaRead => (
                "nc_schema_read_v1",
                &[TEXT, TEXT, INT, INT, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::SchemaPrint => (
                "nc_schema_print_v1",
                &[LOAN, TEXT, INT],
                &[(Type::TEXT, OWNED_TEXT), (Type::TEXT, OWNED_TEXT), NUMBER],
                BUILD,
            ),
            Self::Index => (
                "nc_rows_index_v1",
                &[LOAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::IndexSpan => (
                "nc_rows_index_span_v1",
                &[SPAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Count => (
                "nc_rows_count_v1",
                &[LOAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::CountSpan => (
                "nc_rows_count_span_v1",
                &[SPAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Distinct => ("nc_rows_distinct_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::DistinctSpan => (
                "nc_rows_distinct_span_v1",
                &[SPAN, INT],
                &[WORDS, FLAG],
                BUILD,
            ),
            Self::Items => (
                "nc_rows_items_v1",
                &[LOAN, TEXT, INT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Sorted => (
                "nc_rows_sorted_v1",
                &[LOAN],
                &[(Type::TEXT, OWNED_TEXT), FLAG],
                BUILD,
            ),
        };
        let signature = Signature {
            params: params.iter().map(|p| p.0).collect(),
            results: results.iter().map(|r| r.0).collect(),
            effects: effects.iter().copied().collect(),
            can_fail: false,
        };
        let contract = Contract {
            params: params.iter().map(|p| p.1).collect(),
            results: results.iter().map(|r| r.1).collect(),
        };
        (name, signature, contract)
    }

    pub(crate) fn name(self) -> &'static str {
        self.spec().0
    }

    pub(crate) fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, super::Error> {
        let (name, signature, contract) = self.spec();
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            // The fixed declaration was inserted earlier in this lowering.
            return Ok(FunctionId(index));
        }
        let id = module.declare(name, signature)?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

/// A helper that takes a key as its lanes. A module declares one function for
/// each kind of key, whose name spells the lanes: `nc_rows_find_key_tw_v1`
/// takes a text and a word. The runtime has one function for all of them, which
/// reads as many words as the key of the table's layout has. So every call also
/// passes that layout, and [`admitted`] compares the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyed {
    Find,
    /// [`Self::Find`] for a key of any depth, whose lookup can be refused.
    Seek,
    Place,
    Remove,
}

/// The arguments of a [`Keyed`] helper that are the layout of its table.
const LAYOUT: [usize; 2] = [1, 2];

impl Keyed {
    const ALL: [Self; 4] = [Self::Find, Self::Seek, Self::Place, Self::Remove];

    fn stem(self) -> &'static str {
        match self {
            Self::Find => "nc_rows_find_key",
            Self::Seek => "nc_rows_seek_key",
            Self::Place => "nc_rows_place_key",
            Self::Remove => "nc_rows_remove_key",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Find => "nc_rows_find_key_v1",
            Self::Seek => "nc_rows_seek_key_v1",
            Self::Place => "nc_rows_place_key_v1",
            Self::Remove => "nc_rows_remove_key_v1",
        }
    }

    /// The helper with this name, and the lanes that it spells.
    fn parse(name: &str) -> Option<(Self, &str)> {
        Self::ALL.into_iter().find_map(|helper| {
            let key = name.strip_prefix(helper.stem())?.strip_prefix('_')?;
            Some((helper, key.strip_suffix("_v1")?))
        })
    }

    /// `None` if no table can have such a key.
    fn spec(self, key: &str) -> Option<(Signature, Contract)> {
        let mut params = vec![
            match self {
                Self::Find | Self::Seek => (Type::ROWS, Param::Read),
                Self::Place | Self::Remove => (Type::ROWS, Param::Take(Owner::Unique)),
            },
            (Type::TEXT, Param::Read),
            (Type::I64, Param::Scalar),
        ];
        let mut words = 0;
        for letter in key.chars() {
            let lane = match letter {
                'w' => (Type::I64, Param::Scalar),
                't' => (Type::TEXT, Param::Read),
                'b' => (Type::BYTES, Param::Read),
                's' => (super::sequence::BUFFER, Param::Read),
                'r' => (Type::ROWS, Param::Read),
                _ => return None,
            };
            words += if letter == 'w' { 1 } else { 2 };
            params.push(lane);
        }
        if key.is_empty() || !descriptor::fits(words) {
            return None;
        }
        let number = (Type::I64, ResultMode::Scalar);
        let flag = (Type::BOOL, ResultMode::Scalar);
        let owner = (Type::ROWS, OWNED);
        let (results, effects) = match self {
            Self::Find => (vec![number, flag], vec![Effect::ReadMemory]),
            Self::Seek => (
                vec![number, flag, flag],
                vec![Effect::ReadMemory, Effect::Host],
            ),
            Self::Place => (vec![owner, number, flag], WRITES.to_vec()),
            Self::Remove => (vec![owner, flag], WRITES.to_vec()),
        };
        let signature = Signature {
            params: params.iter().map(|param| param.0).collect(),
            results: results.iter().map(|result| result.0).collect(),
            effects: effects.into_iter().collect(),
            can_fail: false,
        };
        let contract = Contract {
            params: params.into_iter().map(|param| param.1).collect(),
            results: results.into_iter().map(|result| result.1).collect(),
        };
        Some((signature, contract))
    }

    /// Declare this helper for a key that `descriptor::spell` gave.
    pub(crate) fn declare(
        self,
        key: &str,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, super::Error> {
        let name = format!("{}_{key}_v1", self.stem());
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            return Ok(FunctionId(index));
        }
        let (signature, contract) = self.spec(key).expect("a key that a table can have");
        let id = module.declare(name, signature)?;
        contracts.insert(id, contract);
        Ok(id)
    }

    /// The declarations of these helpers with exact signatures, of which every
    /// call passes the constant layout of a table with exactly the key that the
    /// name spells.
    fn admitted(module: Verified<'_>) -> Vec<FunctionId> {
        let mut keys = BTreeMap::new();
        for (id, function) in module.functions.iter().enumerate() {
            if function.body.is_none()
                && let Some((helper, key)) = Self::parse(&function.name)
                && let Some((signature, _)) = helper.spec(key)
                && signature == function.signature
            {
                keys.insert(FunctionId(id), key);
            }
        }
        if keys.is_empty() {
            return Vec::new();
        }
        // The verifier refuses any other way to call a function without a body.
        for body in module.functions.iter().filter_map(|f| f.body.as_ref()) {
            let constants = constants(body);
            for instruction in body.blocks.iter().flat_map(|block| &block.instructions) {
                if let Op::Call(callee, args) = &instruction.op
                    && let Some(key) = keys.get(callee)
                {
                    let layout = LAYOUT.map(|at| constants.get(&args[at]).copied());
                    if layout_key(layout).as_deref() != Some(*key) {
                        keys.remove(callee);
                    }
                }
            }
        }
        keys.into_keys().collect()
    }
}

/// The loans of the [`Keyed`] helper with this name.
pub(crate) fn keyed_contract(name: &str) -> Option<Contract> {
    let (helper, key) = Keyed::parse(name)?;
    helper.spec(key).map(|(_, contract)| contract)
}

const WRITES: &[Effect] = &[Effect::ReadMemory, Effect::WriteMemory, Effect::Host];

/// The constants of a body, which a call names as its arguments.
fn constants(body: &super::Body) -> BTreeMap<ValueId, &Op> {
    let instructions = body.blocks.iter().flat_map(|block| &block.instructions);
    let constant = |op: &Op| matches!(op, Op::Text(_) | Op::Const(_));
    let constants = instructions.filter(|i| constant(&i.op));
    constants.map(|i| (i.results[0], &i.op)).collect()
}

/// The key of a constant layout, from its descriptor and entry.
fn layout_key(layout: [Option<&Op>; 2]) -> Option<String> {
    let [Some(Op::Text(text)), Some(Op::Const(Constant::I64(entry)))] = layout else {
        return None;
    };
    descriptor::key(text, usize::try_from(*entry).ok()?)
}

/// The function of the runtime that a declaration names.
pub(crate) fn symbol(name: &str) -> &str {
    Keyed::parse(name).map_or(name, |(helper, _)| helper.symbol())
}

/// What a helper does that a backend expands in place of the call, because
/// the program knows where the lane lies. `runtime/native_cpu/rows_v1.rs`
/// describes the storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaneAccess {
    /// Read one word of any block.
    Word,
    /// Read the address and length of a text or bytes in the arena.
    Text,
    /// The same for a collection, which may have its own allocation.
    Collection,
    /// Write one word of a root block.
    Store,
}

/// Bytes before the rows of a root block and of a nested one.
pub(crate) const ROOT_HEADER: i64 = 6 * 8;
pub(crate) const NESTED_HEADER: i64 = 2 * 8;

impl LaneAccess {
    pub(crate) fn of(name: &str) -> Option<Self> {
        Some(match name {
            "nc_rows_word_v1" | "nc_rows_f32_v1" | "nc_rows_f64_v1" => Self::Word,
            "nc_rows_text_v1" | "nc_rows_bytes_v1" => Self::Text,
            "nc_rows_child_v1" | "nc_rows_span_v1" => Self::Collection,
            "nc_rows_set_word_v1" | "nc_rows_set_f32_v1" | "nc_rows_set_f64_v1" => Self::Store,
            _ => return None,
        })
    }
}

/// Whether a helper releases a collection, text or bytes, which own nothing
/// when they are empty.
pub(crate) fn releases_buffer(name: &str) -> bool {
    [
        "nc_rows_release_v1",
        "nc_utf8_release_v1",
        "nc_bytes_release_v1",
        "nc_seq_i64_release_v1",
    ]
    .contains(&name)
}

/// Admit exact signatures from the fixed runtime registry, and [`Keyed`]
/// helpers.
pub(crate) fn admitted<'a>(module: Verified<'a>) -> Vec<(&'a str, &'a Signature)> {
    // The module lives longer than this handle of it.
    let functions = &module.module().functions;
    let keyed = Keyed::admitted(module)
        .into_iter()
        .map(|id| (functions[id.0].name.as_str(), &functions[id.0].signature));
    static SPECS: std::sync::LazyLock<[(&str, Signature, Contract); Helper::ALL.len()]> =
        std::sync::LazyLock::new(|| Helper::ALL.map(Helper::spec));
    SPECS
        .iter()
        .filter_map(|(name, signature, _)| {
            module
                .functions
                .iter()
                .any(|f| f.body.is_none() && f.name == *name && f.signature == *signature)
                .then_some((*name, signature))
        })
        .chain(keyed)
        .collect()
}

/// Whether the module needs keys that packages without `composite-keys` cannot
/// look up.
pub(crate) fn uses_composite_keys(module: Verified<'_>) -> bool {
    let names = [
        Helper::Index,
        Helper::IndexSpan,
        Helper::Count,
        Helper::CountSpan,
        Helper::Distinct,
        Helper::DistinctSpan,
        Helper::Items,
    ]
    .map(|helper| helper.spec().0);
    let groups = [Helper::Group, Helper::GroupInts].map(|h| h.spec().0);
    let joins = [
        Helper::Match,
        Helper::MatchLeftInts,
        Helper::MatchRightInts,
        Helper::MatchInts,
    ]
    .map(|helper| helper.spec().0);
    module
        .functions
        .iter()
        .filter_map(|f| f.body.as_ref())
        .any(|body| {
            let constants = constants(body);
            let mut instructions = body.blocks.iter().flat_map(|block| &block.instructions);
            instructions.any(|instruction| {
                let Op::Call(callee, args) = &instruction.op else {
                    return false;
                };
                let name = module.functions[callee.0].name.as_str();
                let argument = |at: usize| constants.get(&args[at]).copied();
                if groups.contains(&name) {
                    let key = layout_key(LAYOUT.map(argument));
                    return !matches!(key.as_deref(), Some("w" | "t"));
                }
                if joins.contains(&name) {
                    let options = argument(args.len() - 1);
                    return !matches!(options, Some(Op::Const(Constant::I64(0 | 1))));
                }
                Keyed::parse(name).is_some() || names.contains(&name)
            })
        })
}

/// Whether the module calls a helper that packages without `flat-values` lack.
pub(crate) fn uses_values(module: Verified<'_>) -> bool {
    let texts = ["nc_utf8_trim_v1", "nc_utf8_to_f64_v1"];
    let same = "nc_seq_i64_same_v1";
    let names = [
        Helper::Same,
        Helper::Split,
        Helper::Offsets,
        Helper::Concat,
        Helper::FormatInt,
        Helper::FormatBool,
        Helper::FormatRune,
        Helper::FormatF32,
        Helper::FormatReal,
    ]
    .map(|helper| helper.spec().0);
    module.functions.iter().any(|f| {
        f.body.is_none()
            && (texts.contains(&f.name.as_str())
                || f.name == same
                || names.contains(&f.name.as_str()))
    })
}

/// Whether the program joins a sequence of strings.
pub(crate) fn uses_join(module: Verified<'_>) -> bool {
    calls(
        module,
        &[Helper::Join, Helper::Replace, Helper::SetReplaced].map(|h| h.spec().0),
    )
}

/// Whether the program searches with regular expressions.
pub(crate) fn uses_regex(module: Verified<'_>) -> bool {
    calls(module, &[Helper::Search.spec().0])
}

/// Whether the program joins a sequence of Bytes.
pub(crate) fn uses_join_bytes(module: Verified<'_>) -> bool {
    calls(module, &[Helper::JoinBytes.spec().0])
}

/// Whether the program converts between Bytes and a sequence.
pub(crate) fn uses_pack(module: Verified<'_>) -> bool {
    calls(
        module,
        &[Helper::ToBytes, Helper::FromBytes].map(|h| h.spec().0),
    )
}

/// Whether the program joins rows by key.
pub(crate) fn uses_match(module: Verified<'_>) -> bool {
    let all = [
        Helper::Match,
        Helper::MatchLeftInts,
        Helper::MatchRightInts,
        Helper::MatchInts,
    ];
    calls(module, &all.map(|helper| helper.spec().0))
}

/// Whether the program reads or prints with a codec of `std.schema`.
pub(crate) fn uses_schema(module: Verified<'_>) -> bool {
    calls(
        module,
        &[Helper::SchemaRead, Helper::SchemaPrint].map(|h| h.spec().0),
    )
}

/// Whether the program formats a value with a layout.
pub(crate) fn uses_show(module: Verified<'_>) -> bool {
    calls(module, &[Helper::Show.spec().0, "nc_effect_show_v1"])
}

/// Whether the program writes sorted JSON with a layout.
pub(crate) fn uses_sorted(module: Verified<'_>) -> bool {
    calls(module, &[Helper::Json.spec().0])
}

/// Whether the module compares values of any depth, or looks up keys that hold
/// boxes. Packages without `rows-deep` cannot.
pub(crate) fn uses_deep(module: Verified<'_>) -> bool {
    let seeks = |name: &str| matches!(Keyed::parse(name), Some((Keyed::Seek, _)));
    calls(
        module,
        &[Helper::SameDeep, Helper::EqualDeep].map(|h| h.spec().0),
    ) || module.functions.iter().any(|f| seeks(&f.name))
        || module.shared_rows && uses_composite_keys(module)
}

/// Whether an array helper has floats or a matrix product, for which packages
/// without `array-cells` lack helpers.
pub(crate) fn uses_cells(module: Verified<'_>) -> bool {
    let all = [
        Helper::ToF64,
        Helper::ToF32,
        Helper::ProductI64,
        Helper::ProductF64,
        Helper::ProductF32,
    ];
    calls(module, &all.map(|h| h.spec().0))
}

/// Whether the program makes text from runes.
pub(crate) fn uses_from_runes(module: Verified<'_>) -> bool {
    calls(module, &[Helper::FromRunes.spec().0])
}

/// Whether the module calls a helper that packages without `flat-nested` lack:
/// one that updates its owner in place, or that reads or writes nested rows.
pub(crate) fn uses_nested(module: Verified<'_>) -> bool {
    let first = Helper::ALL
        .iter()
        .position(|helper| *helper == Helper::Make)
        .expect("listed helper");
    let mut names: Vec<_> = Helper::ALL[first..].iter().map(|h| h.spec().0).collect();
    names.push("nc_seq_i64_extend_v1");
    calls(module, &names)
}

/// Whether the module moves a nested collection out of its block.
pub(crate) fn uses_moves(module: Verified<'_>) -> bool {
    calls(
        module,
        &[Helper::Swap, Helper::SwapSpan].map(|h| h.spec().0),
    )
}

/// Whether the module calls a helper that reads, writes or makes rows with
/// Bytes.
pub(crate) fn uses_byte_rows(module: Verified<'_>) -> bool {
    let [read, write] = [Helper::Bytes, Helper::SetBytes].map(|h| h.spec().0);
    calls(module, &[read, write, "nc_effect_chunks_v1"])
}

/// Whether the module calls a helper that packages without `rows-grow` lack,
/// or that reads other arguments there.
pub(crate) fn uses_places(module: Verified<'_>) -> bool {
    let all = [Helper::Grow, Helper::SetText, Helper::SetReplaced];
    calls(module, &all.map(|h| h.spec().0))
}

/// Whether the module calls one of these helpers. The value profile declares
/// some of them without a call.
fn calls(module: Verified<'_>, names: &[&str]) -> bool {
    let named: Vec<_> = module
        .functions
        .iter()
        .map(|f| f.body.is_none() && names.contains(&f.name.as_str()))
        .collect();
    module.functions.iter().any(|f| {
        f.body.iter().flat_map(|body| &body.blocks).any(|block| {
            block
                .instructions
                .iter()
                .any(|i| matches!(i.op, super::Op::Call(callee, _) if named[callee.0]))
        })
    })
}

#[cfg(all(test, feature = "native-cranelift"))]
mod tests;
